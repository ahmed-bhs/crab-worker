# Deployment

The worker is one executable, `target/release/worker`. Something has to keep it running and
restart it after a deployment: systemd, Docker or Kubernetes.

## From your machine to production

| Where                 | What runs                                                         | Needs          |
|-----------------------|-------------------------------------------------------------------|----------------|
| Your machine, once    | The [Quick start](../README.md#quick-start); commit `worker/` and its `Cargo.lock` | Rust |
| Your machine, daily   | `make run`, `make test`                                           | Rust           |
| CI                    | `cargo test --locked`, then the release build or the Docker image | Rust or Docker |
| Production            | The executable, or the image                                      | Neither        |

Do not compile on the production server: it takes minutes of CPU, needs Rust there, and a failed
build would stop the deployment half way.

`--locked` makes Cargo use the exact versions of `Cargo.lock`, and fail if that file is out of date,
so that production gets what you tested. In GitHub Actions, for example:

```yaml
jobs:
  worker:
    runs-on: ubuntu-22.04          # the system of the server, or an older one
    defaults:
      run: { working-directory: worker }
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo test --locked
      - run: cargo build --release --locked
      - uses: actions/upload-artifact@v4
        with:
          name: worker
          path: worker/target/release/worker
```

With Docker, `docker build -t my-worker:1.2.0 worker` does the release build; push the image to your
registry.

To move to another version of crab-worker, change its tag on your machine, test, and commit
`Cargo.toml` and `Cargo.lock`:

```bash
cargo add crab-worker --git https://github.com/ahmed-bhs/crab-worker --tag v0.1.0-beta.4
make test
```

## What it does by itself

| Event                                | The worker                                                    |
|--------------------------------------|---------------------------------------------------------------|
| SIGTERM or Ctrl+C                    | Takes no new message, finishes the current ones, exits with 0 |
| …and a handler is still running after `.shutdown_timeout(..)` | Stops it and gives its message back: another worker gets it at once, its retry count unchanged |
| A handler runs past `.handler_timeout(..)` | Stops it and retries the message                        |
| The broker restarts                  | Connects again, for up to `.reconnect_for(..)`: 1 minute      |
| …and the broker stays away           | Exits with 69 or 75, for the supervisor to restart it         |
| The configuration is wrong           | Exits with 78: restarting will not help                       |

A handler is stopped at an `.await`. Work that blocks without one (heavy computation, a synchronous
library) cannot be interrupted: run it in `tokio::task::spawn_blocking`, and expect it to go on
after its time is up.

A message given back or retried runs again from the start, so handlers must accept to run twice,
as in PHP.

## The time limits

They must fit together, each under the next:

```text
shutdown_timeout + 10 s   ≤  what the supervisor allows before it kills the process
handler_timeout           <  redeliver_timeout (Symfony) or retry_after (Laravel)
```

The template sets 20 s and 60 s in `src/main.rs`. The supervisors' defaults are 90 s for systemd,
30 s for Kubernetes, and **10 s for Docker**, which is too short: raise it as below.

A worker killed before it can give its messages back leaves them to `redeliver_timeout`, 1 hour by
default in Symfony, or `retry_after`, 90 seconds in Laravel.

## systemd

```ini
# /etc/systemd/system/crab-worker.service
[Unit]
Description=crab-worker
After=network-online.target
Wants=network-online.target

[Service]
User=www-data
# The PHP app, whose .env files the worker reads.
Environment=CRAB_WORKER_APP_DIR=/var/www/my-app
# The executable the CI built.
ExecStart=/usr/local/bin/my-worker
Restart=always
RestartSec=5
# A wrong configuration: restarting will not help.
RestartPreventExitStatus=78
TimeoutStopSec=30

[Install]
WantedBy=multi-user.target
```

```bash
systemctl enable --now crab-worker
systemctl restart crab-worker     # after each deployment
journalctl -u crab-worker -f
```

Build the executable on the same system as the server, or an older one: same CPU architecture, same
or older glibc.

## Docker

The template has a `Dockerfile`; its image holds the executable and no Rust or PHP.

```yaml
# compose.yaml
services:
  worker:
    image: registry.example.com/my-worker:1.2.0   # or, on your machine, build: worker
    restart: unless-stopped
    stop_grace_period: 30s        # Docker's 10 s is too short
    environment:
      CRAB_WORKER_DSN: redis://redis:6379/rust
      DATABASE_URL: postgresql://app:secret@database:5432/app
      MESSENGER_TRANSPORT_DSN: doctrine://default
```

The image has no `.env` files: pass the variables, or mount the PHP app and set
`CRAB_WORKER_APP_DIR` to where it is.

## Kubernetes

The same image, in a `Deployment`:

```yaml
spec:
  terminationGracePeriodSeconds: 30
  containers:
    - name: worker
      image: registry.example.com/my-worker:1.2.0
      env:
        - name: POD_NAME
          valueFrom: { fieldRef: { fieldPath: metadata.name } }
        - name: CRAB_WORKER_DSN
          value: redis://redis:6379/rust/symfony/$(POD_NAME)
```

## Several workers on the same queue

They share the work, with nothing to configure, except on **Symfony's Redis transport**: there, each
running worker needs a consumer name of its own, the last part of the DSN, as in the example above
(`redis://host:6379/<stream>/<group>/<consumer>`). Two workers with the same name, even for the few
seconds of a deployment, can both handle the same message. Symfony's own workers have the same rule.

Prefer a name that comes back after a restart (`worker-1`, a `StatefulSet`'s pod name) where you
can: a worker that was killed finds its own messages at once, and another one only after
`redeliver_timeout`.
