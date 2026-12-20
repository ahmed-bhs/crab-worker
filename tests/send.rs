//! `Sender` writes what a Symfony worker reads: sent, then received by the same transport.

use std::time::Duration;

use crab_worker::{Message, Sender, Transport};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InvoiceComputed {
    order_id: i64,
    total_cents: i64,
}

impl Message for InvoiceComputed {
    const TYPE: &'static str = r"App\Message\InvoiceComputed";
}

async fn round_trip(dsn: &str) {
    let sent = InvoiceComputed {
        order_id: 42,
        total_cents: 12_900,
    };
    // Connect the receiving side first, so that the AMQP queue and the Redis group exist.
    let transport = crab_worker::connect(dsn).await.unwrap();
    Sender::connect(dsn).await.unwrap().send(&sent).await.unwrap();

    let delivery = tokio::time::timeout(Duration::from_secs(5), transport.receive())
        .await
        .expect("the message arrives")
        .unwrap();

    assert_eq!(delivery.envelope.message_type(), Some(InvoiceComputed::TYPE));
    assert_eq!(delivery.envelope.header("Content-Type"), Some("application/json"));
    assert_eq!(delivery.envelope.body(), r#"{"orderId":42,"totalCents":12900}"#);
    transport.ack(delivery.receipt).await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn sends_to_postgres() {
    let url = "postgresql://postgres:postgres@localhost:5432/postgres";
    let pool = sqlx::PgPool::connect(url).await.unwrap();
    sqlx::query("DROP TABLE IF EXISTS rust_messenger_send")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE rust_messenger_send (
            id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL, headers TEXT NOT NULL, queue_name VARCHAR(190) NOT NULL,
            created_at TIMESTAMP(0) NOT NULL, available_at TIMESTAMP(0) NOT NULL, delivered_at TIMESTAMP(0) DEFAULT NULL
        )",
    )
    .execute(&pool)
    .await
    .unwrap();

    round_trip(&format!("{url}?table_name=rust_messenger_send&queue_name=php")).await;
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn sends_to_redis() {
    let mut connection = redis::Client::open("redis://localhost:6379")
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("DEL")
        .arg("rust_messenger_send")
        .query_async(&mut connection)
        .await
        .unwrap();

    round_trip("redis://localhost:6379/rust_messenger_send").await;
}

#[tokio::test]
#[ignore = "needs RabbitMQ: docker compose up -d"]
async fn sends_to_amqp() {
    round_trip("amqp://guest:guest@localhost:5672/%2f/rust_messenger_send").await;
}
