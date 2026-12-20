# crab-worker

[![CI](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml/badge.svg)](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml)
[![MSRV 1.88](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)

**A Rust worker for Symfony Messenger and Laravel queues.**

PHP keeps dispatching. Rust handles the messages that hurt: many at once, in a few megabytes.

<p align="center"><img src="docs/php-vs-rust.svg" alt="Under the same load, the PHP worker falls behind while the Rust worker keeps the queue empty" width="100%"></p>

|                          | PHP worker, 64 processes | crab-worker, 64 tasks   |
|--------------------------|-------------------------:|------------------------:|
| Redis, 20 ms handler     |  291 msg/s · 2,285 MB    | **2,439 msg/s · 6 MB**  |
| RabbitMQ, 20 ms handler  |  278 msg/s · 2,286 MB    | **2,703 msg/s · 17 MB** |

<sub>Symfony 8.2, `messenger:consume --concurrency=64`. Details: [docs/benchmarks.md](docs/benchmarks.md).</sub>

## Quick start

**1. Point both sides at the same queue**, in the PHP app's `.env`:

```dotenv
CRAB_WORKER_DSN=redis://localhost:6379/rust      # Symfony: a Messenger transport
CRAB_WORKER_DSN=laravel://?queue=rust            # Laravel: its own .env does the rest
```

Then send messages there: a `routing` entry in Symfony ([docs/symfony.md](docs/symfony.md)), or
`->onQueue('rust')` in Laravel ([docs/laravel.md](docs/laravel.md)).

**2. Write the handler** in [`template/`](template), copied into the PHP project as `worker/`:

```rust
#[derive(Deserialize)]
pub struct Sum { pub a: i64, pub b: i64 }

impl Message for Sum {
    const TYPE: &'static str = r"App\Message\Sum";
}

pub async fn sum(message: Sum) -> HandlerResult {
    notify(message.a + message.b).await?;   // an error is retried
    Ok(())
}
```

**3. Run it:**

```bash
cd worker && make run
```

The worker reads the PHP app's `.env` files itself: nothing is configured twice.

## How it behaves

- **Same rules as PHP.** Ack on success; retries follow Symfony's `retry_strategy` or the job's
  `$tries` and `$backoff`; `HandlerError::reject` never retries; Laravel failures go to `failed_jobs`.
- **Nothing lost.** A worker that dies mid-message leaves it to the next one.
- **Both ways.** `Sender` sends messages back to PHP, for Doctrine or Eloquent to persist.
- **Easy to look into.** `crab-worker stats`, `crab-worker peek 10`.

## Requirements

Rust 1.88+, and either:

- **Symfony** Messenger on PostgreSQL, RabbitMQ or Redis 5+, with `symfony_serializer`
- **Laravel** 11+ queues on Redis, or the database (PostgreSQL, MySQL, MariaDB)

## Docs

| Read                                 | For                                        |
|--------------------------------------|--------------------------------------------|
| [Symfony](docs/symfony.md)           | Configuration, retries, contract tests     |
| [Laravel](docs/laravel.md)           | Configuration, PHP types in Rust, limits   |
| [Handlers](docs/handlers.md)         | Where code goes, the database, tests       |
| [Debugging](docs/debugging.md)       | `stats`, `peek`, logs                      |
| [Errors](docs/errors.md)             | Error and exit codes                       |
| [Benchmarks](docs/benchmarks.md)     | Full results, and how to run them          |
| [Development](docs/development.md)   | Tests and CI of this repository            |

## License

AGPL-3.0-or-later.
