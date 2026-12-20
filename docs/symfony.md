# Symfony

crab-worker reads Symfony Messenger's transports as `messenger:consume` does: Doctrine on
PostgreSQL, RabbitMQ and Redis, with Symfony's JSON serializer.

## Configure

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
                retry_strategy:
                    max_retries: '%env(int:CRAB_WORKER_MAX_RETRIES)%'
                    delay: '%env(int:CRAB_WORKER_RETRY_DELAY)%'
        routing:
            App\Message\Sum: rust
```

```dotenv
# .env: read by Symfony and by RetryPolicy::from_env()
CRAB_WORKER_MAX_RETRIES=3
CRAB_WORKER_RETRY_DELAY=1000   # ms
# also CRAB_WORKER_RETRY_MULTIPLIER (2) and CRAB_WORKER_RETRY_MAX_DELAY (0: no limit, ms)
```

The serializer matters: it writes JSON with the PHP class in a `type` header, which is what the
Rust side decodes and routes on.

Put transport options in the DSN rather than in `messenger.yaml` (`queue_name`, `table_name`,
`redeliver_timeout`, `prefetch_count`...), so the worker sees them too. A `doctrine://` DSN takes
its connection from `DATABASE_URL`, like Symfony.

## Shared, and what is not

| What                       | How both sides get it                                          | Twice? |
|----------------------------|----------------------------------------------------------------|--------|
| Transport DSN, options     | `CRAB_WORKER_DSN` in `.env`                                    | No     |
| Database                   | `DATABASE_URL` in `.env`                                       | No     |
| Which classes go to Rust   | `routing` in `messenger.yaml`                                  | No     |
| Retries                    | `CRAB_WORKER_*` variables, in `retry_strategy` and `RetryPolicy::from_env()` | No |
| Environment                | `crab_worker::env::load()` reads `.env`, `.env.local`, `.env.$APP_ENV`... or `.env.local.php`; variables already set win | No |
| Message shape              | PHP class **and** Rust struct                                  | **Yes**, checked by a contract test |

## Keep the message shape in step

Save real messages, then test that the Rust structs read every field:

```bash
crab-worker peek 20 --save tests/fixtures   # make fixtures, in the template
```

```rust
#[test]
fn sum() {
    let _: Sum = crab_worker::testing::assert_decodes(include_str!("fixtures/App.Message.Sum.json"));
}
```

The test fails when PHP adds a field the struct ignores, or drops one it needs.

## What it does not do

Symfony middlewares, stamps and failure transports do not run in Rust. A message rejected by
Rust is deleted (Doctrine, Redis) or rejected (RabbitMQ): route it to a dead-letter exchange to
keep it.
