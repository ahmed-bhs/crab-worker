//! Laravel's queues against real Redis, PostgreSQL and MariaDB: `docker compose up -d` then
//! `cargo test --all-features --test laravel -- --ignored`.
//!
//! The tables are Laravel 13's `jobs` and `failed_jobs`. `tests/interop/laravel.sh` runs the
//! same flows with Laravel itself on the other side.

use std::collections::HashMap;
use std::time::Duration;

use crab_worker::laravel::database::LaravelDatabaseTransport;
use crab_worker::laravel::redis::LaravelRedisTransport;
use crab_worker::laravel::{LaravelConfig, php};
use crab_worker::{Consumer, Envelope, HandlerError, Inspect, RetryPolicy};
use redis::AsyncCommands;
use serde::Deserialize;
use sqlx::{AnyPool, Row};
use tokio::sync::mpsc;

const POSTGRES: &[(&str, &str)] = &[
    ("DB_CONNECTION", "pgsql"),
    ("DB_HOST", "127.0.0.1"),
    ("DB_DATABASE", "postgres"),
    ("DB_USERNAME", "postgres"),
    ("DB_PASSWORD", "postgres"),
];
const MARIADB: &[(&str, &str)] = &[
    ("DB_CONNECTION", "mariadb"),
    ("DB_HOST", "127.0.0.1"),
    ("DB_DATABASE", "app"),
    ("DB_USERNAME", "app"),
    ("DB_PASSWORD", "app"),
];

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SendInvoice {
    order_id: i64,
    email: String,
}

fn config(dsn: &str, database: &[(&str, &str)], extra: &[(&str, &str)]) -> LaravelConfig {
    let vars: HashMap<String, String> = database
        .iter()
        .chain(extra)
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    LaravelConfig::from_dsn_and_env(dsn, |name| vars.get(name).cloned()).unwrap()
}

/// Laravel 13's migrations for the queue tables, on a fresh `queue` and `failed` table.
async fn tables(url: &str, jobs: &str, failed: &str) -> AnyPool {
    sqlx::any::install_default_drivers();
    let pool = AnyPool::connect(url).await.unwrap();
    let postgres = url.starts_with("postgres");
    let (id, text, unsigned_int, unsigned_tiny) = if postgres {
        ("BIGSERIAL PRIMARY KEY", "TEXT", "INTEGER", "SMALLINT")
    } else {
        (
            "BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY",
            "LONGTEXT",
            "INT UNSIGNED",
            "TINYINT UNSIGNED",
        )
    };
    for statement in [
        format!("DROP TABLE IF EXISTS {jobs}"),
        format!("DROP TABLE IF EXISTS {failed}"),
        format!(
            "CREATE TABLE {jobs} (id {id}, queue VARCHAR(255) NOT NULL, payload {text} NOT NULL, \
             attempts {unsigned_tiny} NOT NULL, reserved_at {unsigned_int} NULL, \
             available_at {unsigned_int} NOT NULL, created_at {unsigned_int} NOT NULL)"
        ),
        format!(
            "CREATE TABLE {failed} (id {id}, uuid VARCHAR(255) NOT NULL UNIQUE, connection {text} NOT NULL, \
             queue {text} NOT NULL, payload {text} NOT NULL, exception {text} NOT NULL, \
             failed_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)"
        ),
    ] {
        sqlx::query(&statement).execute(&pool).await.unwrap();
    }
    pool
}

/// MySQL's `TEXT` comes as bytes through `sqlx::Any`.
fn text(row: &sqlx::any::AnyRow, column: &str) -> String {
    row.try_get::<String, _>(column)
        .unwrap_or_else(|_| String::from_utf8(row.get::<Vec<u8>, _>(column)).unwrap())
}

