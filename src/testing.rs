//! Test handlers and whole workers without a broker.
//!
//! A handler is a plain async function: call it in a test. To test the wiring too (routing,
//! decoding, retries), send envelopes to a [`MemoryTransport`] and [`drain`](MemoryTransport::drain) it:
//!
//! ```
//! use crab_worker::testing::{MemoryTransport, Outcome};
//! use crab_worker::{Consumer, HandlerResult, Message};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Sum { a: i64, b: i64 }
//!
//! impl Message for Sum {
//!     const TYPE: &'static str = r"App\Message\Sum";
//! }
//!
//! async fn sum(message: Sum) -> HandlerResult {
//!     assert_eq!(message.a + message.b, 3);
//!     Ok(())
//! }
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let transport = MemoryTransport::new();
//! transport.send_message(&Sum { a: 1, b: 2 });
//!
//! let outcomes = transport.drain(Consumer::new(transport.clone()).route(sum)).await;
//!
//! assert!(matches!(outcomes[..], [Outcome::Ack(_)]));
//! # }
//! ```

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::Notify;

use crate::{Consumer, Delivery, Envelope, Message, Result, Transport};

/// An envelope as Symfony's serializer would send `message` of class `message_type`.
///
/// # Panics
///
/// If `message` cannot be serialized to JSON.
pub fn envelope<M: Serialize>(message_type: &str, message: &M) -> Envelope {
    Envelope::json(
        message_type,
        serde_json::to_string(message).expect("the message serializes to JSON"),
    )
}

/// What the consumer did with a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Ack(Envelope),
    /// Retried after `delay`; the memory transport delivers it again at once.
    Retry {
        envelope: Envelope,
        delay: Duration,
    },
    /// Rejected, with the reason the consumer gave.
    Reject {
        envelope: Envelope,
        reason: String,
    },
}

/// A transport kept in memory. Clones share the same queue.
#[derive(Debug, Clone, Default)]
pub struct MemoryTransport {
    state: Arc<Mutex<State>>,
    changed: Arc<Notify>,
}

#[derive(Debug, Default)]
struct State {
    queue: VecDeque<Envelope>,
    in_flight: usize,
    outcomes: Vec<Outcome>,
}

impl MemoryTransport {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn send(&self, envelope: Envelope) {
        self.state().queue.push_back(envelope);
        self.changed.notify_waiters();
    }

    /// Sends `message` as Symfony would.
    pub fn send_message<M: Message + Serialize>(&self, message: &M) {
        self.send(envelope(M::TYPE, message));
    }

    /// The envelopes sent and not consumed yet, in order.
    #[must_use]
    pub fn queued(&self) -> Vec<Envelope> {
        self.state().queue.iter().cloned().collect()
    }

    /// Everything the consumer did so far, in order.
    #[must_use]
    pub fn outcomes(&self) -> Vec<Outcome> {
        self.state().outcomes.clone()
    }

    /// Runs `consumer` until every message sent is acknowledged or rejected, then returns the outcomes.
    ///
    /// # Panics
    ///
    /// If the consumer fails, or does not finish within 10 seconds.
    pub async fn drain(&self, consumer: Consumer<Self>) -> Vec<Outcome> {
        let idle = {
            let transport = self.clone();
            async move {
                loop {
                    let changed = transport.changed.notified();
                    {
                        let state = transport.state();
                        if state.queue.is_empty() && state.in_flight == 0 {
                            return;
                        }
                    }
                    changed.await;
                }
            }
        };

        tokio::time::timeout(Duration::from_secs(10), consumer.run_until(idle))
            .await
            .expect("the messages were handled within 10 seconds")
            .expect("the memory transport never fails");

        self.outcomes()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, outcome: Outcome, requeue: Option<Envelope>) {
        {
            let mut state = self.state();
            state.outcomes.push(outcome);
            state.in_flight -= 1;
            if let Some(envelope) = requeue {
                state.queue.push_back(envelope);
            }
        }
        self.changed.notify_waiters();
    }
}

// Nothing to wait for in memory, but the trait's methods are async.
#[allow(clippy::unused_async_trait_impl)]
impl Transport for MemoryTransport {
    type Receipt = Envelope;

    async fn receive(&self) -> Result<Delivery<Envelope>> {
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.state();
                if let Some(envelope) = state.queue.pop_front() {
                    state.in_flight += 1;
                    return Ok(Delivery {
                        envelope: envelope.clone(),
                        receipt: envelope,
                    });
                }
            }
            changed.await;
        }
    }

    async fn ack(&self, receipt: Envelope) -> Result<()> {
        self.record(Outcome::Ack(receipt), None);
        Ok(())
    }

    async fn retry(&self, _receipt: Envelope, envelope: Envelope, delay: Duration) -> Result<()> {
        self.record(
            Outcome::Retry {
                envelope: envelope.clone(),
                delay,
            },
            Some(envelope),
        );
        Ok(())
    }

    async fn reject(&self, receipt: Envelope, reason: &str) -> Result<()> {
        self.record(
            Outcome::Reject {
                envelope: receipt,
                reason: reason.to_owned(),
            },
            None,
        );
        Ok(())
    }
}
/// Properties every Laravel job has (the `Queueable` trait), which a Rust struct need not list.
const LARAVEL_QUEUEABLE: &[&str] = &[
    "job",
    "connection",
    "queue",
    "messageGroup",
    "deduplicator",
    "delay",
    "afterCommit",
    "middleware",
    "chained",
    "chainConnection",
    "chainQueue",
    "chainCatchCallbacks",
];

/// A contract test: decodes a message as PHP sent it into `T`, and fails if a field does not
/// decode, or if PHP sends a field that `T` ignores.
///
/// Save real messages with `crab-worker peek --save tests/fixtures`, then:
///
/// ```
/// # use serde::Deserialize;
/// #[derive(Deserialize)]
/// struct Sum { a: i64, b: i64 }
///
/// // let json = include_str!("fixtures/App.Message.Sum.json");
/// let json = r#"{"a": 1, "b": 2}"#;
/// let sum: Sum = crab_worker::testing::assert_decodes(json);
/// ```
///
/// When a PHP class changes, save the messages again: the test says what the Rust side misses.
///
/// # Panics
///
/// When the JSON does not decode into `T`, or has fields `T` does not read (a Laravel job's
/// `Queueable` properties excepted).
#[track_caller]
#[must_use]
pub fn assert_decodes<T: serde::de::DeserializeOwned>(json: &str) -> T {
    let type_name = std::any::type_name::<T>();
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let mut ignored = Vec::new();
    let decoded = serde_ignored::deserialize(&mut deserializer, |path| {
        let path = path.to_string();
        if !LARAVEL_QUEUEABLE.contains(&path.as_str()) {
            ignored.push(path);
        }
    });
    let value = match decoded {
        Ok(value) => value,
        Err(error) => panic!("PHP's message does not decode into {type_name}: {error}"),
    };
    assert!(
        ignored.is_empty(),
        "PHP sends fields that {type_name} ignores: {}. Add them to the struct, or remove them from \
         the PHP class",
        ignored.join(", ")
    );
    value
}
