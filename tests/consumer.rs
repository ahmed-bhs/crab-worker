//! The consumer's behaviour, against an in-memory transport.

// The trait's methods are async; this in-memory transport never has to wait.
#![allow(clippy::unused_async_trait_impl)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crab_worker::{Consumer, Delivery, Envelope, HandlerError, HandlerResult, Result, RetryPolicy, Transport};
use serde::Deserialize;
use tokio::sync::Notify;

#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Ack,
    Retry,
    Reject,
}

#[derive(Clone, Default)]
struct Memory {
    queue: Arc<Mutex<VecDeque<(u32, Envelope)>>>,
    outcomes: Arc<Mutex<Vec<(u32, Outcome)>>>,
    delays: Arc<Mutex<Vec<Duration>>>,
    changed: Arc<Notify>,
}

impl Memory {
    fn send(&self, id: u32, message_type: &str, body: &str) {
        let headers = HashMap::from([("type".to_owned(), message_type.to_owned())]);
        self.queue.lock().unwrap().push_back((id, Envelope::new(body, headers)));
        self.changed.notify_waiters();
    }

    fn outcomes(&self) -> Vec<(u32, Outcome)> {
        self.outcomes.lock().unwrap().clone()
    }

    fn record(&self, id: u32, outcome: Outcome) {
        self.outcomes.lock().unwrap().push((id, outcome));
        self.changed.notify_waiters();
    }

    async fn wait_for_outcomes(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let changed = self.changed.notified();
                if self.outcomes().len() >= count {
                    return;
                }
                changed.await;
            }
        })
        .await
        .expect("the messages were not all handled in time");
    }
}

impl Transport for Memory {
    type Receipt = (u32, Envelope);

    async fn receive(&self) -> Result<Delivery<(u32, Envelope)>> {
        loop {
            let changed = self.changed.notified();
            if let Some((id, envelope)) = self.queue.lock().unwrap().pop_front() {
                return Ok(Delivery {
                    envelope: envelope.clone(),
                    receipt: (id, envelope),
                });
            }
            changed.await;
        }
    }

    async fn ack(&self, (id, _): (u32, Envelope)) -> Result<()> {
        self.record(id, Outcome::Ack);
        Ok(())
    }

    async fn retry(&self, (id, _): (u32, Envelope), envelope: Envelope, delay: Duration) -> Result<()> {
        // Delivered again at once: the delay is recorded, not waited for.
        self.delays.lock().unwrap().push(delay);
        self.queue.lock().unwrap().push_back((id, envelope));
        self.record(id, Outcome::Retry);
        Ok(())
    }