fn invoice(order_id: i64) -> Envelope {
    Envelope::json(
        r"App\Jobs\SendInvoice",
        format!(r#"{{"orderId":{order_id},"email":"ada@example.com"}}"#),
    )
}

/// A worker that sends every job it handles to the channel, and fails when `fail` says so,
/// given the job and how many times its order was handled, this time included.
fn spawn<T>(
    transport: T,
    fail: fn(&SendInvoice, u32) -> Option<HandlerError>,
) -> (
    mpsc::UnboundedReceiver<SendInvoice>,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<crab_worker::Result<()>>,
)
where
    T: crab_worker::Transport + Send + Sync + 'static,
    T::Receipt: Send,
{
    let (handled, received) = mpsc::unbounded_channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(HashMap::<i64, u32>::new()));
    let worker = tokio::spawn(
        Consumer::new(transport)
            .retry_policy(RetryPolicy {
                delay: Duration::from_secs(1),
                ..RetryPolicy::default()
            })
            .handle(r"App\Jobs\SendInvoice", move |job: SendInvoice| {
                let handled = handled.clone();
                let attempt = {
                    let mut seen = seen.lock().unwrap();
                    let count = seen.entry(job.order_id).or_default();
                    *count += 1;
                    *count
                };
                async move {
                    let failure = fail(&job, attempt);
                    handled.send(job).unwrap();
                    failure.map_or(Ok(()), Err)
                }
            })
            .run_until(async move {
                stopped.await.ok();
            }),
    );
    (received, stop, worker)
}

async fn next(received: &mut mpsc::UnboundedReceiver<SendInvoice>) -> SendInvoice {
    tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .expect("no job handled within 10 s")
        .unwrap()
}

async fn eventually<F: AsyncFn() -> bool>(what: &str, check: F) {
    for _ in 0..50 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what}: not within 5 s");
}

// ---------------------------------------------------------------- Redis

async fn redis_keys(prefix: &str) -> redis::aio::MultiplexedConnection {
    let mut connection = redis::Client::open("redis://127.0.0.1:6379")
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let keys: Vec<String> = connection.keys(format!("{prefix}*")).await.unwrap();
    if !keys.is_empty() {
        let _: () = connection.del(keys).await.unwrap();
    }
    connection
}

