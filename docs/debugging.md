# Debugging

## Check everything

```bash
crab-worker check     # make check, in the template
```

```text
ok    app           Laravel (./.env)
ok    queue         laravel://redis?queue=rust: 1 ready, 0 delayed, 0 in progress
ok    messages      readable: App\Jobs\OrderPlaced (1)
ok    retries       3, the first after 1s, then x2
ok    database      postgresql://app:***@127.0.0.1:5432/shop
FAIL  failed jobs   database: error returned from database: relation "failed_jobs" does not exist
                    fix: php artisan make:queue-failed-table, then migrate
ok    back to PHP   laravel://redis

not ready: 1 problem(s), 0 warning(s)
```

It consumes nothing. It exits with 0 when the worker can start, else with the code of the first
problem ([errors.md](errors.md)), so it can run before a deployment.

## See what is waiting

The `crab-worker` command reads the transport without consuming anything:

```bash
cargo install --locked --all-features --git https://github.com/ahmed-bhs/crab-worker --tag v0.1.0-beta.3 crab-worker

crab-worker stats     # reads CRAB_WORKER_DSN, and DATABASE_URL for doctrine://
crab-worker peek 10
crab-worker --dsn redis://localhost:6379/rust stats
```

Send a test message, as Symfony would, to check that a worker (Rust or PHP) handles it:

```bash
crab-worker send 'App\Message\Sum' '{"a":1,"b":2}'
```

```text
ready              3
delayed            1
in progress        0

1797757138366-0  App\Message\Sum  retries 0  in the stream
    {"a":1,"b":2}
delayed@1797757200000  App\Message\Sum  retries 1  delayed until 1797757200000 (ms since epoch)
    {"a":9,"b":9}
```

`retries` counts the attempts so far; a retried message is `delayed` until its next attempt.

| Transport  | `stats`                       | `peek`                                    |
|------------|-------------------------------|-------------------------------------------|
| PostgreSQL | ready, delayed, in progress   | yes                                       |
| Redis      | ready, delayed, in progress   | yes                                       |
| RabbitMQ   | ready only                    | no: use the management UI, port 15672     |

The worker template wraps these in `make stats` and `make peek`.

## From the Symfony side

```bash
bin/console messenger:stats rust        # messages waiting on the transport
bin/console debug:messenger             # which handlers exist, PHP side
bin/console messenger:failed:show       # failure transport, PHP handlers only
```

Messages rejected by the Rust worker are removed, not moved to Symfony's failure transport.

## Logs

The worker logs through `tracing`. Raise the level with `RUST_LOG`:

```bash
RUST_LOG=crab_worker=debug,worker=debug make run
```

Every retry and reject is logged with its reason, its attempt and the start of its body. Error
codes, exit codes and every log line: [errors.md](errors.md).

## Common problems

| Symptom                                    | Cause                                                                    |
|--------------------------------------------|--------------------------------------------------------------------------|
| Every message rejected, "no handler"       | The `type` header does not match `Message::TYPE`: check `make peek`      |
| Every message rejected, decode error       | The struct does not match the JSON: compare with `make peek`             |
| `type` header missing, body not JSON       | The transport lacks `serializer: messenger.transport.symfony_serializer` |
| Nothing consumed, `stats` shows messages   | Another `queue_name`, stream or queue than the worker's DSN               |
| PHP workers also take the messages         | `messenger:consume` lists the `rust` transport: remove it                 |
