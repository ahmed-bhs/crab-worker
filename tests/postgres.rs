//! Against a real PostgreSQL: `docker compose up -d` then `cargo test -- --ignored`.
//!
//! The table has the schema of Symfony's Doctrine transport, and messages are sent the way
//! Symfony sends them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crab_worker::symfony::doctrine::{DoctrineOptions, DoctrineTransport};
use crab_worker::{Consumer, HandlerError, RetryPolicy, Transport};
use serde::Deserialize;
use sqlx::PgPool;
use tokio::sync::mpsc;

fn dsn() -> String {
    std::env::var("POSTGRES_DSN").unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".into())
}

#[derive(Debug, Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

/// A table of its own per test, with Symfony's schema.
async fn symfony_table(pool: &PgPool, table: &str) {
    sqlx::query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(&format!(
        "CREATE TABLE {table} (
            id BIGSERIAL PRIMARY KEY,
            body TEXT NOT NULL,
            headers TEXT NOT NULL,
            queue_name VARCHAR(190) NOT NULL,
            created_at TIMESTAMP(0) WITHOUT TIME ZONE NOT NULL,
            available_at TIMESTAMP(0) WITHOUT TIME ZONE NOT NULL,
            delivered_at TIMESTAMP(0) WITHOUT TIME ZONE DEFAULT NULL
        )"
    ))
    .execute(pool)
    .await
    .unwrap();
}

/// As Symfony's Doctrine transport sends: an insert in UTC (seconds truncated), then `pg_notify`.
async fn send(pool: &PgPool, table: &str, queue: &str, body: &str) {
    sqlx::query(&format!(
        "INSERT INTO {table} (body, headers, queue_name, created_at, available_at)
         VALUES ($1, $2, $3, date_trunc('second', timezone('UTC', now())), date_trunc('second', timezone('UTC', now())))"
    ))
    .bind(body)
    .bind(r#"{"type":"App\\Message\\Sum","Content-Type":"application/json"}"#)
    .bind(queue)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(table)
        .bind(queue)
        .execute(pool)
        .await
        .unwrap();
}

async fn rows(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

fn options(table: &str) -> DoctrineOptions {
    DoctrineOptions {
        table_name: table.into(),
        queue_name: "rust".into(),
        check_delayed_interval: Duration::from_millis(200),
        ..DoctrineOptions::default()
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn consumes_on_notify_and_deletes() {
    let pool = PgPool::connect(&dsn()).await.unwrap();
    let table = "crab_worker_notify";
    symfony_table(&pool, table).await;

    let transport = DoctrineTransport::connect(&dsn(), options(table)).await.unwrap();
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

    send(&pool, table, "rust", r#"{"a":1,"b":2}"#).await;
    send(&pool, table, "php", r#"{"a":100,"b":200}"#).await;

    let sum = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sum, 3);

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    // The handled message is deleted; the other queue's message is left alone.
    assert_eq!(rows(&pool, table).await, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn retries_then_rejects() {
    let pool = PgPool::connect(&dsn()).await.unwrap();
    let table = "crab_worker_retry";
    symfony_table(&pool, table).await;

    let transport = DoctrineTransport::connect(&dsn(), options(table)).await.unwrap();
    let attempts = Arc::new(Mutex::new(0));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();

    send(&pool, table, "rust", r#"{"a":1,"b":2}"#).await;

    let worker = tokio::spawn(
        Consumer::new(transport)
            .retry_policy(RetryPolicy {
                delay: Duration::from_secs(1),
                ..RetryPolicy::default()
            })
            .handle(r"App\Message\Sum", {
                let attempts = Arc::clone(&attempts);
                move |_: Sum| {
                    let attempts = Arc::clone(&attempts);
                    async move {
                        let mut attempts = attempts.lock().unwrap();
                        *attempts += 1;
                        if 1 == *attempts {
                            return Err(HandlerError::retry("not yet"));
                        }
                        Err(HandlerError::reject("never"))
                    }
                }
            })
            .run_until(async move {
                stopped.await.ok();
            }),
    );

    tokio::time::timeout(Duration::from_secs(10), async {
        while rows(&pool, table).await > 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the message was not rejected in time");

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    assert_eq!(*attempts.lock().unwrap(), 2);
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn stopping_gives_back_the_claimed_batch() {
    let pool = PgPool::connect(&dsn()).await.unwrap();
    let table = "rust_messenger_close";
    symfony_table(&pool, table).await;
    for _ in 0..5 {
        send(&pool, table, "rust", r#"{"a":1,"b":2}"#).await;
    }

    let transport = DoctrineTransport::connect(&dsn(), options(table)).await.unwrap();
    let handled = Arc::new(Mutex::new(0));
    let (first, mut first_handled) = mpsc::unbounded_channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();

    let worker = tokio::spawn(
        Consumer::new(transport)
            .handle(r"App\Message\Sum", {
                let handled = Arc::clone(&handled);
                move |_: Sum| {
                    let (handled, first) = (Arc::clone(&handled), first.clone());
                    async move {
                        *handled.lock().unwrap() += 1;
                        let _ = first.send(());
                        Ok(())
                    }
                }
            })
            .run_until(async move {
                stopped.await.ok();
            }),
    );

    tokio::time::timeout(Duration::from_secs(5), first_handled.recv())
        .await
        .unwrap();
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    // The whole batch was claimed at once; what was not handled is available again.
    let still_claimed: i64 =
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE delivered_at IS NOT NULL"))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(still_claimed, 0);
    assert_eq!(rows(&pool, table).await + *handled.lock().unwrap(), 5);
}

/// A worker can stop at any moment of a claim: before it starts, while PostgreSQL answers, or
/// just after. No message may stay claimed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn stopping_while_claiming_loses_no_message() {
    let pool = PgPool::connect(&dsn()).await.unwrap();
    let table = "rust_messenger_cancel";
    symfony_table(&pool, table).await;
    for _ in 0..3 {
        send(&pool, table, "rust", r#"{"a":1,"b":2}"#).await;
    }
    let transport = DoctrineTransport::connect(&dsn(), options(table)).await.unwrap();

    for round in 0..600 {
        let moment = Duration::from_micros(round * 5);
        let received = tokio::select! {
            biased;
            () = async { let start = std::time::Instant::now(); while start.elapsed() < moment { tokio::task::yield_now().await; } } => None,
            delivery = transport.receive() => Some(delivery.unwrap()),
        };
        transport.close().await.unwrap();

        // A claim still on its way would show up a little later.
        if 0 == round % 20 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let claimed: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE delivered_at IS NOT NULL"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(claimed, i64::from(received.is_some()), "stopped after {moment:?}");
        if let Some(delivery) = received {
            transport
                .retry(delivery.receipt, delivery.envelope, Duration::ZERO)
                .await
                .unwrap();
        }
    }
}
