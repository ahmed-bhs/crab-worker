//! Against a real Redis: `docker compose up -d` then `cargo test -- --ignored`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crab_worker::symfony::redis::{RedisOptions, RedisTransport};
use crab_worker::{Consumer, HandlerError, RetryPolicy};
use redis::AsyncCommands;
use serde::Deserialize;
use tokio::sync::mpsc;

fn url() -> String {
    std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into())
}

#[derive(Debug, Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

async fn connection(stream: &str) -> redis::aio::MultiplexedConnection {
    let mut connection = redis::Client::open(url())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = connection
        .del(&[stream.to_owned(), format!("{stream}__queue")])
        .await
        .unwrap();
    connection
}

/// As Symfony's Redis transport adds a message.
async fn send(connection: &mut redis::aio::MultiplexedConnection, stream: &str, body: &str) {
    let message = serde_json::json!({
        "body": body,
        "headers": { "type": "App\\Message\\Sum", "Content-Type": "application/json" },
    });
    let _: String = connection
        .xadd(stream, "*", &[("message", message.to_string())])
        .await
        .unwrap();
}

fn options(stream: &str) -> RedisOptions {
    RedisOptions {
        stream: stream.into(),
        block: Duration::from_millis(200),
        ..RedisOptions::default()
    }
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn consumes_and_deletes() {
    let stream = "crab_worker_consume";
    let mut connection = connection(stream).await;
    let transport = RedisTransport::connect(&url(), options(stream)).await.unwrap();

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

    send(&mut connection, stream, r#"{"a":1,"b":2}"#).await;

    let sum = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sum, 3);

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    let length: u64 = connection.xlen(stream).await.unwrap();
    assert_eq!(length, 0);
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn retry_goes_through_the_delayed_queue() {
    let stream = "crab_worker_retry";
    let mut connection = connection(stream).await;
    let transport = RedisTransport::connect(&url(), options(stream)).await.unwrap();

    let attempts = Arc::new(Mutex::new(0));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let (done, mut finished) = mpsc::unbounded_channel();

    let worker = tokio::spawn(
        Consumer::new(transport)
            .retry_policy(RetryPolicy {
                delay: Duration::from_millis(300),
                ..RetryPolicy::default()
            })
            .handle(r"App\Message\Sum", {
                let attempts = Arc::clone(&attempts);
                move |_: Sum| {
                    let attempts = Arc::clone(&attempts);
                    let done = done.clone();
                    async move {
                        let first = {
                            let mut attempts = attempts.lock().unwrap();
                            *attempts += 1;
                            *attempts == 1
                        };
                        if first {
                            return Err(HandlerError::retry("not yet"));
                        }
                        done.send(()).unwrap();
                        Ok(())
                    }
                }
            })
            .run_until(async move {
                stopped.await.ok();
            }),
    );

    send(&mut connection, stream, r#"{"a":1,"b":2}"#).await;

    tokio::time::timeout(Duration::from_secs(5), finished.recv())
        .await
        .unwrap()
        .unwrap();
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    assert_eq!(*attempts.lock().unwrap(), 2);
    let queued: u64 = connection.zcard(format!("{stream}__queue")).await.unwrap();
    assert_eq!(queued, 0);
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn connects_from_the_symfony_dsn() {
    let stream = "rust_messenger_dsn";
    let mut connection = connection(stream).await;
    let transport = crab_worker::connect(&format!("{}/{stream}", url())).await.unwrap();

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

    send(&mut connection, stream, r#"{"a":20,"b":22}"#).await;

    let sum = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sum, 42);

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}
