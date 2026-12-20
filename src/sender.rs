use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use crate::{Envelope, Message, Result};

/// Sends messages to Symfony, for its PHP handlers.
///
/// The way to persist through Doctrine: the Rust handler does the heavy work, then sends the
/// result; a PHP handler saves it with the `EntityManager`, with its listeners and validation.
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
/// // The DSN of a transport consumed by `messenger:consume`, from Symfony's .env.
/// let symfony = Sender::connect(&std::env::var("MESSENGER_TRANSPORT_DSN").unwrap()).await?;
/// symfony.send(&InvoiceComputed { order_id: 42, total_cents: 12_900 }).await?;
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
    /// Connects to the transport of a Symfony DSN; a `doctrine://` DSN also reads `DATABASE_URL`.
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
                tracing::debug!(message_type = envelope.message_type(), "message sent to Symfony");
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