    async fn reject(&self, (id, _): (u32, Envelope), _reason: &str) -> Result<()> {
        self.record(id, Outcome::Reject);
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

const SUM: &str = r"App\Message\Sum";

/// Runs the consumer until `count` outcomes are recorded.
async fn consume(memory: &Memory, consumer: Consumer<Memory>, count: usize) {
    let done = Arc::new(Notify::new());
    let worker = tokio::spawn({
        let done = Arc::clone(&done);
        async move { consumer.run_until(async move { done.notified().await }).await }
    });

    memory.wait_for_outcomes(count).await;
    done.notify_one();
    worker.await.unwrap().unwrap();
}

#[tokio::test]
async fn routes_on_the_symfony_type_and_decodes_the_body() {
    let memory = Memory::default();
    let results = Arc::new(Mutex::new(Vec::new()));

    let consumer = Consumer::new(memory.clone()).handle(SUM, {
        let results = Arc::clone(&results);
        move |sum: Sum| {
            let results = Arc::clone(&results);
            async move {
                results.lock().unwrap().push(sum.a + sum.b);
                Ok(())
            }
        }
    });

    memory.send(1, SUM, r#"{"a":1,"b":2}"#);
    memory.send(2, r"\App\Message\Sum", r#"{"a":10,"b":20}"#);
    consume(&memory, consumer, 2).await;

    assert_eq!(*results.lock().unwrap(), vec![3, 30]);
    assert_eq!(memory.outcomes(), vec![(1, Outcome::Ack), (2, Outcome::Ack)]);
}

#[tokio::test]
async fn retries_then_succeeds() {
    let memory = Memory::default();
    let attempts = Arc::new(Mutex::new(0));

    let consumer = Consumer::new(memory.clone()).handle(SUM, {
        let attempts = Arc::clone(&attempts);
        move |_: Sum| {
            let attempts = Arc::clone(&attempts);
            async move {
                let mut attempts = attempts.lock().unwrap();
                *attempts += 1;
                if *attempts == 1 {
                    return Err(HandlerError::retry("database is down"));
                }
                Ok(())
            }
        }
    });

    memory.send(1, SUM, r#"{"a":1,"b":2}"#);
    consume(&memory, consumer, 2).await;

    assert_eq!(memory.outcomes(), vec![(1, Outcome::Retry), (1, Outcome::Ack)]);
}

#[tokio::test]
async fn gives_up_after_the_last_retry() {
    let memory = Memory::default();

    let consumer = Consumer::new(memory.clone())
        .retry_policy(RetryPolicy {
            max_retries: 2,
            ..RetryPolicy::default()
        })
        .handle(SUM, |_: Sum| async {
            HandlerResult::Err(HandlerError::retry("the API is down"))
        });

    memory.send(1, SUM, r#"{"a":1,"b":2}"#);
    consume(&memory, consumer, 3).await;

    assert_eq!(
        memory.outcomes(),
        vec![(1, Outcome::Retry), (1, Outcome::Retry), (1, Outcome::Reject)]
    );
    assert_eq!(
        *memory.delays.lock().unwrap(),
        vec![Duration::from_secs(1), Duration::from_secs(2)]
    );
}

#[tokio::test]
async fn no_retry_policy_rejects_at_once() {
    let memory = Memory::default();

    let consumer = Consumer::new(memory.clone())
        .retry_policy(RetryPolicy::none())
        .handle(SUM, |_: Sum| async {
            HandlerResult::Err(HandlerError::retry("the API is down"))
        });

    memory.send(1, SUM, r#"{"a":1,"b":2}"#);
    consume(&memory, consumer, 1).await;

    assert_eq!(memory.outcomes(), vec![(1, Outcome::Reject)]);
}

#[tokio::test]
async fn rejects_what_cannot_succeed() {
    let memory = Memory::default();

    let consumer = Consumer::new(memory.clone()).handle(SUM, |sum: Sum| async move {
        if sum.b == 0 {
            return Err(HandlerError::reject("b must not be zero"));
        }
        Ok(())
    });

    memory.send(1, SUM, r#"{"a":1,"b":0}"#);
    memory.send(2, SUM, "not json");
    memory.send(3, r"App\Message\Unknown", "{}");
    consume(&memory, consumer, 3).await;

    assert_eq!(
        memory.outcomes(),
        vec![(1, Outcome::Reject), (2, Outcome::Reject), (3, Outcome::Reject)]
    );
}

#[tokio::test]
async fn fallback_receives_unknown_types() {
    let memory = Memory::default();
    let seen = Arc::new(Mutex::new(Vec::new()));

    let consumer = Consumer::new(memory.clone()).fallback({
        let seen = Arc::clone(&seen);
        move |envelope: Envelope| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock()
                    .unwrap()
                    .push(envelope.message_type().unwrap_or_default().to_owned());
                HandlerResult::Ok(())
            }
        }
    });

    memory.send(1, r"App\Message\Other", "{}");
    consume(&memory, consumer, 1).await;

    assert_eq!(*seen.lock().unwrap(), vec![r"App\Message\Other".to_owned()]);
    assert_eq!(memory.outcomes(), vec![(1, Outcome::Ack)]);
}

#[tokio::test]
async fn a_panicking_handler_is_retried() {
    let memory = Memory::default();
    let attempts = Arc::new(Mutex::new(0));

    let consumer = Consumer::new(memory.clone()).handle(SUM, {
        let attempts = Arc::clone(&attempts);
        move |_: Sum| {
            let attempts = Arc::clone(&attempts);
            async move {
                let first = {
                    let mut attempts = attempts.lock().unwrap();
                    *attempts += 1;
                    *attempts == 1
                };
                assert!(!first, "bug in the handler");
                Ok(())
            }
        }
    });

    memory.send(1, SUM, r#"{"a":1,"b":2}"#);
    consume(&memory, consumer, 2).await;

    assert_eq!(memory.outcomes(), vec![(1, Outcome::Retry), (1, Outcome::Ack)]);
}

#[tokio::test]
async fn handles_several_messages_at_once() {
    let memory = Memory::default();
    let running = Arc::new(Mutex::new((0, 0))); // (now, most)

    let consumer = Consumer::new(memory.clone()).concurrency(3).handle(SUM, {
        let running = Arc::clone(&running);
        move |_: Sum| {
            let running = Arc::clone(&running);
            async move {
                {
                    let mut running = running.lock().unwrap();
                    running.0 += 1;
                    running.1 = running.1.max(running.0);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                running.lock().unwrap().0 -= 1;
                Ok(())
            }
        }
    });

    for id in 1..=6 {
        memory.send(id, SUM, r#"{"a":1,"b":2}"#);
    }
    consume(&memory, consumer, 6).await;

    assert_eq!(running.lock().unwrap().1, 3);
}
