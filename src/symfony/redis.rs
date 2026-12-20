//! Redis Streams, as written by Symfony's Redis transport.
//!
//! Symfony adds each message to a stream as one `message` field holding
//! `{"body": …, "headers": {…}}`, read through a consumer group. Delayed messages, including
//! retries, wait in the sorted set `<stream>__queue` until they are due, then move to the stream.

use std::collections::{HashSet, VecDeque};
use std::sync::PoisonError;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redis::aio::ConnectionManager;
use redis::streams::{StreamId, StreamReadReply};
use redis::{AsyncCommands, Script};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::dsn::Dsn;
use crate::envelope::headers_from_value;
use crate::error::{Context, Service};
use crate::inspect::{Inspect, Peeked, Stats};
use crate::redis_link::{self, BlockingReader};
use crate::{Delivery, Envelope, Error, Result, Transport};

/// Same moves as Symfony's: take the first due message and push its score to `claim_expiry`,
/// so that it comes back if this worker dies before moving it to the stream.
const CLAIM_DELAYED_MESSAGE_SCRIPT: &str = r"
local message = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'WITHSCORES', 'LIMIT', 0, 1)
if message[1] then
    redis.call('ZADD', KEYS[1], 'XX', ARGV[2], message[1])
end
return message
";

/// Options matching those of Symfony's Redis transport.
#[derive(Debug, Clone)]
pub struct RedisOptions {
    /// Stream of the messages: the path of Symfony's DSN, `redis://localhost:6379/messages`.
    pub stream: String,
    pub group: String,
    /// Name of this worker in the group. Give each running worker its own.
    pub consumer: String,
    /// A message left pending by another consumer for longer than this is claimed.
    pub redeliver_timeout: Duration,
    /// How often to look for such abandoned messages.
    pub claim_interval: Duration,
    pub delete_after_ack: bool,
    pub delete_after_reject: bool,
    /// How long one read waits for a new message.
    pub block: Duration,
    /// Entries read at once. Not a Symfony option: set it in code.
    pub batch_size: usize,
}

impl Default for RedisOptions {
    fn default() -> Self {
        Self {
            stream: "messages".into(),
            group: "symfony".into(),
            consumer: "crab-worker".into(),
            redeliver_timeout: Duration::from_secs(3600),
            claim_interval: Duration::from_secs(60),
            delete_after_ack: true,
            delete_after_reject: true,
            block: Duration::from_secs(1),
            batch_size: 32,
        }
    }
}

impl RedisOptions {
    /// Reads Symfony's Redis DSN, `redis://password@host:6379/<stream>/<group>/<consumer>`, and
    /// returns the connection URL with the options.
    ///
    /// Options: `stream`, `group`, `consumer`, `dbindex`, `delete_after_ack`,
    /// `delete_after_reject`, `redeliver_timeout` (seconds), `claim_interval` (milliseconds).
    /// Symfony's other options are ignored.
    pub fn from_dsn(dsn: &str) -> Result<(String, Self)> {
        let mut dsn = Dsn::parse(dsn)?;
        if !matches!(dsn.url.scheme(), "redis" | "rediss") {
            return Err(Error::Config(format!(
                "`{}://` is not a Redis DSN: use redis://host:6379/<stream>",
                dsn.url.scheme()
            )));
        }

        let defaults = Self::default();
        let mut path = dsn.segments().into_iter();
        let (stream, group, consumer) = (path.next(), path.next(), path.next());

        let options = Self {
            stream: dsn.take("stream").or(stream).unwrap_or(defaults.stream),
            group: dsn.take("group").or(group).unwrap_or(defaults.group),
            consumer: dsn.take("consumer").or(consumer).unwrap_or(defaults.consumer),
            redeliver_timeout: dsn
                .take_seconds("redeliver_timeout")?
                .unwrap_or(defaults.redeliver_timeout),
            claim_interval: dsn.take_millis("claim_interval")?.unwrap_or(defaults.claim_interval),
            delete_after_ack: dsn.take_bool("delete_after_ack")?.unwrap_or(defaults.delete_after_ack),
            delete_after_reject: dsn
                .take_bool("delete_after_reject")?
                .unwrap_or(defaults.delete_after_reject),
            block: defaults.block,
            batch_size: defaults.batch_size,
        };
        let database = dsn
            .take_parsed::<u32>("dbindex")?
            .map(|index| format!("/{index}"))
            .unwrap_or_default();

        // Symfony reads `redis://secret@host` as a password; the redis crate wants `redis://:secret@host`.
        if dsn.url.password().is_none() && !dsn.url.username().is_empty() {
            let password = dsn.url.username().to_owned();
            let _ = dsn.url.set_username("");
            let _ = dsn.url.set_password(Some(&password));
        }

        dsn.warn_unknown(
            "Redis transport",
            &[
                "auto_setup",
                "stream_max_entries",
                "lazy",
                "serializer",
                "persistent",
                "persistent_id",
                "retry_interval",
                "read_timeout",
                "timeout",
                "sentinel",
                "redis_sentinel",
                "sentinel_master",
                "ssl",
                "tls",
                "auth",
                "cluster",
                "failover",
                "dbindex",
            ],
        );
        Ok((dsn.connection_url(&database, false), options))
    }
}