#[tokio::test]
#[ignore = "needs Redis and PostgreSQL: docker compose up -d"]
async fn redis_queue_round_trip() {
    let prefix = "crab-test-redis-";
    let mut redis = redis_keys(prefix).await;
    let failed = tables(
        "postgresql://postgres:postgres@127.0.0.1:5432/postgres",
        "crab_jobs_unused",
        "failed_jobs_redis",
    )
    .await;
    // failed_jobs is fixed in Laravel; the test uses its own name through the table option.
    let mut config = config("laravel://redis?queue=rust", POSTGRES, &[("REDIS_PREFIX", prefix)]);
    config.failed_jobs.as_mut().unwrap().table = "failed_jobs_redis".into();
    let transport = LaravelRedisTransport::connect(&config).await.unwrap();

    // Sent as dispatch() would: a payload whose command is PHP's serialize().
    transport.send(&invoice(1)).await.unwrap();
    transport.send(&invoice(2)).await.unwrap();
    let queued: Vec<String> = redis.lrange(format!("{prefix}queues:rust"), 0, -1).await.unwrap();
    let payload: serde_json::Value = serde_json::from_str(&queued[0]).unwrap();
    assert_eq!(payload["attempts"], 0);
    assert_eq!(
        php::unserialize(payload["data"]["command"].as_str().unwrap()).unwrap()["orderId"],
        1
    );
    let stats = transport.stats().await.unwrap();
    assert_eq!(stats.ready, Some(2));

    // 1 succeeds; 2 fails once, is released with attempts = 1, then rejected for good.
    let (mut received, stop, worker) = spawn(transport, |job, _| match job.order_id {
        2 => Some(HandlerError::reject("unknown order 2")),
        _ => None,
    });
    assert_eq!(next(&mut received).await.order_id, 1);
    assert_eq!(next(&mut received).await.order_id, 2);

    eventually("the failed job is in failed_jobs", async || {
        sqlx::query("SELECT COUNT(*) AS n FROM failed_jobs_redis")
            .fetch_one(&failed)
            .await
            .unwrap()
            .get::<i64, _>("n")
            == 1
    })
    .await;
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    let row = sqlx::query("SELECT connection, queue, exception, payload FROM failed_jobs_redis")
        .fetch_one(&failed)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("connection"), "redis");
    assert_eq!(row.get::<String, _>("queue"), "rust");
    assert!(row.get::<String, _>("exception").contains("unknown order 2"));
    let failed_payload: serde_json::Value = serde_json::from_str(&row.get::<String, _>("payload")).unwrap();
    assert_eq!(failed_payload["attempts"], 1);

    for key in ["", ":reserved", ":delayed"] {
        let exists: bool = redis.exists(format!("{prefix}queues:rust{key}")).await.unwrap();
        assert!(!exists, "queues:rust{key} should be empty");
    }
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn redis_queue_releases_with_the_jobs_backoff() {
    let prefix = "crab-test-release-";
    let mut redis = redis_keys(prefix).await;
    let config = config(
        "laravel://redis?queue=rust",
        &[("DB_CONNECTION", "sqlite")],
        &[("REDIS_PREFIX", prefix)],
    );
    let transport = LaravelRedisTransport::connect(&config).await.unwrap();

    // As Laravel writes a job with `public $tries = 2; public $backoff = [1];`.
    let command = php::serialize(
        r"App\Jobs\SendInvoice",
        &serde_json::json!({"orderId": 3, "email": "ada@example.com"}),
    )
    .unwrap();
    let payload = serde_json::json!({
        "uuid": "8a3c-backoff", "displayName": r"App\Jobs\SendInvoice",
        "job": r"Illuminate\Queue\CallQueuedHandler@call", "maxTries": 2, "backoff": "1",
        "retryUntil": null, "data": {"commandName": r"App\Jobs\SendInvoice", "command": command},
        "id": "x", "attempts": 0,
    });
    let _: () = redis
        .rpush(format!("{prefix}queues:rust"), payload.to_string())
        .await
        .unwrap();

    // Fails on every attempt: tried twice ($tries = 2), then failed (logged: no database).
    let (mut received, stop, worker) = spawn(transport, |_, _| Some(HandlerError::retry("SMTP down")));
    next(&mut received).await;
    let started = std::time::Instant::now();
    next(&mut received).await;
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "the backoff was not waited"
    );
    eventually("nothing left", async || {
        let mut redis = redis.clone();
        let delayed: u64 = redis.zcard(format!("{prefix}queues:rust:delayed")).await.unwrap();
        let reserved: u64 = redis.zcard(format!("{prefix}queues:rust:reserved")).await.unwrap();
        delayed + reserved == 0
    })
    .await;
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
    assert!(received.try_recv().is_err(), "a third attempt was made");
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn redis_queue_fails_what_rust_cannot_run() {
    let prefix = "crab-test-closure-";
    let mut redis = redis_keys(prefix).await;
    let config = config(
        "laravel://redis?queue=rust",
        &[("DB_CONNECTION", "sqlite")],
        &[("REDIS_PREFIX", prefix)],
    );
    let transport = LaravelRedisTransport::connect(&config).await.unwrap();
    let closure = serde_json::json!({
        "uuid": "c-1", "displayName": "Closure", "job": r"Illuminate\Queue\CallQueuedHandler@call",
        "data": {"commandName": r"Illuminate\Queue\CallQueuedClosure", "command": "O:1:\"X\":0:{}"},
        "id": "c", "attempts": 0,
    });
    let _: () = redis
        .rpush(format!("{prefix}queues:rust"), closure.to_string())
        .await
        .unwrap();
    transport.send(&invoice(4)).await.unwrap();

    let (mut received, stop, worker) = spawn(transport, |_, _| None);
    // The closure is failed and skipped; the next job is handled.
    assert_eq!(next(&mut received).await.order_id, 4);
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}

