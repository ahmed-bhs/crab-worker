<p align="center"><img src="docs/banner.svg" alt="Symfony and Laravel dispatch as usual. Under the same load, the queue of one PHP worker grows to thousands of messages while crab-worker keeps its own empty" width="100%"></p>

<h1 align="center">crab-worker</h1>

<p align="center">
<b>A Rust worker for Symfony Messenger and Laravel queues.</b><br>
PHP keeps dispatching. Rust handles the messages that hurt: many at once, in a few megabytes.
</p>

<p align="center">

[![crates.io](https://img.shields.io/crates/v/crab-worker.svg)](https://crates.io/crates/crab-worker)
[![docs.rs](https://img.shields.io/docsrs/crab-worker)](https://docs.rs/crab-worker)
[![CI](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml/badge.svg)](https://github.com/ahmed-bhs/crab-worker/actions/workflows/ci.yml)
[![MSRV 1.88](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)

</p>

<h3 align="center">Measured</h3>

<p align="center"><img src="docs/benchmarks.svg" alt="On RabbitMQ, Symfony worker against crab-worker: 381 against 2,740 messages per second; on a VM with 2 vCPUs and 4 GB, 21 % against 4 % of the CPU and 1,093 MB against 12 MB" width="100%"></p>

<p align="center"><sub>Symfony 8.2, <code>messenger:consume --concurrency=64</code>. Redis, method and full results: <a href="docs/benchmarks.md">docs/benchmarks.md</a>.</sub></p>

## How it fits

<p align="center"><img src="docs/flow.svg" alt="Symfony and Laravel each dispatch onto their own queue, and the same Rust handler takes the messages and updates the app's database. Ok: removed. An error: retried, with retry_strategy or $tries and $backoff. HandlerError::reject: given up, kept in failed_jobs with Laravel. Sender: messages back to PHP" width="100%"></p>

## Quick start

The worker is a Rust program, installed with Cargo. There is no Composer package: your PHP app only
needs its queue configured.

**1. Install Rust**, once, on the machine that compiles ([rustup.rs](https://rustup.rs)):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**2. Create the worker**, once, from the root of your Symfony or Laravel project:

```bash
mkdir worker && cd worker
curl -sSfL https://github.com/ahmed-bhs/crab-worker/archive/v0.1.0.tar.gz | tar xz --strip-components=2 crab-worker-0.1.0/template
cargo add crab-worker@0.1
make test      # no broker needed
```

Commit `worker/` with the rest of your project, `Cargo.lock` included: everyone, and the CI, then
builds the same versions. The `crab-worker` command (`check`, `stats`, `peek`) is a separate tool, for your machine:

```bash
cargo install --locked --all-features crab-worker
```

**3. Point both sides at the same queue**, in the PHP app's `.env`, with one of:

```dotenv
# Symfony: a Messenger transport
CRAB_WORKER_DSN=redis://localhost:6379/rust
# Laravel: its own variables do the rest
CRAB_WORKER_DSN=laravel://?queue=rust
```

Then send messages there: a `routing` entry in Symfony ([docs/symfony.md](docs/symfony.md)), or
`->onQueue('rust')` in Laravel ([docs/laravel.md](docs/laravel.md)).

**4. Write the handler** in `worker/src/`. This one, from the template, updates your app's database:

```rust
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderPlaced { pub order_id: i64 }          // $orderId in PHP

impl Message for OrderPlaced {
    const TYPE: &'static str = r"App\Message\OrderPlaced";   // Laravel: r"App\Jobs\OrderPlaced"
}

pub async fn order_placed(services: Services, message: OrderPlaced) -> HandlerResult {
    let updated = sqlx::query("UPDATE orders SET status = 'placed' WHERE id = $1")
        .bind(message.order_id)
        .execute(&services.db)
        .await?;                                      // a database error is retried

    if 0 == updated.rows_affected() {
        return Err(HandlerError::reject(format!("no order {}", message.order_id)));
    }
    Ok(())
}
```

`services.db` is a PostgreSQL pool on your app's own database, from the `.env` of Symfony or Laravel.
For MySQL and MariaDB, or to let Doctrine or Eloquent save instead:
[docs/handlers.md](docs/handlers.md#saving-to-the-apps-database).

The other example, `sum`, sends its result back to PHP. Remove what you do not need from
`src/services.rs` and `src/lib.rs`.

**5. Check, then run it:**

```bash
make check     # the queue, the message format, the database: what is wrong, and how to fix it
make run
```

`make run` compiles the worker first: a few minutes the first time, seconds afterwards.

**In production, none of these commands run.** Your CI compiles the worker, and the server only gets
the result, one file or a Docker image, without Rust, Cargo or Git:
[docs/deployment.md](docs/deployment.md).

> [!TIP]
> The worker reads the PHP app's `.env` files itself, retries included: nothing is configured twice.

## How it behaves

- **Same rules as PHP.** Ack on success; retries follow Symfony's `retry_strategy` or the job's
  `$tries` and `$backoff`; `HandlerError::reject` never retries; Laravel failures go to `failed_jobs`.
- **Nothing lost.** A worker that dies mid-message leaves it to the next one.
- **Clean stops.** On SIGTERM it finishes what it is doing, then gives back what takes too long.
- **Survives restarts of the broker.** It connects again by itself; a stuck handler has a time limit.
- **Both ways.** `Sender` sends messages back to PHP, for Doctrine or Eloquent to persist.
- **Says what is wrong.** `crab-worker check` tests the whole set-up; `stats` and `peek 10` show the queue.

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
| [Deployment](docs/deployment.md)     | systemd, Docker, Kubernetes, time limits   |
| [Debugging](docs/debugging.md)       | `stats`, `peek`, logs                      |
| [Errors](docs/errors.md)             | Error and exit codes                       |
| [Benchmarks](docs/benchmarks.md)     | Full results, and how to run them          |
| [Development](docs/development.md)   | Tests and CI of this repository            |

## License

AGPL-3.0-or-later.