/// Identifies a stream entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisReceipt {
    pub id: String,
}

impl std::fmt::Debug for RedisTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisTransport")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

pub struct RedisTransport {
    reader: Mutex<Reader>,
    /// Entries handed to the consumer and not acknowledged yet: still pending, never handed twice.
    in_flight: std::sync::Mutex<HashSet<String>>,
    writer: ConnectionManager,
    options: RedisOptions,
    queue: String,
    claim_delayed: Script,
}

/// Reads use their own connection: a blocking `XREADGROUP` would hold up the acknowledgements.
struct Reader {
    connection: BlockingReader,
    /// Read this consumer's pending entries (after a restart or a claim) instead of new ones.
    read_pending: bool,
    /// Where the next read of pending entries starts.
    cursor: String,
    next_claim: Instant,
    /// Entries read in advance.
    buffer: VecDeque<StreamId>,
    /// A read was cancelled half way: what it took is pending, read it again.
    reading: bool,
}

impl RedisTransport {
    /// Connects with a URL such as `redis://:secret@localhost:6379/0`, and creates the group
    /// (and the stream) if needed.
    pub async fn connect(url: &str, options: RedisOptions) -> Result<Self> {
        let client = redis_link::client(url)?;
        let mut writer = redis_link::writer(&client, url).await?;
        let connection = BlockingReader::connect(client, url).await?;

        let created: redis::RedisResult<()> = redis::cmd("XGROUP")
            .arg("CREATE")
            .arg(&options.stream)
            .arg(&options.group)
            .arg("0")
            .arg("MKSTREAM")
            .query_async(&mut writer)
            .await;

        if let Err(error) = created
            && error.code() != Some("BUSYGROUP")
        {
            return Err(error).context(Service::Redis, || {
                format!(
                    "create the consumer group \"{}\" on the stream \"{}\"",
                    options.group, options.stream
                )
            });
        }

        Ok(Self {
            reader: Mutex::new(Reader {
                connection,
                // Messages this consumer received before a restart come first.
                read_pending: true,
                cursor: "0".into(),
                next_claim: Instant::now(),
                buffer: VecDeque::new(),
                reading: false,
            }),
            in_flight: std::sync::Mutex::new(HashSet::new()),
            writer,
            queue: format!("{}__queue", options.stream),
            claim_delayed: Script::new(CLAIM_DELAYED_MESSAGE_SCRIPT),
            options,
        })
    }

    /// Connects from Symfony's Redis DSN. See [`RedisOptions::from_dsn`].
    pub async fn from_dsn(dsn: &str) -> Result<Self> {
        let (url, options) = RedisOptions::from_dsn(dsn)?;

        Self::connect(&url, options).await
    }

    /// Moves the delayed messages that are due to the stream.
    async fn move_due_messages(&self) -> Result<()> {
        let mut writer = self.writer.clone();
        let now = now_ms();
        let claim_expiry = now + millis(self.options.redeliver_timeout).max(1000);

        let due: u64 = writer.zcount(&self.queue, 0, now).await?;

        for _ in 0..due {
            let claimed: Vec<(String, String)> = self
                .claim_delayed
                .key(&self.queue)
                .arg(now)
                .arg(claim_expiry)
                .invoke_async(&mut writer)
                .await?;

            let Some((queued, _score)) = claimed.into_iter().next() else {
                break;
            };

            let message = match serde_json::from_str::<Value>(&queued) {
                Ok(Value::Object(mut fields)) if fields.contains_key("body") => json!({
                    "body": fields.remove("body"),
                    "headers": fields.remove("headers").unwrap_or_else(|| json!({})),
                }),
                _ => json!({ "body": queued, "headers": {} }),
            };

            let _: String = writer
                .xadd(&self.options.stream, "*", &[("message", message.to_string())])
                .await?;
            let _: u64 = writer.zrem(&self.queue, &queued).await?;
        }

        Ok(())
    }

