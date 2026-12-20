//! `RabbitMQ` (AMQP 0-9-1), as written by Symfony's AMQP transport.
//!
//! Symfony publishes to an exchange bound to a queue, and puts the message headers in the AMQP
//! headers (its `Content-Type` goes to the `content_type` property). This transport consumes
//! that queue with manual acknowledgements.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use lapin::options::{
    BasicAckOptions, BasicConsumeOptions, BasicPublishOptions, BasicQosOptions, BasicRejectOptions,
    ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
};
use lapin::types::{AMQPValue, FieldTable, LongString, ShortString};
use lapin::{Acker, BasicProperties, Channel, Connection, ConnectionProperties};
use tokio::sync::Mutex;

use crate::dsn::Dsn;
use crate::error::{Context, Service, connect_within};
use crate::inspect::{Inspect, Peeked, Stats};
use crate::{Delivery, Envelope, Error, Result, Transport};

#[derive(Debug, Clone)]
pub struct AmqpOptions {
    /// Queue to consume. With Symfony's defaults it has the name of the exchange of the DSN:
    /// `amqp://guest:guest@localhost:5672/%2f/rust` publishes to the `rust` queue.
    pub queue: String,
    /// Exchange that [`send`](AmqpTransport::send) publishes to: the one of the DSN, as in Symfony.
    pub exchange: String,
    /// Messages the broker sends ahead of acknowledgements. Keep it at least at the consumer's concurrency.
    pub prefetch: u16,
    /// Declares the queue (durable, no arguments) if it does not exist yet. Turn it off when
    /// the queue has arguments of its own (dead letter, TTL…), or the declaration will fail.
    pub declare_queue: bool,
    /// Name the consumer shows in `RabbitMQ`.
    pub consumer_tag: String,
}

impl Default for AmqpOptions {
    fn default() -> Self {
        Self {
            queue: "messages".into(),
            exchange: "messages".into(),
            prefetch: 10,
            declare_queue: true,
            consumer_tag: "crab-worker".into(),
        }
    }
}

impl AmqpOptions {
    /// Reads Symfony's AMQP DSN, `amqp://user:pass@host:5672/<vhost>/<exchange>`, and returns
    /// the connection URI with the options.
    ///
    /// The queue is the first `queues[NAME]` of the DSN, else the exchange name, as in Symfony.
    /// Options: `prefetch_count`. Symfony's other options are ignored.
    pub fn from_dsn(dsn: &str) -> Result<(String, Self)> {
        let mut dsn = Dsn::parse(dsn)?;
        if !matches!(dsn.url.scheme(), "amqp" | "amqps") {
            return Err(Error::Config(format!(
                "`{}://` is not an AMQP DSN: use amqp://user:pass@host:5672/%2f/<exchange>",
                dsn.url.scheme()
            )));
        }

        let defaults = Self::default();
        let exchange = dsn.segments().get(1).cloned().unwrap_or_else(|| defaults.queue.clone());
        let queue = dsn
            .remaining()
            .filter_map(|(key, _)| key.strip_prefix("queues[")?.split(']').next())
            .min()
            .map_or_else(|| exchange.clone(), str::to_owned);

        let options = Self {
            queue,
            exchange,
            prefetch: dsn.take_parsed("prefetch_count")?.unwrap_or(defaults.prefetch),
            ..defaults
        };

        let vhost = dsn
            .raw_segments()
            .first()
            .map(|vhost| format!("/{vhost}"))
            .unwrap_or_default();

        dsn.warn_unknown(
            "AMQP transport",
            &[
                "queues[",
                "exchange[",
                "delay[",
                "arguments[",
                "host",
                "port",
                "vhost",
                "login",
                "user",
                "password",
                "cacert",
                "cert",
                "key",
                "verify",
                "heartbeat",
                "read_timeout",
                "write_timeout",
                "connect_timeout",
                "rpc_timeout",
                "confirm_timeout",
                "persistent",
                "frame_max",
                "channel_max",
                "sasl_method",
                "connection_name",
                "retry",
                "auto_setup",
                "transport_name",
            ],
        );
        Ok((dsn.connection_url(&vhost, false), options))
    }
}

/// Acknowledges one delivery, on the channel it came from.
#[derive(Clone)]
pub struct AmqpReceipt {
    acker: Acker,
    channel: Channel,
}

