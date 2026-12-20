//! Throughput of one worker: fills a transport with N messages, then times how long the
//! consumer takes to handle them all.
//!
//! ```text
//! docker compose up -d
//! cargo run --release --example bench -- <postgres|redis|amqp> [messages] [concurrency] [handler wait ms]
//! cargo run --release --example bench -- redis 20000 64 300
//!
//! # Or in two steps, to compare with another worker on the same messages (bench/compare.sh):
//! cargo run --release --example bench -- fill redis 20000
//! cargo run --release --example bench -- consume redis 20000 64
//!
//! # A steady load for a worker already running, 100 messages a second (bench/vm.py):
//! cargo run --release --example bench -- feed amqp 6000 100
//! ```

// Counts and rates: precision loss is irrelevant here.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crab_worker::symfony::amqp::{AmqpOptions, AmqpTransport};
use crab_worker::symfony::doctrine::{DoctrineOptions, DoctrineTransport};
use crab_worker::symfony::redis::{RedisOptions, RedisTransport};
use crab_worker::{Consumer, Transport};
use lapin::options::{BasicPublishOptions, QueueDeclareOptions, QueueDeleteOptions};
use lapin::types::{AMQPValue, FieldTable, LongString, ShortString};
use lapin::{BasicProperties, Connection, ConnectionProperties};
use serde::Deserialize;
use tokio::sync::Notify;

const TYPE: &str = r"App\Message\Sum";
const BODY: &str = r#"{"a":1,"b":2}"#;
const HEADERS: &str = r#"{"type":"App\\Message\\Sum","Content-Type":"application/json"}"#;

#[derive(Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Fill,
    Feed,
    Consume,
    Both,
}

struct Args {
    mode: Mode,
    transport: String,
    messages: usize,
    concurrency: usize,
    wait: Duration,
}

fn args() -> Args {
    let mut args = std::env::args().skip(1).peekable();
    let mode = match args.peek().map(String::as_str) {
        Some("fill") => Mode::Fill,
        Some("feed") => Mode::Feed,
        Some("consume") => Mode::Consume,
        _ => Mode::Both,
    };
    if mode != Mode::Both {
        args.next();
    }
    let transport = args.next().unwrap_or_else(|| "redis".into());
    let mut number = |default: u64| args.next().and_then(|arg| arg.parse().ok()).unwrap_or(default);

    Args {
        mode,
        transport,
        messages: number(10_000) as usize,
        concurrency: number(64) as usize,
        wait: Duration::from_millis(number(0)),
    }
}

#[tokio::main]
async fn main() {
    let args = args();

    if args.mode == Mode::Feed {
        // The second number is a rate here, not a concurrency.
        match args.transport.as_str() {
            "redis" => feed_redis(args.messages, args.concurrency).await,
            "amqp" => feed_amqp(args.messages, args.concurrency).await,
            other => panic!("feed does not know `{other}`: redis or amqp"),
        }
        return;
    }
    if args.mode != Mode::Consume {
        match args.transport.as_str() {
            "postgres" => fill_postgres(args.messages).await,
            "redis" => fill_redis(args.messages).await,
            "amqp" => fill_amqp(args.messages).await,
            other => panic!("unknown transport `{other}`: postgres, redis or amqp"),
        }
    }
    if args.mode == Mode::Fill {
        println!("{:<9} {:>7} messages sent", args.transport, args.messages);
        return;
    }

    let elapsed = match args.transport.as_str() {
        "postgres" => consume(postgres().await, &args).await,
        "redis" => consume(redis().await, &args).await,
        "amqp" => consume(amqp().await, &args).await,
        other => panic!("unknown transport `{other}`: postgres, redis or amqp"),
    };

    println!(
        "{:<9} {:>7} messages  concurrency {:>4}  handler wait {:>4} ms  {:>7.2} s  {:>8.0} msg/s",
        args.transport,
        args.messages,
        args.concurrency,
        args.wait.as_millis(),
        elapsed.as_secs_f64(),
        args.messages as f64 / elapsed.as_secs_f64(),
    );
}

/// Handles every message, then stops: the time covers receiving, decoding, handling and acknowledging.
async fn consume<T: Transport>(transport: T, args: &Args) -> Duration {
    let handled = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(Notify::new());
    let (target, wait) = (args.messages, args.wait);

    let consumer = Consumer::new(transport).concurrency(args.concurrency).handle(TYPE, {
        let (handled, done) = (Arc::clone(&handled), Arc::clone(&done));
        move |sum: Sum| {
            let (handled, done) = (Arc::clone(&handled), Arc::clone(&done));
            async move {
                std::hint::black_box(sum.a + sum.b);
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                if handled.fetch_add(1, Ordering::SeqCst) + 1 == target {
                    done.notify_one();
                }
                Ok(())
            }
        }
    });

    let start = Instant::now();
    consumer
        .run_until(async move { done.notified().await })
        .await
        .expect("the consumer failed");
    start.elapsed()
}

fn postgres_dsn() -> String {
    std::env::var("POSTGRES_DSN").unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".into())
}

fn redis_url() -> String {
    std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into())
}

fn amqp_uri() -> String {
    std::env::var("AMQP_URI").unwrap_or_else(|_| "amqp://guest:guest@localhost:5672/%2f".into())
}