    /// Takes over the oldest pending message if its consumer has not acknowledged it in time.
    async fn claim_abandoned(&self) -> Result<bool> {
        let mut writer = self.writer.clone();
        let redeliver_ms = millis(self.options.redeliver_timeout);

        let pending: Vec<(String, String, u64, u64)> = redis::cmd("XPENDING")
            .arg(&self.options.stream)
            .arg(&self.options.group)
            .arg("-")
            .arg("+")
            .arg(1)
            .query_async(&mut writer)
            .await?;

        let Some((id, consumer, idle_ms, _deliveries)) = pending.into_iter().next() else {
            return Ok(false);
        };

        if consumer == self.options.consumer || idle_ms < redeliver_ms {
            return Ok(false);
        }

        let _: Vec<String> = redis::cmd("XCLAIM")
            .arg(&self.options.stream)
            .arg(&self.options.group)
            .arg(&self.options.consumer)
            .arg(redeliver_ms)
            .arg(&id)
            .arg("JUSTID")
            .query_async(&mut writer)
            .await?;

        tracing::info!(id, from = consumer, "claimed an abandoned message");

        Ok(true)
    }

    /// Reads a batch: from this consumer's pending entries, or new ones (`>`).
    async fn read(&self, reader: &mut Reader) -> Result<Vec<StreamId>> {
        let mut command = redis::cmd("XREADGROUP");
        command
            .arg("GROUP")
            .arg(&self.options.group)
            .arg(&self.options.consumer)
            .arg("COUNT")
            .arg(self.options.batch_size.max(1));

        if !reader.read_pending {
            command.arg("BLOCK").arg(millis(self.options.block));
        }

        let start = if reader.read_pending {
            reader.cursor.as_str()
        } else {
            ">"
        };
        command.arg("STREAMS").arg(&self.options.stream).arg(start);

        // Pending entries are answered at once, whatever the block.
        let block = if reader.read_pending {
            Duration::from_secs(1)
        } else {
            self.options.block
        };
        let reply: Option<StreamReadReply> = reader.connection.query(&command, block).await?;

        Ok(reply
            .and_then(|reply| reply.keys.into_iter().next())
            .map(|key| key.ids)
            .unwrap_or_default())
    }

    /// Refills the buffer, moving due delayed messages and claiming abandoned ones first.
    async fn refill(&self, reader: &mut Reader) -> Result<()> {
        if let Err(error) = self.move_due_messages().await {
            if error.is_connection_lost() {
                return Err(error);
            }
            tracing::warn!(%error, "could not move the delayed messages to the stream");
        }

        if !reader.read_pending && Instant::now() >= reader.next_claim {
            if self.claim_abandoned().await? {
                reader.read_pending = true;
                reader.cursor = "0".into();
            }
            reader.next_claim = Instant::now() + self.options.claim_interval;
        }

        reader.reading = true;
        let entries = self.read(reader).await?;
        reader.reading = false;

        if reader.read_pending {
            if let Some(last) = entries.last() {
                reader.cursor.clone_from(&last.id);
            } else {
                // No pending entry left: wait for new ones.
                reader.read_pending = false;
                reader.cursor = "0".into();
            }
        }

        reader.buffer.extend(entries);

        Ok(())
    }

    async fn remove(&self, id: &str, delete: bool) -> Result<()> {
        let mut pipe = redis::pipe();
        pipe.atomic()
            .cmd("XACK")
            .arg(&self.options.stream)
            .arg(&self.options.group)
            .arg(id)
            .ignore();

        if delete {
            pipe.cmd("XDEL").arg(&self.options.stream).arg(id).ignore();
        }

        let _: () = pipe.query_async(&mut self.writer.clone()).await?;
        self.in_flight.lock().unwrap_or_else(PoisonError::into_inner).remove(id);

        Ok(())
    }
}

impl RedisTransport {
    /// Adds a message to the stream, as Symfony's Redis sender does.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        let message = json!({ "body": envelope.body(), "headers": envelope.headers() }).to_string();
        let _: String = redis::cmd("XADD")
            .arg(&self.options.stream)
            .arg("*")
            .arg("message")
            .arg(message)
            .query_async(&mut self.writer.clone())
            .await
            .context(Service::Redis, || {
                format!("add a message to the stream \"{}\"", self.options.stream)
            })?;

