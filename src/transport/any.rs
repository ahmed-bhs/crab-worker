//! One transport type for every DSN, so that the transport can be chosen by configuration.

use std::time::Duration;

use crate::inspect::{Inspect, Peeked, Stats};
#[cfg(any(feature = "postgres", feature = "mysql"))]
use crate::laravel::database::{LaravelDatabaseReceipt, LaravelDatabaseTransport};
#[cfg(feature = "redis")]
use crate::laravel::redis::{LaravelRedisReceipt, LaravelRedisTransport};
#[cfg(any(feature = "postgres", feature = "mysql", feature = "redis"))]
use crate::laravel::{Driver, LaravelConfig};
#[cfg(feature = "amqp")]
use crate::symfony::amqp::{AmqpReceipt, AmqpTransport};
#[cfg(feature = "postgres")]
use crate::symfony::doctrine::{DoctrineOptions, DoctrineReceipt, DoctrineTransport};
#[cfg(feature = "redis")]
use crate::symfony::redis::{RedisReceipt, RedisTransport};
use crate::{Delivery, Envelope, Error, Result, Transport};

/// The transport a DSN names.
#[derive(Debug)]
// Built once per worker: its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum AnyTransport {
    #[cfg(feature = "postgres")]
    Doctrine(DoctrineTransport),
    #[cfg(feature = "amqp")]
    Amqp(AmqpTransport),
    #[cfg(feature = "redis")]
    Redis(RedisTransport),
    #[cfg(feature = "redis")]
    LaravelRedis(LaravelRedisTransport),
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    LaravelDatabase(LaravelDatabaseTransport),
}

#[derive(Debug, Clone)]
pub enum AnyReceipt {
    #[cfg(feature = "postgres")]
    Doctrine(DoctrineReceipt),
    #[cfg(feature = "amqp")]
    Amqp(AmqpReceipt),
    #[cfg(feature = "redis")]
    Redis(RedisReceipt),
    #[cfg(feature = "redis")]
    LaravelRedis(LaravelRedisReceipt),
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    LaravelDatabase(LaravelDatabaseReceipt),
}

/// Connects to the transport a DSN names.
///
/// Symfony Messenger, as written in Symfony's `.env`: `doctrine://` and `postgresql://` give
/// PostgreSQL (a `doctrine://` DSN takes its connection from `DATABASE_URL`), `amqp://` gives
/// `RabbitMQ`, `redis://` Redis.
///
/// Laravel: `laravel://redis`, `laravel://database`, or `laravel://` for `QUEUE_CONNECTION`,
/// configured by Laravel's own variables. See [`crate::laravel`].
pub async fn connect(dsn: &str) -> Result<AnyTransport> {
    connect_with(dsn, std::env::var("DATABASE_URL").ok().as_deref()).await
}

pub(crate) async fn connect_with(dsn: &str, database_url: Option<&str>) -> Result<AnyTransport> {
    let scheme = dsn.split_once("://").map(|(scheme, _)| scheme).unwrap_or_default();

    match scheme {
        #[cfg(feature = "postgres")]
        "doctrine" | "postgres" | "postgresql" | "pgsql" | "pdo-pgsql" => {
            let (url, options) = DoctrineOptions::from_dsn(dsn, database_url)?;
            Ok(AnyTransport::Doctrine(DoctrineTransport::connect(&url, options).await?))
        }
        #[cfg(feature = "amqp")]
        "amqp" | "amqps" => Ok(AnyTransport::Amqp(AmqpTransport::from_dsn(dsn).await?)),
        #[cfg(feature = "redis")]
        "redis" | "rediss" => Ok(AnyTransport::Redis(RedisTransport::from_dsn(dsn).await?)),
        #[cfg(any(feature = "postgres", feature = "mysql", feature = "redis"))]
        "laravel" => connect_laravel(&LaravelConfig::from_dsn(dsn)?).await,
        _ => {
            let _ = database_url;
            Err(Error::Config(format!(
                "`{scheme}://` is not a transport crab-worker reads; this build reads {} (Cargo features \
                 postgres, mysql, amqp, redis)",
                enabled_schemes()
            )))
        }
    }
}

