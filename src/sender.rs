use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use crate::{Envelope, Message, Result};

/// Sends messages back to PHP, for its own handlers.
///
/// The way to persist through Doctrine or Eloquent: the Rust handler does the heavy work, then sends the
/// result; a PHP handler saves it, with its listeners and validation.
///
/// ```no_run
/// # use crab_worker::{Message, Sender};
/// /// App\Message\InvoiceComputed on the PHP side, routed to a transport PHP consumes.
/// #[derive(serde::Serialize)]
/// #[serde(rename_all = "camelCase")]
/// struct InvoiceComputed { order_id: i64, total_cents: i64 }
///
/// impl Message for InvoiceComputed {
///     const TYPE: &'static str = r"App\Message\InvoiceComputed";
/// }
///
/// # async fn run() -> crab_worker::Result<()> {
/// // Where PHP's own workers read, from the app's .env.
/// let php = Sender::from_env().await?;
/// php.send(&InvoiceComputed { order_id: 42, total_cents: 12_900 }).await?;
/// # Ok(()) }
/// ```
///
/// Clones share the same connection. In tests, [`Sender::memory`] keeps the messages instead.
#[derive(Debug, Clone)]
pub struct Sender {
    inner: Arc<Inner>,
}

#[derive(Debug)]
// Behind an Arc, built once: its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Inner {
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
    Transport(crate::AnyTransport),
    Memory(Mutex<Vec<Envelope>>),
}

impl Sender {
    /// Connects to where PHP's own workers read: see [`php_dsn`](Self::php_dsn).
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
    pub async fn from_env() -> Result<Self> {
        Self::connect(&Self::php_dsn()?).await
    }

    /// Where PHP's own workers read, from the app's variables. Symfony: `MESSENGER_TRANSPORT_DSN`.
    /// Laravel (`CRAB_WORKER_DSN` is a `laravel://` DSN): the same connection, on its default
    /// queue (`REDIS_QUEUE` or `DB_QUEUE`, else `default`).
    ///
    /// # Errors
    ///
    /// [`Error::Config`](crate::Error::Config) if it is not set, or if it is the queue the Rust
    /// worker reads: the worker would receive its own messages.
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
    pub fn php_dsn() -> Result<String> {
        php_dsn_from(|name| std::env::var(name).ok())
    }

    /// Connects to the transport of a Symfony or Laravel DSN; a `doctrine://` DSN also reads `DATABASE_URL`.
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
    pub async fn connect(dsn: &str) -> Result<Self> {
        Ok(Self {
            inner: Arc::new(Inner::Transport(crate::connect(dsn).await?)),
        })
    }

    /// Keeps the messages in memory, for tests: read them with [`sent`](Self::sent).
    #[must_use]
    pub fn memory() -> Self {
        Self {
            inner: Arc::new(Inner::Memory(Mutex::default())),
        }
    }

    /// Sends `message` as Symfony's serializer would: JSON body, PHP class in the `type` header.
    pub async fn send<M: Message + Serialize>(&self, message: &M) -> Result<()> {
        self.send_envelope(Envelope::of(message)?).await
    }

    // Without a transport feature, only the memory sender is left, which does not wait.
    #[cfg_attr(
        not(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis")),
        allow(clippy::unused_async, clippy::unused_async_trait_impl)
    )]
    pub async fn send_envelope(&self, envelope: Envelope) -> Result<()> {
        match &*self.inner {
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
            Inner::Transport(transport) => {
                transport.send(&envelope).await?;
                tracing::debug!(message_type = envelope.message_type(), "message sent to PHP");
            }
            Inner::Memory(sent) => sent.lock().unwrap_or_else(PoisonError::into_inner).push(envelope),
        }

        Ok(())
    }

    /// What a [`memory`](Self::memory) sender received, in order; always empty otherwise.
    #[must_use]
    pub fn sent(&self) -> Vec<Envelope> {
        match &*self.inner {
            Inner::Memory(sent) => sent.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
            Inner::Transport(_) => Vec::new(),
        }
    }
}

#[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
fn php_dsn_from(env: impl Fn(&str) -> Option<String>) -> Result<String> {
    use crate::Error;

    let rust = env("CRAB_WORKER_DSN").unwrap_or_default();

    #[cfg(any(feature = "postgres", feature = "mysql", feature = "redis"))]
    if rust.starts_with("laravel://") {
        use crate::laravel::LaravelConfig;

        let mut dsn = crate::dsn::Dsn::parse(&rust)?;
        dsn.take("queue");
        let path = dsn.url.path().to_owned();
        let php = dsn.connection_url(&path, true);
        let queue = |dsn: &str| LaravelConfig::from_dsn_and_env(dsn, &env).map(|config| config.queue);
        let (rust_queue, php_queue) = (queue(&rust)?, queue(&php)?);
        if rust_queue == php_queue {
            return Err(Error::Config(format!(
                "Rust and PHP share the Laravel queue `{rust_queue}`: give Rust its own, with CRAB_WORKER_DSN=laravel://?queue=rust \
                 and ->onQueue('rust')"
            )));
        }
        return Ok(php);
    }

    let php = env("MESSENGER_TRANSPORT_DSN")
        .filter(|dsn| !dsn.is_empty())
        .ok_or_else(|| {
            Error::Config("MESSENGER_TRANSPORT_DSN is not set: the transport PHP consumes, from Symfony's .env".into())
        })?;
    if php == rust {
        return Err(Error::Config(
            "MESSENGER_TRANSPORT_DSN and CRAB_WORKER_DSN are the same transport: give Rust its own queue or stream"
                .into(),
        ));
    }
    Ok(php)
}

#[cfg(all(test, feature = "redis"))]
mod tests {
    use super::*;

    fn php_dsn(vars: &[(&str, &str)]) -> Result<String> {
        php_dsn_from(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn symfony_gives_its_own_transport() {
        let dsn = php_dsn(&[
            ("CRAB_WORKER_DSN", "redis://cache/rust"),
            ("MESSENGER_TRANSPORT_DSN", "redis://cache/messages"),
        ]);

        assert_eq!(dsn.unwrap(), "redis://cache/messages");
    }

    #[test]
    fn laravel_gives_the_same_connection_on_its_default_queue() {
        use crate::laravel::LaravelConfig;

        let vars = [
            ("CRAB_WORKER_DSN", "laravel://redis?queue=rust&prefix=shop:"),
            ("REDIS_QUEUE", "jobs"),
        ];
        let dsn = php_dsn(&vars).unwrap();
        let config =
            LaravelConfig::from_dsn_and_env(&dsn, |name| (name == "REDIS_QUEUE").then(|| "jobs".into())).unwrap();

        assert_eq!(config.queue, "jobs");
        assert!(matches!(config.driver, crate::laravel::Driver::Redis { prefix, .. } if prefix == "shop:"));
    }

    #[test]
    fn the_queue_rust_reads_is_refused() {
        for vars in [
            &[("CRAB_WORKER_DSN", "laravel://redis")][..],
            &[
                ("CRAB_WORKER_DSN", "redis://cache/a"),
                ("MESSENGER_TRANSPORT_DSN", "redis://cache/a"),
            ],
            &[("CRAB_WORKER_DSN", "redis://cache/a")],
        ] {
            php_dsn(vars).expect_err("not a queue to send to");
        }
    }
}