        Ok(())
    }
}

impl Inspect for RedisTransport {
    async fn stats(&self) -> Result<Stats> {
        let mut writer = self.writer.clone();
        let length: u64 = writer.xlen(&self.options.stream).await?;
        let delayed: u64 = writer.zcard(&self.queue).await?;
        let (pending, ..): XPendingSummary = redis::cmd("XPENDING")
            .arg(&self.options.stream)
            .arg(&self.options.group)
            .query_async(&mut writer)
            .await?;

        // Acknowledged entries are deleted (`delete_after_ack`), so the stream holds what is
        // waiting plus what is being handled.
        Ok(Stats {
            ready: Some(length.saturating_sub(pending)),
            delayed: Some(delayed),
            in_progress: Some(pending),
        })
    }

    async fn peek(&self, limit: usize) -> Result<Vec<Peeked>> {
        let mut writer = self.writer.clone();
        let reply: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
            .arg(&self.options.stream)
            .arg("-")
            .arg("+")
            .arg("COUNT")
            .arg(limit)
            .query_async(&mut writer)
            .await?;

        let mut peeked: Vec<Peeked> = reply
            .ids
            .into_iter()
            .filter_map(|entry| {
                let envelope = parse_message(&entry.get::<String>("message")?)?;
                Some(Peeked {
                    id: entry.id,
                    envelope,
                    state: "in the stream".into(),
                })
            })
            .collect();

        let delayed: Vec<(String, f64)> = redis::cmd("ZRANGE")
            .arg(&self.queue)
            .arg(0)
            .arg(limit.saturating_sub(peeked.len()).max(1) - 1)
            .arg("WITHSCORES")
            .query_async(&mut writer)
            .await?;
        for (queued, due) in delayed.into_iter().take(limit.saturating_sub(peeked.len())) {
            if let Some(envelope) = parse_message(&queued) {
                peeked.push(Peeked {
                    id: format!("delayed@{due}"),
                    envelope,
                    state: format!("delayed until {due} (ms since epoch)"),
                });
            }
        }

        Ok(peeked)
    }
}

// The operations, without the context their errors get in `impl Transport` below.
impl RedisTransport {
    async fn receive_raw(&self) -> Result<Delivery<RedisReceipt>> {
        let mut reader = self.reader.lock().await;

        if reader.reading {
            reader.reading = false;
            reader.read_pending = true;
            reader.cursor = "0".into();
        }

        loop {
            let Some(entry) = reader.buffer.pop_front() else {
                self.refill(&mut reader).await?;
                continue;
            };

            if self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&entry.id)
            {
                continue;
            }

            let Some(message) = entry.get::<String>("message") else {
                // Deleted from the stream while still pending.
                self.remove(&entry.id, false).await?;
                continue;
            };

            let Some(envelope) = parse_message(&message) else {
                tracing::error!(id = entry.id, "the stream entry is not a Symfony message, rejected");
                self.remove(&entry.id, self.options.delete_after_reject).await?;
                continue;
            };

            self.in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(entry.id.clone());

            return Ok(Delivery {
                envelope,
                receipt: RedisReceipt { id: entry.id },
            });
        }
    }

    async fn ack_raw(&self, receipt: RedisReceipt) -> Result<()> {
        self.remove(&receipt.id, self.options.delete_after_ack).await
    }

    async fn retry_raw(&self, receipt: RedisReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        // As Symfony does: queue it again with a delay, then acknowledge the original.
        let message = json!({
            "body": envelope.body(),
            "headers": envelope.headers(),
            // Members of a sorted set must be unique.
            "uniqid": format!("{}-{}", receipt.id, now_ms()),
        });

        let available_at = now_ms().saturating_add(millis(delay));
        let _: u64 = redis::cmd("ZADD")
            .arg(&self.queue)
            .arg("NX")
            .arg(available_at)
            .arg(message.to_string())
            .query_async(&mut self.writer.clone())
            .await?;

        self.remove(&receipt.id, self.options.delete_after_ack).await
    }

    /// Puts the messages read in advance back in the delayed queue, due at once. Left pending,
    /// another worker would only get them after `redeliver_timeout`.
    async fn close_raw(&self) -> Result<()> {
        let mut reader = self.reader.lock().await;
        let mut entries: Vec<StreamId> = reader.buffer.drain(..).collect();

        if reader.reading {
            // The last read was cancelled; Redis may have answered it all the same.
            reader.reading = false;
            reader.read_pending = true;
            reader.cursor = "0".into();
            loop {
                let pending = self.read(&mut reader).await?;
                let Some(last) = pending.last() else { break };
                reader.cursor.clone_from(&last.id);
                entries.extend(pending);
            }
        }

        let mut given_back = HashSet::new();
        for entry in entries {
            let handled = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&entry.id);
            if handled || !given_back.insert(entry.id.clone()) {
                continue;
            }
            if let Some(envelope) = entry
                .get::<String>("message")
                .and_then(|message| parse_message(&message))
            {
                self.retry_raw(RedisReceipt { id: entry.id }, envelope, Duration::ZERO)
                    .await?;
            }
        }

        Ok(())
    }

    async fn reject_raw(&self, receipt: RedisReceipt) -> Result<()> {
        self.remove(&receipt.id, self.options.delete_after_reject).await
    }
}

