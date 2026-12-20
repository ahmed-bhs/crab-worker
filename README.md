<p align="center"><img src="docs/banner.svg" alt="Symfony and Laravel dispatch onto one queue; crab-worker handles the messages in Rust" width="100%"></p>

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

<p align="center"><img src="docs/hero.svg" alt="A crab in racing goggles runs with a trail of lightning: up to 7× faster than the PHP worker, under the same load" width="100%"></p>

<p align="center"><img src="docs/benchmarks.svg" alt="Handler waiting 20 ms, concurrency 64: Redis, PHP 402 msg/s in 1,086 MB, crab-worker 2,632 msg/s in 6 MB; RabbitMQ, PHP 381 msg/s in 1,087 MB, crab-worker 2,740 msg/s in 16 MB" width="100%"></p>

<p align="center"><b>What it leaves free on a small VM</b></p>

<p align="center"><img src="docs/vm.svg" alt="Simulated VM with 2 vCPUs and 4 GB, 100 messages per second: PHP uses 16 % of the CPU and 1,118 MB, Rust uses 3 % of the CPU and 4 MB" width="100%"></p>

<p align="center"><sub>Symfony 8.2, <code>messenger:consume --concurrency=64</code>. Method and full results: <a href="docs/benchmarks.md">docs/benchmarks.md</a>.</sub></p>

## How it fits

<p align="center"><img src="docs/flow.svg" alt="Symfony and Laravel each dispatch onto their own queue, and the same Rust handler takes the messages. Ok: removed. An error: retried, with retry_strategy or $tries and $backoff. HandlerError::reject: given up, kept in failed_jobs with Laravel. Sender: messages back to PHP" width="100%"></p>

## Quick start

The worker is a Rust program, installed with Cargo. There is no Composer package: your PHP app only
needs its queue configured.

**1. Install Rust**, once, on the machine that compiles ([rustup.rs](https://rustup.rs)):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**2. Add the worker**, from the root of your Symfony or Laravel project:

```bash
git clone --depth 1 https://github.com/ahmed-bhs/crab-worker /tmp/crab-worker
cp -r /tmp/crab-worker/template worker
cd worker
cargo add crab-worker --git https://github.com/ahmed-bhs/crab-worker
cargo install --git https://github.com/ahmed-bhs/crab-worker crab-worker   # the stats and peek commands
make test                                                                  # no broker needed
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

**4. Write the handler** in `worker/src/`, in place of the examples:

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

The examples use PostgreSQL (`DATABASE_URL`) and send a message back to Symfony
(`MESSENGER_TRANSPORT_DSN`). Remove what you do not need from `src/services.rs` and `src/lib.rs`.

**5. Run it:**

```bash
make run
```

`make run` compiles the worker first: a few minutes the first time, seconds afterwards. For
production, compile once, in your CI or a Docker image, and deploy the result:

```bash
cargo build --release      # gives one file: target/release/worker
```

The server runs that file as it is, without Rust or PHP. With systemd, Docker or Kubernetes:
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
| [Deployment](docs/deployment.md)     | systemd, Docker, Kubernetes, time limits   |
| [Debugging](docs/debugging.md)       | `stats`, `peek`, logs                      |
| [Errors](docs/errors.md)             | Error and exit codes                       |
| [Benchmarks](docs/benchmarks.md)     | Full results, and how to run them          |
| [Development](docs/development.md)   | Tests and CI of this repository            |

## License

AGPL-3.0-or-later.
