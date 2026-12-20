# Laravel

crab-worker reads Laravel's queues as `php artisan queue:work` does: the same Redis keys and
Lua scripts, the same `jobs` and `failed_jobs` tables. Laravel needs no package.

## Configure

```dotenv
# Laravel's .env
CRAB_WORKER_DSN=laravel://?queue=rust
```

| DSN                             | Queue                                             |
|---------------------------------|---------------------------------------------------|
| `laravel://`                    | the driver of `QUEUE_CONNECTION`                  |
| `laravel://redis`               | Redis                                             |
| `laravel://database`            | the `jobs` table                                  |

DSN options: `queue` (else `REDIS_QUEUE` or `DB_QUEUE`, else `default`), `retry_after` in seconds,
`prefix` (Redis) and `table` (database).

The rest comes from Laravel's variables, with Laravel's defaults:

| Variables                                                   | For                          |
|-------------------------------------------------------------|------------------------------|
| `REDIS_URL`, or `REDIS_HOST`, `REDIS_PORT`, `REDIS_USERNAME`, `REDIS_PASSWORD`, `REDIS_DB` | Redis |
| `REDIS_PREFIX`, or `APP_NAME` (`laravel-database-`)         | Redis key prefix             |
| `DB_URL`, or `DB_CONNECTION`, `DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD` | the database: `jobs`, `failed_jobs` |
| `REDIS_QUEUE_RETRY_AFTER`, `DB_QUEUE_RETRY_AFTER` (90)      | when a stuck job is retaken  |
| `DB_QUEUE_TABLE` (`jobs`)                                   | database queue table         |

`DB_CONNECTION` must be `pgsql`, `mysql` or `mariadb` (build with the `mysql` feature for the
last two). With SQLite, failed jobs are logged instead of recorded.

Values set in `config/queue.php` itself, not through these variables, are not seen: put them in
`.env`, or in the DSN.

The worker reads Laravel's `.env` itself (`crab_worker::env::load`, as the template does), or
`.env.$APP_ENV` when `APP_ENV` is set; variables already set by systemd, Docker or Kubernetes win.

## Send jobs to Rust

Give Rust its own queue. It takes every job of that queue.

```php
SendInvoice::dispatch($order)->onQueue('rust');
```

```rust
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendInvoice {
    order_id: i64,
    priority: Priority, // enum Priority { Low, High }: a PHP enum gives its case name
    due_at: String,     // a date: "2026-12-31T10:00:00.000000Z"
    user: Model,        // an Eloquent model: its class and id, load it with SQL
}

Consumer::new(transport).handle(r"App\Jobs\SendInvoice", send_invoice)
```

| PHP property                         | JSON                                         |
|--------------------------------------|----------------------------------------------|
| `int`, `float`, `bool`, `string`, `null` | the same                                 |
| list, array                          | array, object                                |
| `protected`, `private`               | by name, like public ones                    |
| `DateTime`, Carbon                   | `"2026-12-31T10:00:00.000000Z"`              |
| enum                                 | its case name: `"High"`                      |
| Eloquent model                       | `{"class": "App\\Models\\User", "id": 1, ...}` |

Extra properties (`queue`, `connection`...) are ignored by serde.

To check the struct reads every property, save real jobs with `crab-worker peek 20 --save
tests/fixtures` and test them with `crab_worker::testing::assert_decodes` (see
[Symfony](symfony.md#keep-the-message-shape-in-step), the same for both).

| On the job                     | In Rust                                                      |
|--------------------------------|--------------------------------------------------------------|
| `$tries`                       | retries: `$tries - 1`, over `.retry_policy()`                |
| `$backoff`, `backoff()`        | delays between retries                                       |
| `retryUntil()`                 | no retry after that time                                     |
| `$timeout`                     | the handler is stopped after it, over `.handler_timeout()`; keep it under `retry_after` |
| `$failOnTimeout`               | a job that takes too long is not retried                     |
| `$maxExceptions`, middlewares, `failed()` | not applied                                       |

Not supported, moved to `failed_jobs` with the reason: closures, `ShouldBeEncrypted` jobs, chains,
batches, queued listeners, mail and notifications. Keep those on a PHP queue.

## Send jobs to Laravel

```rust
let laravel = Sender::connect(&std::env::var("CRAB_WORKER_DSN")?).await?;
laravel.send_envelope(Envelope::json(r"App\Jobs\Ping", r#"{"id":7,"tags":["a"]}"#)).await?;
```

```bash
crab-worker send 'App\Jobs\Ping' '{"id":7,"tags":["a"]}'
```

The JSON becomes the job's properties, so give the PHP job public properties of scalar or array
types, without a constructor that must run. Nested objects arrive as PHP arrays.

## Failed jobs

A job that fails for good goes to `failed_jobs` with `crab-worker: <reason>` as exception:

```bash
php artisan queue:failed
php artisan queue:retry <uuid>   # back to its queue, for Rust or PHP
```

## Debugging

```bash
crab-worker stats     # ready, delayed and reserved jobs
crab-worker peek 5    # the next jobs, decoded as Rust sees them
```
