//! What production does to a worker, for each broker: a connection cut while a message is being
//! handled, and a stop that does not wait for the handlers.
//!
//! `docker compose up -d` then `cargo test -- --ignored`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crab_worker::laravel::LaravelConfig;
use crab_worker::laravel::redis::LaravelRedisTransport;
use crab_worker::{AnyTransport, Consumer, Envelope, Inspect, Message, Stats};
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

/// Relays to a broker, until it is cut.
struct Proxy {
    port: u16,
    target: &'static str,
    relay: tokio::task::JoinHandle<()>,
}

impl Proxy {
    async fn to(target: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        Self {
            port,
            target,
            relay: tokio::spawn(relay(listener, target)),
        }
    }

    /// Closes every connection and refuses new ones for `duration`.
    async fn cut(&mut self, duration: Duration) {
        self.relay.abort();
        let _ = (&mut self.relay).await;
        tokio::time::sleep(duration).await;
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.unwrap();
        self.relay = tokio::spawn(relay(listener, self.target));
    }
}

async fn relay(listener: TcpListener, target: &'static str) {
    // Dropped, and so its connections closed, when the task is aborted.
    let mut connections = JoinSet::new();
    loop {
        let (mut client, _) = listener.accept().await.unwrap();
        connections.spawn(async move {
            let mut broker = TcpStream::connect(target).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut broker).await;
        });
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Work {
    id: u32,
    millis: u64,
}

impl Message for Work {
    const TYPE: &'static str = r"App\Message\Work";
}

/// Cuts the connection of a worker handling a message, then checks that it finishes that
/// message and handles the next ones. Returns how many times each message was handled.
async fn survives_a_cut(proxy: &mut Proxy, connect: impl AsyncFn() -> AnyTransport) -> HashMap<u32, u32> {
    let sender = connect().await;
    let transport = connect().await;
    let handled = Arc::new(Mutex::new(HashMap::<u32, u32>::new()));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(
        Consumer::new(transport)
            .concurrency(4)
            .route({
                let handled = Arc::clone(&handled);
                move |work: Work| {
                    let handled = Arc::clone(&handled);
                    async move {
                        *handled.lock().unwrap().entry(work.id).or_default() += 1;
                        tokio::time::sleep(Duration::from_millis(work.millis)).await;
                        Ok(())
                    }
                }
            })
            .run_until(async {
                stopped.await.ok();
            }),
    );
    let seen = async |id: u32| {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !handled.lock().unwrap().contains_key(&id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("message {id} was not handled"));
    };

    // Handled when the connection is already cut: acknowledging it fails at first.
    sender.send(&work(1, 400)).await.unwrap();
    seen(1).await;
    proxy.cut(Duration::from_millis(1200)).await;

    // The sender connects again too; its first error may be how it learns of the cut.
    let mut sent = sender.send(&work(2, 0)).await;
    for _ in 0..20 {
        if sent.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        sent = sender.send(&work(2, 0)).await;
    }
    sent.unwrap();
    seen(2).await;

    // Every message is gone from the broker.
    let left = async {
        loop {
            let count = total(&connect().await.stats().await.unwrap());
            if 0 == count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), left)
        .await
        .expect("messages are left on the broker");

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
    Arc::try_unwrap(handled).unwrap().into_inner().unwrap()
}

/// Stops a worker whose handlers never end, then checks that another one gets every message.
async fn gives_back_when_stopped(connect: impl AsyncFn() -> AnyTransport) {
    let sender = connect().await;
    for id in 1..=5 {
        sender.send(&work(id, 0)).await.unwrap();
    }

    // Two are being handled when it stops; some transports read the others in advance.
    Consumer::new(connect().await)
        .concurrency(2)
        .shutdown_timeout(Duration::from_millis(100))
        .route(|_: Work| async { std::future::pending().await })
        .run_until(tokio::time::sleep(Duration::from_millis(700)))
        .await
        .unwrap();

    // RabbitMQ does not tell what is in progress.
    let stats = connect().await.stats().await.unwrap();
    assert_eq!(stats.in_progress.unwrap_or(0), 0, "{stats:?}");

    let (handled, mut received) = tokio::sync::mpsc::unbounded_channel();
    let all = async {
        let mut ids = Vec::new();
        while ids.len() < 5 {
            ids.push(received.recv().await.unwrap());
        }
        ids.sort_unstable();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    };
    tokio::time::timeout(
        Duration::from_secs(10),
        Consumer::new(connect().await)
            .route(move |work: Work| {
                handled.send(work.id).unwrap();
                async { Ok(()) }
            })
            .run_until(all),
    )
    .await
    .expect("another worker gets the messages at once")
    .unwrap();

    assert_eq!(total(&connect().await.stats().await.unwrap()), 0);
}

fn work(id: u32, millis: u64) -> Envelope {
    Envelope::of(&Work { id, millis }).unwrap()
}

fn total(stats: &Stats) -> u64 {
    [stats.ready, stats.delayed, stats.in_progress]
        .into_iter()
        .flatten()
        .sum()
}

async fn connect(dsn: &str) -> AnyTransport {
    crab_worker::connect(dsn).await.unwrap()
}

/// A name of its own for each run, so that nothing is left from the last one.
fn unique(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("crab_cut_{name}_{nanos}")
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d"]
async fn symfony_redis() {
    let mut proxy = Proxy::to("127.0.0.1:6379").await;
    let dsn = format!("redis://127.0.0.1:{}/{}", proxy.port, unique("redis"));

    let handled = survives_a_cut(&mut proxy, async || connect(&dsn).await).await;
    gives_back_when_stopped(async || connect(&dsn).await).await;

    assert_eq!(handled[&1], 1, "the acknowledgement was tried again, not the handler");
}

#[tokio::test]
#[ignore = "needs RabbitMQ: docker compose up -d"]
async fn symfony_amqp() {
    let mut proxy = Proxy::to("127.0.0.1:5672").await;
    let queue = unique("amqp");
    let dsn = format!("amqp://guest:guest@127.0.0.1:{}/%2f/{queue}", proxy.port);

    let handled = survives_a_cut(&mut proxy, async || connect(&dsn).await).await;
    gives_back_when_stopped(async || connect(&dsn).await).await;

    // RabbitMQ requeues what a lost connection had not acknowledged: handled again.
    assert!(handled[&1] <= 2, "{handled:?}");

    let connection = lapin::Connection::connect(
        "amqp://guest:guest@127.0.0.1:5672/%2f",
        lapin::ConnectionProperties::default(),
    )
    .await
    .unwrap();
    let channel = connection.create_channel().await.unwrap();
    channel
        .queue_delete(queue.as_str().into(), lapin::options::QueueDeleteOptions::default())
        .await
        .unwrap();
    channel
        .exchange_delete(queue.as_str().into(), lapin::options::ExchangeDeleteOptions::default())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn symfony_doctrine() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("crab_worker=debug")
        .with_test_writer()
        .try_init();
    let pool = sqlx::PgPool::connect("postgresql://postgres:postgres@127.0.0.1:5432/postgres")
        .await
        .unwrap();
    let table = unique("doctrine");
    sqlx::query(&format!(
        "CREATE TABLE {table} (id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL, headers TEXT NOT NULL, \
         queue_name VARCHAR(190) NOT NULL, created_at TIMESTAMP NOT NULL, available_at TIMESTAMP NOT NULL, \
         delivered_at TIMESTAMP)"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let mut proxy = Proxy::to("127.0.0.1:5432").await;
    let dsn = format!(
        "postgresql://postgres:postgres@127.0.0.1:{}/postgres?table_name={table}&queue_name=rust",
        proxy.port
    );

    let handled = survives_a_cut(&mut proxy, async || connect(&dsn).await).await;
    gives_back_when_stopped(async || connect(&dsn).await).await;

    sqlx::query(&format!("DROP TABLE {table}"))
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(handled[&1], 1, "the acknowledgement was tried again, not the handler");
}

#[tokio::test]
#[ignore = "needs Redis and PostgreSQL: docker compose up -d"]
async fn laravel_redis() {
    let mut proxy = Proxy::to("127.0.0.1:6379").await;
    let port = proxy.port.to_string();
    let config =
        LaravelConfig::from_dsn_and_env(
            &format!("laravel://redis?queue={}", unique("laravel")),
            |name| match name {
                "REDIS_PORT" => Some(port.clone()),
                "REDIS_HOST" | "DB_HOST" => Some("127.0.0.1".into()),
                "DB_CONNECTION" => Some("pgsql".into()),
                "DB_DATABASE" | "DB_USERNAME" | "DB_PASSWORD" => Some("postgres".into()),
                _ => None,
            },
        )
        .unwrap();
    let connect = async || AnyTransport::LaravelRedis(LaravelRedisTransport::connect(&config).await.unwrap());

    let handled = survives_a_cut(&mut proxy, connect).await;
    gives_back_when_stopped(connect).await;

    assert_eq!(handled[&1], 1, "the acknowledgement was tried again, not the handler");
}