// ---------------------------------------------------------------- Database

async fn database_round_trip(database: &[(&str, &str)], url: &str, jobs: &str, failed: &str) {
    let pool = tables(url, jobs, failed).await;
    let mut config = config(
        "laravel://database?queue=rust",
        database,
        &[("DB_QUEUE_TABLE", jobs), ("DB_QUEUE_RETRY_AFTER", "60")],
    );
    config.failed_jobs.as_mut().unwrap().table = failed.into();
    let transport = LaravelDatabaseTransport::connect(&config).await.unwrap();

    transport.send(&invoice(1)).await.unwrap();
    transport.send(&invoice(2)).await.unwrap();
    transport.send(&invoice(3)).await.unwrap();
    assert_eq!(transport.stats().await.unwrap().ready, Some(3));
    let peeked = transport.peek(10).await.unwrap();
    assert_eq!(peeked.len(), 3);
    assert_eq!(peeked[0].envelope.message_type(), Some(r"App\Jobs\SendInvoice"));

    // 1 succeeds; 2 fails once then succeeds; 3 is rejected.
    let (mut received, stop, worker) = spawn(transport, |job, attempt| match job.order_id {
        2 if attempt == 1 => Some(HandlerError::retry("timeout")),
        3 => Some(HandlerError::reject("order 3 was cancelled")),
        _ => None,
    });
    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.push(next(&mut received).await.order_id);
    }
    seen.sort_unstable();
    assert_eq!(seen, [1, 2, 2, 3]);

    let count = |sql: String| {
        let pool = pool.clone();
        async move { sqlx::query(&sql).fetch_one(&pool).await.unwrap().get::<i64, _>(0) }
    };
    eventually("every job is done", async || {
        count(format!("SELECT COUNT(*) FROM {jobs}")).await == 0
            && count(format!("SELECT COUNT(*) FROM {failed}")).await == 1
    })
    .await;
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();

    let row = sqlx::query(&format!("SELECT connection, queue, exception FROM {failed}"))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(text(&row, "connection"), "database");
    assert!(text(&row, "exception").contains("order 3 was cancelled"));
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn database_queue_on_postgresql() {
    database_round_trip(
        POSTGRES,
        "postgresql://postgres:postgres@127.0.0.1:5432/postgres",
        "crab_jobs",
        "crab_failed_jobs",
    )
    .await;
}

#[tokio::test]
#[ignore = "needs MariaDB: docker compose up -d"]
async fn database_queue_on_mariadb() {
    database_round_trip(
        MARIADB,
        "mysql://app:app@127.0.0.1:3306/app",
        "crab_jobs",
        "crab_failed_jobs",
    )
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn a_reservation_left_by_a_dead_worker_is_taken_again() {
    let url = "postgresql://postgres:postgres@127.0.0.1:5432/postgres";
    let pool = tables(url, "crab_jobs_expired", "crab_failed_expired").await;
    let mut config = config(
        "laravel://database?queue=rust&retry_after=1",
        POSTGRES,
        &[("DB_QUEUE_TABLE", "crab_jobs_expired")],
    );
    config.failed_jobs.as_mut().unwrap().table = "crab_failed_expired".into();
    let transport = LaravelDatabaseTransport::connect(&config).await.unwrap();
    transport.send(&invoice(5)).await.unwrap();
    // A worker reserved it, then died.
    sqlx::query("UPDATE crab_jobs_expired SET reserved_at = 1, attempts = 1")
        .execute(&pool)
        .await
        .unwrap();

    let (mut received, stop, worker) = spawn(transport, |_, _| None);
    assert_eq!(next(&mut received).await.order_id, 5);
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}
