//! Against a real `RabbitMQ`: `docker compose up -d` then `cargo test -- --ignored`.

use std::time::Duration;

use crab_worker::Consumer;
use crab_worker::symfony::amqp::{AmqpOptions, AmqpTransport};
use lapin::options::{BasicPublishOptions, QueueDeleteOptions};
use lapin::types::{AMQPValue, FieldTable, LongString, ShortString};
use lapin::{BasicProperties, Connection, ConnectionProperties};
use serde::Deserialize;
use tokio::sync::mpsc;

fn uri() -> String {
    std::env::var("AMQP_URI").unwrap_or_else(|_| "amqp://guest:guest@localhost:5672/%2f".into())
}

#[derive(Debug, Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

#[tokio::test]
#[ignore = "needs RabbitMQ: docker compose up -d"]
async fn consumes_with_symfony_headers() {
    let queue = "crab_worker_consume";
    let connection = Connection::connect(&uri(), ConnectionProperties::default())
        .await
        .unwrap();
    let channel = connection.create_channel().await.unwrap();
    channel
        .queue_delete(queue.into(), QueueDeleteOptions::default())
        .await
        .unwrap();

    let transport = AmqpTransport::connect(
        &uri(),
        AmqpOptions {
            queue: queue.into(),
            ..AmqpOptions::default()
        },
    )
    .await
    .unwrap();

    // As Symfony's AMQP sender publishes: headers in the AMQP headers, Content-Type as property.
    let mut headers = FieldTable::default();
    headers.insert(
        ShortString::from("type"),
        AMQPValue::LongString(LongString::from(r"App\Message\Sum")),
    );
    channel
        .basic_publish(
            "".into(),
            queue.into(),
            BasicPublishOptions::default(),
            br#"{"a":1,"b":2}"#,
            BasicProperties::default()
                .with_headers(headers)
                .with_content_type(ShortString::from("application/json")),
        )
        .await
        .unwrap()
        .await
        .unwrap();

    let (sums, mut received) = mpsc::unbounded_channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();

    let worker = tokio::spawn(
        Consumer::new(transport)
            .handle(r"App\Message\Sum", move |sum: Sum| {
                let sums = sums.clone();
                async move {
                    sums.send(sum.a + sum.b).unwrap();
                    Ok(())
                }
            })
            .run_until(async move {
                stopped.await.ok();
            }),
    );

    let sum = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sum, 3);

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}
