<p align="center">
  <img src="https://cdn.simpleicons.org/symfony/000000/ffffff" height="44" alt="Symfony">
  &nbsp;&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/laravel" height="44" alt="Laravel">
  &nbsp;&nbsp;&nbsp;<b>→</b>&nbsp;&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/rust/000000/ffffff" height="44" alt="Rust">
</p>

<h1 align="center">crab-worker</h1>

<p align="center">
<b>A Rust worker for Symfony Messenger and Laravel queues.</b><br>
PHP keeps dispatching. Rust handles the messages that hurt: many at once, in a few megabytes.
</p>

<p align="center">

[![CI](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml/badge.svg)](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml)
[![MSRV 1.88](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)

</p>

<p align="center"><img src="docs/php-vs-rust.svg" alt="Under the same load, the PHP worker falls behind while the Rust worker keeps the queue empty" width="100%"></p>

<p align="center"><img src="docs/benchmarks.svg" alt="Handler waiting 20 ms, concurrency 64: Redis, PHP 291 msg/s in 2,285 MB, crab-worker 2,439 msg/s in 6 MB; RabbitMQ, PHP 278 msg/s in 2,286 MB, crab-worker 2,703 msg/s in 17 MB" width="100%"></p>

<p align="center"><sub>Handler waiting 20 ms, like an API call. Symfony 8.2 <code>messenger:consume --concurrency=64</code>. Details: <a href="docs/benchmarks.md">docs/benchmarks.md</a>.</sub></p>

## How it fits

```mermaid
flowchart LR
    S["Symfony<br/>dispatch()"] --> Q[("Redis · RabbitMQ<br/>PostgreSQL · MySQL")]
    L["Laravel<br/>dispatch()"] --> Q
    Q -- "consume" --> W["crab-worker<br/>your Rust handlers"]
    W -- "ack · retry · failed" --> Q
    W -. "Sender: back to PHP" .-> Q
```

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

> [!TIP]
> The worker reads the PHP app's `.env` files itself, retries included: nothing is configured twice.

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
