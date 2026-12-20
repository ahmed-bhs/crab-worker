use std::future::Future;

use crate::{Envelope, Result};

/// How many messages a transport holds, for debugging. `None` when the broker cannot tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Can be consumed now.
    pub ready: Option<u64>,
    /// Waiting for their delay, retries included.
    pub delayed: Option<u64>,
    /// Received by a worker and not acknowledged yet.
    pub in_progress: Option<u64>,
}

/// A message read without consuming it.
#[derive(Debug, Clone, PartialEq)]
pub struct Peeked {
    pub id: String,
    pub envelope: Envelope,
    /// Where the message is: `ready`, `delayed until …`, `in progress since …`.
    pub state: String,
}

/// Looks into a transport without consuming anything.
pub trait Inspect {
    fn stats(&self) -> impl Future<Output = Result<Stats>> + Send;

    /// The next `limit` messages, in the order they will be consumed.
    fn peek(&self, limit: usize) -> impl Future<Output = Result<Vec<Peeked>>> + Send;
}