#[cfg(any(feature = "postgres", feature = "mysql", feature = "redis"))]
async fn connect_laravel(config: &LaravelConfig) -> Result<AnyTransport> {
    match &config.driver {
        #[cfg(feature = "redis")]
        Driver::Redis { .. } => Ok(AnyTransport::LaravelRedis(
            LaravelRedisTransport::connect(config).await?,
        )),
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        Driver::Database { .. } => Ok(AnyTransport::LaravelDatabase(
            LaravelDatabaseTransport::connect(config).await?,
        )),
        #[allow(unreachable_patterns)]
        _ => Err(Error::Config(
            "this build does not read that Laravel queue: enable the redis, postgres or mysql Cargo feature".into(),
        )),
    }
}

fn enabled_schemes() -> String {
    let schemes: Vec<&str> = [
        (cfg!(feature = "postgres"), "doctrine://"),
        (cfg!(feature = "postgres"), "postgresql://"),
        (cfg!(feature = "amqp"), "amqp://"),
        (cfg!(feature = "redis"), "redis://"),
        (
            cfg!(any(feature = "postgres", feature = "mysql", feature = "redis")),
            "laravel://",
        ),
    ]
    .into_iter()
    .filter_map(|(enabled, scheme)| enabled.then_some(scheme))
    .collect();
    if schemes.is_empty() {
        "nothing: enable a transport feature".into()
    } else {
        schemes.join(", ")
    }
}

const MISMATCH: &str = "a receipt is always given back to the transport that made it";

// With a single transport feature, the mismatch arms below can never match.
#[allow(unreachable_patterns)]
impl Transport for AnyTransport {
    type Receipt = AnyReceipt;

    async fn receive(&self) -> Result<Delivery<AnyReceipt>> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Doctrine(transport) => Ok(wrap(transport.receive().await?, AnyReceipt::Doctrine)),
            #[cfg(feature = "amqp")]
            Self::Amqp(transport) => Ok(wrap(transport.receive().await?, AnyReceipt::Amqp)),
            #[cfg(feature = "redis")]
            Self::Redis(transport) => Ok(wrap(transport.receive().await?, AnyReceipt::Redis)),
            #[cfg(feature = "redis")]
            Self::LaravelRedis(transport) => Ok(wrap(transport.receive().await?, AnyReceipt::LaravelRedis)),
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::LaravelDatabase(transport) => Ok(wrap(transport.receive().await?, AnyReceipt::LaravelDatabase)),
        }
    }

    async fn ack(&self, receipt: AnyReceipt) -> Result<()> {
        match (self, receipt) {
            #[cfg(feature = "postgres")]
            (Self::Doctrine(transport), AnyReceipt::Doctrine(receipt)) => transport.ack(receipt).await,
            #[cfg(feature = "amqp")]
            (Self::Amqp(transport), AnyReceipt::Amqp(receipt)) => transport.ack(receipt).await,
            #[cfg(feature = "redis")]
            (Self::Redis(transport), AnyReceipt::Redis(receipt)) => transport.ack(receipt).await,
            #[cfg(feature = "redis")]
            (Self::LaravelRedis(transport), AnyReceipt::LaravelRedis(receipt)) => transport.ack(receipt).await,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            (Self::LaravelDatabase(transport), AnyReceipt::LaravelDatabase(receipt)) => transport.ack(receipt).await,
            _ => unreachable!("{MISMATCH}"),
        }
    }

    async fn retry(&self, receipt: AnyReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        match (self, receipt) {
            #[cfg(feature = "postgres")]
            (Self::Doctrine(transport), AnyReceipt::Doctrine(receipt)) => {
                transport.retry(receipt, envelope, delay).await
            }
            #[cfg(feature = "amqp")]
            (Self::Amqp(transport), AnyReceipt::Amqp(receipt)) => transport.retry(receipt, envelope, delay).await,
            #[cfg(feature = "redis")]
            (Self::Redis(transport), AnyReceipt::Redis(receipt)) => transport.retry(receipt, envelope, delay).await,
            #[cfg(feature = "redis")]
            (Self::LaravelRedis(transport), AnyReceipt::LaravelRedis(receipt)) => {
                transport.retry(receipt, envelope, delay).await
            }
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            (Self::LaravelDatabase(transport), AnyReceipt::LaravelDatabase(receipt)) => {
                transport.retry(receipt, envelope, delay).await
            }
            _ => unreachable!("{MISMATCH}"),
        }
    }

    async fn reject(&self, receipt: AnyReceipt, reason: &str) -> Result<()> {
        match (self, receipt) {
            #[cfg(feature = "postgres")]
            (Self::Doctrine(transport), AnyReceipt::Doctrine(receipt)) => transport.reject(receipt, reason).await,
            #[cfg(feature = "amqp")]
            (Self::Amqp(transport), AnyReceipt::Amqp(receipt)) => transport.reject(receipt, reason).await,
            #[cfg(feature = "redis")]
            (Self::Redis(transport), AnyReceipt::Redis(receipt)) => transport.reject(receipt, reason).await,
            #[cfg(feature = "redis")]
            (Self::LaravelRedis(transport), AnyReceipt::LaravelRedis(receipt)) => {
                transport.reject(receipt, reason).await
            }
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            (Self::LaravelDatabase(transport), AnyReceipt::LaravelDatabase(receipt)) => {
                transport.reject(receipt, reason).await
            }
            _ => unreachable!("{MISMATCH}"),
        }
    }

    async fn close(&self) -> Result<()> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Doctrine(transport) => transport.close().await,
            #[cfg(feature = "amqp")]
            Self::Amqp(transport) => transport.close().await,
            #[cfg(feature = "redis")]
            Self::Redis(transport) => transport.close().await,
            #[cfg(feature = "redis")]
            Self::LaravelRedis(transport) => transport.close().await,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::LaravelDatabase(transport) => transport.close().await,
        }
    }
}