async fn fill_postgres(messages: usize) {
    let pool = sqlx::PgPool::connect(&postgres_dsn()).await.unwrap();

    for statement in [
        "DROP TABLE IF EXISTS bench_messages",
        "CREATE TABLE bench_messages (
            id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL, headers TEXT NOT NULL, queue_name VARCHAR(190) NOT NULL,
            created_at TIMESTAMP(0) NOT NULL, available_at TIMESTAMP(0) NOT NULL, delivered_at TIMESTAMP(0) DEFAULT NULL
        )",
        "CREATE INDEX ON bench_messages (queue_name, available_at, delivered_at, id)",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }

    sqlx::query(
        "INSERT INTO bench_messages (body, headers, queue_name, created_at, available_at)
         SELECT $1, $2, 'bench', timezone('UTC', now()) - interval '1 second', timezone('UTC', now()) - interval '1 second'
         FROM generate_series(1, $3)",
    )
    .bind(BODY)
    .bind(HEADERS)
    .bind(messages as i64)
    .execute(&pool)
    .await
    .unwrap();
}

async fn postgres() -> DoctrineTransport {
    let options = DoctrineOptions {
        table_name: "bench_messages".into(),
        queue_name: "bench".into(),
        ..DoctrineOptions::default()
    };
    DoctrineTransport::connect(&postgres_dsn(), options).await.unwrap()
}

async fn fill_redis(messages: usize) {
    let mut connection = redis::Client::open(redis_url())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("DEL")
        .arg("bench")
        .arg("bench__queue")
        .query_async(&mut connection)
        .await
        .unwrap();

    let entry = redis_entry();
    for chunk in (0..messages).collect::<Vec<_>>().chunks(1_000) {
        let mut pipe = redis::pipe();
        for _ in chunk {
            pipe.cmd("XADD")
                .arg("bench")
                .arg("*")
                .arg("message")
                .arg(&entry)
                .ignore();
        }
        let _: () = pipe.query_async(&mut connection).await.unwrap();
    }
}

/// A message as Symfony's Redis transport writes it.
fn redis_entry() -> String {
    serde_json::json!({ "body": BODY, "headers": serde_json::from_str::<serde_json::Value>(HEADERS).unwrap() })
        .to_string()
}

/// Adds `messages` to the stream at `rate` per second, as a web application would.
async fn feed_redis(messages: usize, rate: usize) {
    let mut connection = redis::Client::open(redis_url())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let entry = redis_entry();
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / rate as f64));
    for _ in 0..messages {
        tick.tick().await;
        let _: String = redis::cmd("XADD")
            .arg("bench")
            .arg("*")
            .arg("message")
            .arg(&entry)
            .query_async(&mut connection)
            .await
            .unwrap();
    }
}

async fn redis() -> RedisTransport {
    let options = RedisOptions {
        stream: "bench".into(),
        ..RedisOptions::default()
    };
    RedisTransport::connect(&redis_url(), options).await.unwrap()
}

async fn fill_amqp(messages: usize) {
    let connection = Connection::connect(&amqp_uri(), ConnectionProperties::default())
        .await
        .unwrap();
    let channel = connection.create_channel().await.unwrap();
    channel
        .queue_delete("bench".into(), QueueDeleteOptions::default())
        .await
        .unwrap();
    // Durable, as Symfony declares it.
    channel
        .queue_declare(
            "bench".into(),
            QueueDeclareOptions {
                durable: true,
                ..QueueDeclareOptions::default()
            },
            FieldTable::default(),
        )
        .await
        .unwrap();

    for _ in 0..messages {
        publish(&channel).await;
    }
    // Closing waits for the broker to have every message.
    channel.close(200, "sent".into()).await.unwrap();
    connection.close(200, "sent".into()).await.unwrap();
}

/// A message as Symfony's AMQP transport writes it.
async fn publish(channel: &lapin::Channel) {
    let mut headers = FieldTable::default();
    headers.insert(ShortString::from("type"), AMQPValue::LongString(LongString::from(TYPE)));
    let properties = BasicProperties::default()
        .with_headers(headers)
        .with_content_type(ShortString::from("application/json"))
        .with_delivery_mode(2);
    channel
        .basic_publish(
            "".into(),
            "bench".into(),
            BasicPublishOptions::default(),
            BODY.as_bytes(),
            properties,
        )
        .await
        .unwrap();
}

/// Publishes `messages` to the queue at `rate` per second, as a web application would.
async fn feed_amqp(messages: usize, rate: usize) {
    let connection = Connection::connect(&amqp_uri(), ConnectionProperties::default())
        .await
        .unwrap();
    let channel = connection.create_channel().await.unwrap();
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / rate as f64));
    for _ in 0..messages {
        tick.tick().await;
        publish(&channel).await;
    }
    channel.close(200, "sent".into()).await.unwrap();
    connection.close(200, "sent".into()).await.unwrap();
}

async fn amqp() -> AmqpTransport {
    let options = AmqpOptions {
        queue: "bench".into(),
        prefetch: 500,
        ..AmqpOptions::default()
    };
    AmqpTransport::connect(&amqp_uri(), options).await.unwrap()
}