impl Transport for RedisTransport {
    type Receipt = RedisReceipt;

    async fn receive(&self) -> Result<Delivery<RedisReceipt>> {
        self.receive_raw().await.context(Service::Redis, || {
            format!(
                "read the stream \"{}\" (group \"{}\")",
                self.options.stream, self.options.group
            )
        })
    }

    async fn ack(&self, receipt: RedisReceipt) -> Result<()> {
        let id = receipt.id.clone();
        self.ack_raw(receipt).await.context(Service::Redis, || {
            format!("acknowledge entry {id} of the stream \"{}\"", self.options.stream)
        })
    }

    async fn retry(&self, receipt: RedisReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        let id = receipt.id.clone();
        self.retry_raw(receipt, envelope, delay)
            .await
            .context(Service::Redis, || {
                format!(
                    "schedule entry {id} of the stream \"{}\" for a retry",
                    self.options.stream
                )
            })
    }

    async fn reject(&self, receipt: RedisReceipt, _reason: &str) -> Result<()> {
        let id = receipt.id.clone();
        self.reject_raw(receipt).await.context(Service::Redis, || {
            format!("reject entry {id} of the stream \"{}\"", self.options.stream)
        })
    }

    async fn close(&self) -> Result<()> {
        self.close_raw().await.context(Service::Redis, || {
            format!("give back the messages read from \"{}\"", self.options.stream)
        })
    }
}

fn parse_message(message: &str) -> Option<Envelope> {
    let Value::Object(mut fields) = serde_json::from_str(message).ok()? else {
        return None;
    };

    let body = match fields.remove("body")? {
        Value::String(body) => body,
        other => other.to_string(),
    };
    let headers = fields.remove("headers").map(headers_from_value).unwrap_or_default();

    Some(Envelope::new(body, headers))
}

/// `XPENDING` summary: count, smallest id, greatest id, count per consumer.
type XPendingSummary = (u64, Option<String>, Option<String>, Option<Vec<(String, String)>>);

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(millis)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_symfony_dsn() {
        let (url, options) =
            RedisOptions::from_dsn("redis://secret@cache:6379/rust/workers/worker-1?dbindex=2&delete_after_ack=false")
                .unwrap();

        assert_eq!(url, "redis://:secret@cache:6379/2");
        assert_eq!(options.stream, "rust");
        assert_eq!(options.group, "workers");
        assert_eq!(options.consumer, "worker-1");
        assert!(!options.delete_after_ack);
    }

    #[test]
    fn defaults_without_path() {
        let (url, options) = RedisOptions::from_dsn("redis://localhost:6379").unwrap();

        assert_eq!(url, "redis://localhost:6379");
        assert_eq!(options.stream, "messages");
        assert_eq!(options.group, "symfony");
    }

    #[test]
    fn parses_a_symfony_stream_entry() {
        let envelope = parse_message(r#"{"body":"{\"a\":1}","headers":{"type":"App\\Message\\Sum"}}"#).unwrap();

        assert_eq!(envelope.body(), r#"{"a":1}"#);
        assert_eq!(envelope.message_type(), Some(r"App\Message\Sum"));
    }

    #[test]
    fn refuses_what_is_not_a_symfony_entry() {
        assert!(parse_message("not json").is_none());
        assert!(parse_message(r#"{"headers":{}}"#).is_none());
    }
}
