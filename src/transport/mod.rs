//! Where messages come from.
//!
//! Each transport reads what the Symfony transport of the same name writes, and acknowledges
//! messages the way that Symfony transport does.

use std::future::Future;
use std::time::Duration;

use crate::{Envelope, Result};

#[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
pub mod any;

/// A received message and what the transport needs to acknowledge it.
#[derive(Debug)]
pub struct Delivery<R> {
    pub envelope: Envelope,
    pub receipt: R,
}

/// A source of Symfony Messenger messages.
///
/// [`receive`](Self::receive) is called by one loop at a time; `ack`, `retry` and `reject`
/// may be called from several tasks at once.
///
/// When the connection is lost, an operation fails with an error for which
/// [`Error::is_connection_lost`](crate::Error::is_connection_lost) is true, and the next call
/// connects again: the consumer calls `receive` again, and `ack`, `retry` or `reject` with the
/// same receipt. If the receipt died with its connection, they return
/// [`Error::ConnectionClosed`](crate::Error::ConnectionClosed), which is not tried again.
pub trait Transport: Send + Sync + 'static {
    /// Identifies a received message until it is acknowledged.
    type Receipt: Clone + Send + Sync + 'static;

    /// Waits for the next message.
    fn receive(&self) -> impl Future<Output = Result<Delivery<Self::Receipt>>> + Send;

    /// The message was handled: remove it.
    fn ack(&self, receipt: Self::Receipt) -> impl Future<Output = Result<()>> + Send;

    /// The message failed for now: replace it with `envelope` (same message, retry count
    /// updated) and deliver that after `delay`.
    fn retry(
        &self,
        receipt: Self::Receipt,
        envelope: Envelope,
        delay: Duration,
    ) -> impl Future<Output = Result<()>> + Send;

    /// The message will never succeed: remove it.
    fn reject(&self, receipt: Self::Receipt, reason: &str) -> impl Future<Output = Result<()>> + Send;

    /// The consumer stopped: give back the messages received in advance and not handed out.
    fn close(&self) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }
}