impl AmqpReceipt {
    /// `RabbitMQ` requeues what a lost channel had not acknowledged: nothing can, or needs to,
    /// be done with this receipt then.
    fn lost(&self) -> Result<()> {
        if self.channel.status().connected() {
            Ok(())
        } else {
            Err(Error::ConnectionClosed(Service::RabbitMq))
        }
    }
}

impl std::fmt::Debug for AmqpReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmqpReceipt").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for AmqpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmqpTransport")
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

pub struct AmqpTransport {
    /// Started on the first `receive`, so that inspecting the queue consumes nothing.
    consumer: Mutex<Option<(Channel, lapin::Consumer)>>,
    link: Mutex<Link>,
    uri: String,
    options: AmqpOptions,
    queue: String,
    exchange: String,
    /// The exchange is declared and bound to the queue before the first send.
    exchange_ready: tokio::sync::OnceCell<()>,
}

struct Link {
    channel: Channel,
    // Kept so that the connection stays open.
    _connection: Connection,
}

impl AmqpTransport {
    /// Connects with a URI such as `amqp://guest:guest@localhost:5672/%2f`.
    pub async fn connect(uri: &str, options: AmqpOptions) -> Result<Self> {
        for name in [&options.queue, &options.exchange, &options.consumer_tag] {
            short(name)?;
        }
        Ok(Self {
            consumer: Mutex::new(None),
            link: Mutex::new(Link::open(uri, &options).await?),
            uri: uri.to_owned(),
            queue: options.queue.clone(),
            exchange: options.exchange.clone(),
            exchange_ready: tokio::sync::OnceCell::new(),
            options,
        })
    }

    /// The channel, on a new connection if the last one was lost.
    async fn channel(&self) -> Result<Channel> {
        let mut link = self.link.lock().await;
        if !link.channel.status().connected() {
            *link = Link::open(&self.uri, &self.options).await?;
            tracing::info!(queue = self.queue, "connected to RabbitMQ again");
        }
        Ok(link.channel.clone())
    }
}

impl Link {
    async fn open(uri: &str, options: &AmqpOptions) -> Result<Self> {
        let connection = connect_within(
            Service::RabbitMq,
            uri,
            Connection::connect(uri, ConnectionProperties::default()),
        )
        .await?;
        let channel = connection
            .create_channel()
            .await
            .context(Service::RabbitMq, || "open a channel".into())?;

        channel
            .basic_qos(options.prefetch, BasicQosOptions::default())
            .await
            .context(Service::RabbitMq, || {
                format!("set the prefetch count to {}", options.prefetch)
            })?;

        if options.declare_queue {
            channel
                .queue_declare(
                    options.queue.as_str().into(),
                    QueueDeclareOptions {
                        durable: true,
                        ..QueueDeclareOptions::default()
                    },
                    FieldTable::default(),
                )
                .await
                .context(Service::RabbitMq, || {
                    format!(
                        "declare the queue \"{}\" (durable); if it exists with other arguments, set declare_queue to false",
                        options.queue
                    )
                })?;
        }

        Ok(Self {
            channel,
            _connection: connection,
        })
    }
}

impl AmqpTransport {
    /// Connects from Symfony's AMQP DSN. See [`AmqpOptions::from_dsn`].
    pub async fn from_dsn(dsn: &str) -> Result<Self> {
        let (uri, options) = AmqpOptions::from_dsn(dsn)?;

        Self::connect(&uri, options).await
    }
}

impl AmqpTransport {
    /// Publishes a message to the exchange of the DSN, as Symfony's AMQP sender does. The first
    /// send declares the exchange (fanout, durable, Symfony's defaults) and binds the queue to it.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        let channel = self.channel().await?;
        self.exchange_ready
            .get_or_try_init(|| async {
                channel
                    .exchange_declare(
                        self.exchange.as_str().into(),
                        lapin::ExchangeKind::Fanout,
                        ExchangeDeclareOptions {
                            durable: true,
                            ..ExchangeDeclareOptions::default()
                        },
                        FieldTable::default(),
                    )
                    .await?;
                channel
                    .queue_bind(
                        self.queue.as_str().into(),
                        self.exchange.as_str().into(),
                        "".into(),
                        QueueBindOptions::default(),
                        FieldTable::default(),
                    )
                    .await?;
                Ok::<_, Error>(())
            })
            .await
            .context(Service::RabbitMq, || {
                format!(
                    "declare the exchange \"{}\" and bind the queue \"{}\" to it",
                    self.exchange, self.queue
                )
            })?;

