# crab-worker

[![CI](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml/badge.svg)](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/crab-worker.svg)](https://crates.io/crates/crab-worker)
[![docs.rs](https://img.shields.io/docsrs/crab-worker)](https://docs.rs/crab-worker)
[![MSRV 1.88](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
[![clippy pedantic](https://img.shields.io/badge/clippy-pedantic-brightgreen.svg)](Cargo.toml)

A Rust worker for Symfony Messenger and Laravel queues.

PHP keeps dispatching as usual. A Rust worker reads the same queue, runs your handler, then
acknowledges, retries or fails the message exactly like `messenger:consume` or `queue:work` would.

<p align="center"><img src="docs/php-vs-rust.svg" alt="Under the same load, the PHP worker falls behind while the Rust worker keeps the queue empty" width="100%"></p>

## Why

A `messenger:consume` or `queue:work` process handles one message at a time. When handlers wait
on an API or a database, the queue grows, and the answer is more processes, each loading the
whole framework in memory. Symfony 8.2's `--concurrency` does the same for you: one child
process per slot.

A crab-worker worker is one native process running many handlers at once on async tasks.
While one message waits, the others move on, and memory stays flat.

Use it for the messages that hurt: high volume, slow I/O, heavy CPU. Keep the rest in PHP. You
move one message class at a time, through Symfony's routing or Laravel's `onQueue()`.

**What it does:** consumes messages, runs your handler, acknowledges, retries or fails them; sends
messages back to PHP.

**What it does not do:** run PHP middlewares, Symfony stamps or failure transports, Laravel
chains, batches, closures or encrypted jobs. Those stay in PHP.

## Requirements

- Rust 1.88 or later
- **Symfony** Messenger on PostgreSQL (Doctrine), RabbitMQ or Redis 5+, with Symfony's JSON
  serializer on that transport: `messenger.transport.symfony_serializer`
- **or Laravel** 11+ queues on Redis, or on the database with PostgreSQL, MySQL or MariaDB

## Install

```bash
cargo add crab-worker serde --features serde/derive
cargo add tokio --features macros,rt-multi-thread,signal
```

PostgreSQL, RabbitMQ and Redis are enabled by default; add `mysql` for MySQL and MariaDB. To build
only what you use:

```toml
crab-worker = { version = "0.1", default-features = false, features = ["redis"] }
```

## Configure

One variable, `CRAB_WORKER_DSN`, in the PHP app's `.env`, read by both sides.

### Symfony

```dotenv
# .env
CRAB_WORKER_DSN=doctrine://default?queue_name=rust
# or amqp://guest:guest@localhost:5672/%2f/rust
# or redis://localhost:6379/rust
```

```yaml
# config/packages/messenger.yaml
framework:
    messenger:
        transports:
            rust:
                dsn: '%env(CRAB_WORKER_DSN)%'
                serializer: messenger.transport.symfony_serializer
        routing:
            App\Message\Sum: rust
```

The serializer matters: it writes JSON with the PHP class in a `type` header, which is what the
Rust side decodes and routes on.

Put transport options in the DSN rather than in `messenger.yaml` (`queue_name`, `table_name`,
`redeliver_timeout`, `prefetch_count`…), so the worker sees them too. A `doctrine://` DSN takes its
connection from `DATABASE_URL`, like Symfony.

### Shared, and what is not

| What                                   | Where                                         | Twice? |
|----------------------------------------|-----------------------------------------------|--------|
| Transport DSN and its options          | `.env`, read by both                          | No     |
| Database (`DATABASE_URL`)              | `.env`, read by both                          | No     |
| Which classes go to Rust               | `routing` in `messenger.yaml`                 | No     |
| Message shape                          | PHP class **and** Rust struct                 | **Yes**: keep fields in step |
| Retries                                | `retry_strategy` is not read by Rust: `.retry_policy(..)` | **Yes**, if not Symfony's defaults |
| Environment in production              | Rust does not read `.env` files, nor `.env.local.php` | **Yes**: give the worker the same variables (systemd, Docker, Kubernetes) |

Locally, the worker template's `Makefile` loads Symfony's `.env` and `.env.local` for you.

### Laravel

```dotenv
# .env: Laravel's own variables (QUEUE_CONNECTION, REDIS_HOST, DB_HOST...) are read as they are
CRAB_WORKER_DSN=laravel://?queue=rust
# or laravel://redis?queue=rust, laravel://database?queue=rust
```

```php
SendInvoice::dispatch($order)->onQueue('rust');
```

The job's properties reach Rust as JSON, its class as message type; `$tries`, `$backoff` and
`retryUntil()` apply, and jobs that fail for good land in `failed_jobs`, so `queue:failed` and
`queue:retry` work as usual. Details and limits: [docs/laravel.md](docs/laravel.md).

## Write a worker

Start from [`template/`](template): copy it into your PHP project as `worker/`. Each PHP
message or job class gets a struct, and each handler an async function:

```rust
use crab_worker::{HandlerError, HandlerResult, Message};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Sum {
    pub a: i64,
    pub b: i64,
}

impl Message for Sum {
    const TYPE: &'static str = r"App\Message\Sum";
}

pub async fn sum(message: Sum) -> HandlerResult {
    if message.b == 0 {
        return Err(HandlerError::reject("b must not be zero")); // never retried
    }
    notify(message.a + message.b).await?; // any other error is retried

    Ok(())
}
```

```rust
let transport = crab_worker::connect(&std::env::var("CRAB_WORKER_DSN")?).await?;

Consumer::new(transport)
    .route(sum)
    .concurrency(32)
    .run_until(async { tokio::signal::ctrl_c().await.ok(); })
    .await?;
```

A handler that needs the database has two ways, both shown in the template:

- **Write SQL** against the tables Doctrine created: `crab_worker::database::postgres()` or
  `database::mysql()` (MariaDB/MySQL, `mysql` feature) build a pool from the same `DATABASE_URL`.
- **Send a message back to Symfony** with `Sender`, and let a PHP handler persist it with Doctrine,
  listeners and validation included.

Where each file goes, how PHP types map to Rust, the database, and how to test:
[docs/handlers.md](docs/handlers.md).

## What happens to a message

| The handler                     | Symfony: Doctrine, RabbitMQ, Redis | Laravel: Redis, database             |
|---------------------------------|------------------------------------|--------------------------------------|
| returns `Ok(())`                | deleted, acked                     | deleted                              |
| fails, or panics                | retried later                      | released, `attempts` + 1             |
| fails after its last retry      | deleted, rejected                  | moved to `failed_jobs`               |
| returns `HandlerError::reject`  | deleted, rejected                  | moved to `failed_jobs`               |

Retries follow Symfony's defaults: 3 retries, after 1 s, 2 s and 4 s. Change them with
`.retry_policy(RetryPolicy { .. })`; a Laravel job's `$tries` and `$backoff` win over it. The count
travels with the message, so it survives restarts.

Messages that do not decode, or whose class has no handler, are rejected, as Symfony does. Catch
them with `.fallback(|envelope| …)` if you prefer.

A worker that dies mid-message loses nothing: PostgreSQL and Redis hand the message to another
worker after `redeliver_timeout` (Laravel: `retry_after`), RabbitMQ requeues it at once.

## Debugging

```bash
crab-worker stats      # ready, delayed and in-progress messages
crab-worker peek 10    # the next messages, without consuming them
```

More in [docs/debugging.md](docs/debugging.md). Error codes, exit codes and log lines:
[docs/errors.md](docs/errors.md).

## Benchmarks

Same messages, same handler, one worker each, on a 16-core laptop with the brokers from
`docker-compose.yml`. Symfony 8.2 runs `messenger:consume` with opcache, in prod mode; its
`--concurrency` starts one PHP process per slot. Memory is the peak of all the worker's processes.

**The handler waits 20 ms, like an API call** (2,000 messages):

| Transport | Worker                     | Time   | Throughput  | Memory   |
|-----------|----------------------------|-------:|------------:|---------:|
| Redis     | Symfony, 1 process         | 44.4 s |    45 msg/s |    39 MB |
| Redis     | Symfony, `--concurrency=64`|  6.9 s |   291 msg/s | 2,285 MB |
| Redis     | crab-worker, 64         |  0.8 s | 2,439 msg/s |     6 MB |
| RabbitMQ  | Symfony, 1 process         | 43.0 s |    46 msg/s |    39 MB |
| RabbitMQ  | Symfony, `--concurrency=64`|  7.2 s |   278 msg/s | 2,286 MB |
| RabbitMQ  | crab-worker, 64         |  0.7 s | 2,703 msg/s |    17 MB |

**The handler does nothing**, which measures the worker itself (20,000 messages):

| Transport | Worker                     | Throughput   | Memory   |
|-----------|----------------------------|-------------:|---------:|
| Redis     | Symfony, 1 process         |  1,076 msg/s |    39 MB |
| Redis     | crab-worker, 1          |  1,235 msg/s |     5 MB |
| Redis     | Symfony, `--concurrency=64`|    870 msg/s | 2,283 MB |
| Redis     | crab-worker, 64         | 12,500 msg/s |     6 MB |
| RabbitMQ  | Symfony, 1 process         |  1,243 msg/s |    39 MB |
| RabbitMQ  | crab-worker, 1          |  1,890 msg/s |    16 MB |
| RabbitMQ  | Symfony, `--concurrency=64`|    747 msg/s | 2,285 MB |
| RabbitMQ  | crab-worker, 64         | 45,455 msg/s |    17 MB |

One message at a time, both wait on the broker's round trip and run close. The gap opens with
concurrency: Symfony pays a process per slot, crab-worker a few kilobytes per task.

Compare on your machine:

```bash
docker compose up -d && docker compose --profile bench build php
cargo build --release --example bench
bench/compare.sh
```

PostgreSQL alone, for crab-worker: about 350 msg/s at concurrency 1 and 2,200 msg/s at 64.

crab-worker alone, any transport:

```bash
docker compose up -d
cargo run --release --example bench -- redis 20000 64        # transport, messages, concurrency
cargo run --release --example bench -- postgres 20000 64 300  # ...and a 300 ms handler
```

The bench fills the transport, then times one worker until every message is handled and
acknowledged.

## Development

```bash
cargo test                                  # unit tests, and the consumer in memory
docker compose up -d
cargo test --all-features -- --ignored      # against real PostgreSQL, MariaDB, RabbitMQ and Redis
tests/interop/laravel.sh                    # with a real Laravel 13 on the other side
```

The source follows the same split: `src/symfony/` and `src/laravel/` read and write each
framework's format; everything else (consumer, retries, errors, `Sender`, testing) is shared.

CI runs, and fails on any warning:

| Tool                     | Checks                                          |
|--------------------------|-------------------------------------------------|
| `cargo fmt`              | Rust formatting                                 |
| `cargo clippy` pedantic  | Rust lints, for every feature combination       |
| `cargo doc`              | Broken doc links                                |
| `cargo deny`             | Vulnerable crates, licenses, duplicate versions |
| MSRV build (1.88)        | The minimum Rust version still compiles         |
| `ruff`                   | Python lint and format (`docs/` generator)      |
| `actionlint`             | GitHub workflows                                |

## License

AGPL-3.0-or-later.
