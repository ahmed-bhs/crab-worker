//! Handler tests: no broker or database needed.

use crab_worker::testing::{MemoryTransport, Outcome, envelope};
use crab_worker::{Envelope, HandlerError};
use worker::handlers::sum;
use worker::messages::{Sum, SumComputed};
use worker::services::Services;

/// The handler alone: a plain async function.
#[tokio::test]
async fn sends_the_total_back_to_symfony() {
    let services = Services::for_tests();

    sum(services.clone(), Sum { a: 1, b: 2 }).await.unwrap();

    let expected = Envelope::of(&SumComputed { total: 3 }).unwrap();
    assert_eq!(services.symfony.sent(), [expected]);
}

#[tokio::test]
async fn rejects_an_overflow() {
    let services = Services::for_tests();

    let result = sum(services.clone(), Sum { a: i64::MAX, b: 1 }).await;

    assert!(matches!(result, Err(HandlerError::Reject(_))));
    assert!(services.symfony.sent().is_empty());
}

/// The whole worker: routing and decoding, as if Symfony had sent the message.
#[tokio::test]
async fn the_worker_handles_a_symfony_message() {
    let transport = MemoryTransport::new();
    transport.send_message(&Sum { a: 20, b: 22 });

    let outcomes = transport
        .drain(worker::consumer(transport.clone(), Services::for_tests()))
        .await;

    assert!(matches!(outcomes[..], [Outcome::Ack(_)]));
}

/// The JSON Symfony really sends: paste it from `crab-worker peek`.
#[tokio::test]
async fn decodes_the_json_symfony_sends() {
    let transport = MemoryTransport::new();
    let json: serde_json::Value = serde_json::from_str(r#"{"a":1,"b":2}"#).unwrap();
    transport.send(envelope(r"App\Message\Sum", &json));

    let outcomes = transport
        .drain(worker::consumer(transport.clone(), Services::for_tests()))
        .await;

    assert!(matches!(outcomes[..], [Outcome::Ack(_)]));
}