        channel
            .basic_publish(
                self.exchange.as_str().into(),
                "".into(),
                BasicPublishOptions::default(),
                envelope.body().as_bytes(),
                properties(envelope)?,
            )
            .await
            .context(Service::RabbitMq, || {
                format!("publish to the exchange \"{}\"", self.exchange)
            })?
            .await
            .context(Service::RabbitMq, || {
                format!("publish to the exchange \"{}\"", self.exchange)
            })?;

        Ok(())
    }
}

impl Inspect for AmqpTransport {
    async fn stats(&self) -> Result<Stats> {
        let queue = self
            .channel()
            .await?
            .queue_declare(
                self.queue.as_str().into(),
                QueueDeclareOptions {
                    passive: true,
                    ..QueueDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await?;

        // RabbitMQ counts ready messages only; unacknowledged ones are in its management UI.
        Ok(Stats {
            ready: Some(u64::from(queue.message_count())),
            delayed: None,
            in_progress: None,
        })
    }

    #[allow(clippy::unused_async_trait_impl)]
    async fn peek(&self, _limit: usize) -> Result<Vec<Peeked>> {
        Err(Error::Unsupported(
            "RabbitMQ cannot show a message without taking it: use its management UI (port 15672)",
        ))
    }
}

// The operations, without the context their errors get in `impl Transport` below.
impl AmqpTransport {
    async fn receive_raw(&self) -> Result<Delivery<AmqpReceipt>> {
        let mut consumer = self.consumer.lock().await;
        let (channel, deliveries) = match &mut *consumer {
            Some(started) => started,
            none => {
                let channel = self.channel().await?;
                let deliveries = channel
                    .basic_consume(
                        self.queue.as_str().into(),
                        self.options.consumer_tag.as_str().into(),
                        BasicConsumeOptions::default(),
                        FieldTable::default(),
                    )
                    .await?;
                none.insert((channel, deliveries))
            }
        };

        let delivery = match deliveries.next().await {
            Some(Ok(delivery)) => delivery,
            // The next call consumes again, on a new connection if this one was lost.
            Some(Err(error)) => {
                *consumer = None;
                return Err(error.into());
            }
            None => {
                *consumer = None;
                return Err(Error::ConnectionClosed(Service::RabbitMq));
            }
        };
        let channel = channel.clone();

        let headers = headers(&delivery.properties);
        let body = match String::from_utf8(delivery.data) {
            Ok(body) => body,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        };

        Ok(Delivery {
            envelope: Envelope::new(body, headers),
            receipt: AmqpReceipt {
                acker: delivery.acker,
                channel,
            },
        })
    }

    async fn ack_raw(&self, receipt: AmqpReceipt) -> Result<()> {
        receipt.lost()?;
        if !receipt.acker.ack(BasicAckOptions::default()).await? {
            return Err(Error::ConnectionClosed(Service::RabbitMq));
        }

        Ok(())
    }

    async fn retry_raw(&self, receipt: AmqpReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        // RabbitMQ cannot delay a message by itself: wait here, the original stays unacknowledged
        // meanwhile, then publish the updated copy to the queue and acknowledge the original.
        tokio::time::sleep(delay).await;
        // Checked before publishing: RabbitMQ already requeued the original of a lost channel.
        receipt.lost()?;

        receipt
            .channel
            .basic_publish(
                "".into(),
                self.queue.as_str().into(),
                BasicPublishOptions::default(),
                envelope.body().as_bytes(),
                properties(&envelope)?,
            )
            .await?
            .await?;

        if !receipt.acker.ack(BasicAckOptions::default()).await? {
            return Err(Error::ConnectionClosed(Service::RabbitMq));
        }

        Ok(())
    }

    async fn reject_raw(&self, receipt: AmqpReceipt) -> Result<()> {
        receipt.lost()?;
        // Not requeued: it goes to the dead letter exchange if the queue has one.
        if !receipt.acker.reject(BasicRejectOptions { requeue: false }).await? {
            return Err(Error::ConnectionClosed(Service::RabbitMq));
        }

        Ok(())
    }
}

impl Transport for AmqpTransport {
    type Receipt = AmqpReceipt;

    async fn receive(&self) -> Result<Delivery<AmqpReceipt>> {
        self.receive_raw()
            .await
            .context(Service::RabbitMq, || format!("consume the queue \"{}\"", self.queue))
    }

    async fn ack(&self, receipt: AmqpReceipt) -> Result<()> {
        self.ack_raw(receipt).await.context(Service::RabbitMq, || {
            format!("acknowledge a message of the queue \"{}\"", self.queue)
        })
    }

    async fn retry(&self, receipt: AmqpReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        self.retry_raw(receipt, envelope, delay)
            .await
            .context(Service::RabbitMq, || {
                format!("republish a message to the queue \"{}\" for a retry", self.queue)
            })
    }

    async fn reject(&self, receipt: AmqpReceipt, _reason: &str) -> Result<()> {
        self.reject_raw(receipt).await.context(Service::RabbitMq, || {
            format!("reject a message of the queue \"{}\"", self.queue)
        })
    }
}

fn headers(properties: &BasicProperties) -> HashMap<String, String> {
    let mut headers: HashMap<String, String> = properties
        .headers()
        .as_ref()
        .map(|table| {
            table
                .inner()
                .iter()
                .map(|(name, value)| (name.as_str().to_owned(), value_to_string(value)))
                .collect()
        })
        .unwrap_or_default();

    if let Some(content_type) = properties.content_type() {
        headers.insert("Content-Type".into(), content_type.as_str().to_owned());
    }

    headers
}

/// The reverse of [`headers`]: what Symfony's AMQP sender would publish for this envelope.
/// A name as AMQP writes it: 255 bytes at most.
fn short(name: &str) -> Result<ShortString> {
    ShortString::try_new(name).map_err(|_| {
        let start: String = name.chars().take(40).collect();
        Error::Config(format!(
            "`{start}…` is too long for RabbitMQ: names have 255 bytes at most"
        ))
    })
}

fn properties(envelope: &Envelope) -> Result<BasicProperties> {
    let mut table = FieldTable::default();
    for (name, value) in envelope.headers() {
        if "Content-Type" != name {
            table.insert(short(name)?, AMQPValue::LongString(LongString::from(value.clone())));
        }
    }

    let mut properties = BasicProperties::default().with_headers(table).with_delivery_mode(2);
    if let Some(content_type) = envelope.header("Content-Type") {
        properties = properties.with_content_type(short(content_type)?);
    }

    Ok(properties)
}

fn value_to_string(value: &AMQPValue) -> String {
    match value {
        AMQPValue::LongString(text) => String::from_utf8_lossy(text.as_bytes()).into_owned(),
        AMQPValue::ShortString(text) => text.as_str().to_owned(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn names_too_long_for_amqp_are_errors() {
        let options = AmqpOptions {
            queue: "q".repeat(256),
            ..AmqpOptions::default()
        };
        let error = AmqpTransport::connect("amqp://localhost", options).await.unwrap_err();

        assert!(matches!(error, Error::Config(_)), "{error}");
        properties(&Envelope::new("{}", [("h".repeat(256), String::new())].into()))
            .expect_err("a header name too long");
    }

    #[test]
    fn reads_symfony_dsn() {
        let (uri, options) =
            AmqpOptions::from_dsn("amqp://guest:secret@rabbit:5672/%2f/rust?prefetch_count=50&auto_setup=false")
                .unwrap();

        assert_eq!(uri, "amqp://guest:secret@rabbit:5672/%2f");
        assert_eq!(options.queue, "rust");
        assert_eq!(options.prefetch, 50);
    }

    #[test]
    fn queue_from_queues_option() {
        let (_, options) =
            AmqpOptions::from_dsn("amqp://localhost/%2f/events?queues[rust_events][binding_keys][0]=rust").unwrap();

        assert_eq!(options.queue, "rust_events");
    }

    #[test]
    fn defaults_without_path() {
        let (uri, options) = AmqpOptions::from_dsn("amqp://localhost:5672").unwrap();

        assert_eq!(uri, "amqp://localhost:5672");
        assert_eq!(options.queue, "messages");
    }
}