impl AnyTransport {
    /// Sends a message to this transport, as Symfony's sender for it would.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Doctrine(transport) => transport.send(envelope).await,
            #[cfg(feature = "amqp")]
            Self::Amqp(transport) => transport.send(envelope).await,
            #[cfg(feature = "redis")]
            Self::Redis(transport) => transport.send(envelope).await,
            #[cfg(feature = "redis")]
            Self::LaravelRedis(transport) => transport.send(envelope).await,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::LaravelDatabase(transport) => transport.send(envelope).await,
        }
    }
}

impl Inspect for AnyTransport {
    async fn stats(&self) -> Result<Stats> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Doctrine(transport) => transport.stats().await,
            #[cfg(feature = "amqp")]
            Self::Amqp(transport) => transport.stats().await,
            #[cfg(feature = "redis")]
            Self::Redis(transport) => transport.stats().await,
            #[cfg(feature = "redis")]
            Self::LaravelRedis(transport) => transport.stats().await,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::LaravelDatabase(transport) => transport.stats().await,
        }
    }

    async fn peek(&self, limit: usize) -> Result<Vec<Peeked>> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Doctrine(transport) => transport.peek(limit).await,
            #[cfg(feature = "amqp")]
            Self::Amqp(transport) => transport.peek(limit).await,
            #[cfg(feature = "redis")]
            Self::Redis(transport) => transport.peek(limit).await,
            #[cfg(feature = "redis")]
            Self::LaravelRedis(transport) => transport.peek(limit).await,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::LaravelDatabase(transport) => transport.peek(limit).await,
        }
    }
}

fn wrap<R>(delivery: Delivery<R>, receipt: impl FnOnce(R) -> AnyReceipt) -> Delivery<AnyReceipt> {
    Delivery {
        envelope: delivery.envelope,
        receipt: receipt(delivery.receipt),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unknown_schemes_are_refused() {
        let error = connect_with("kafka://localhost:9092", None)
            .await
            .expect_err("kafka is not supported");

        assert!(matches!(error, Error::Config(_)), "{error}");
    }

    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn doctrine_without_database_url_is_refused() {
        let error = connect_with("doctrine://default?queue_name=rust", None)
            .await
            .expect_err("no DATABASE_URL");

        assert!(error.to_string().contains("DATABASE_URL"), "{error}");
    }
}
