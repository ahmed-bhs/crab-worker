# Errors, logs and exit codes

Every error says what failed, where, and what to check. Passwords never appear: DSNs are shown
as `redis://:***@host`.

## Error codes

`Error::code()`, also in the logs (`code=…`) and the command's output (`error[code]: …`).

| Code                | Meaning                                    | Exit code | Restart helps? | First thing to check |
|---------------------|--------------------------------------------|----------:|----------------|----------------------|
| `config`            | Wrong DSN, option or environment variable  | 78        | No             | The variable named in the message |
| `connect`           | Broker or database unreachable (10 s max)  | 69        | Yes, once it is up | Service running, host, port, user, password |
| `connection_closed` | The broker dropped the connection, and stayed away | 75 | Yes          | Broker restarts, its logs |
| `transport`         | A broker operation failed                  | 75        | Usually        | The operation in the message: table, stream or queue |
| `json`              | Data is not what Symfony's serializer writes | 65      | No             | `serializer: messenger.transport.symfony_serializer` |
| `unsupported`       | The transport cannot do this               | 64        | No             | The alternative in the message |

A lost connection does not stop the worker at once: it tries again for a minute
(`.reconnect_for(..)`), then exits with the code above.

Exit codes follow BSD's `sysexits.h`, which systemd and Kubernetes setups know. With systemd, for
example, `RestartPreventExitStatus=78` stops restarting a worker whose configuration is wrong.

The `crab-worker` command also exits with 64 when the command line is wrong.

### Examples

```text
error[connect]: cannot connect to Redis at redis://:***@localhost:6390: Connection refused (os error 111)
  hint: check that the service is running and reachable from this machine, and the host, port, user and password of the DSN

error[config]: a `doctrine://` DSN takes its connection from DATABASE_URL, which is not set: give the worker the same value as Symfony's .env

error[transport]: PostgreSQL: cannot receive messages from table messenger_messages (queue "rust"): relation "messenger_messages" does not exist
```

## What happens to a message, in the logs

| Level   | Message                                                                 | Means |
|---------|-------------------------------------------------------------------------|-------|
| `info`  | `worker started: handling 2 message type(s), 32 at a time`              | Lists the classes handled |
| `debug` | `App\Message\Sum handled`                                               | Success (`RUST_LOG=debug` to see it) |
| `warn`  | `App\Message\Sum failed (attempt 1 of 4), retrying in 1s: <error>`      | Retried later |
| `error` | `App\Message\Sum failed 4 time(s), giving up and rejecting it: <error>` | Retries used up, removed |
| `error` | `App\Message\Sum rejected, it will not be retried: <error>`             | `HandlerError::reject`, or one of the reasons below |
| `warn`  | `connection lost, trying again in 1s: <error>`                          | The broker restarts or is unreachable |
| `info`  | `receiving messages again, 3.2s after the first error`                  | It is back |
| `info`  | `SIGTERM received: no new message will be taken`                        | Asked to stop, finishing what is being handled |
| `warn`  | `2 message(s) still being handled after 20s: stopping them and giving them back` | `.shutdown_timeout(..)` is over; another worker gets them |
| `info`  | `worker stopped handled=1520 retried=3 rejected=1 given_back=0`         | Summary on shutdown |

Each line carries `message_type`, `attempt`, `elapsed_ms`, and for failures the start of the
`body`, so a failed message can be replayed with `crab-worker send`.

Messages rejected before reaching a handler say why:

| Reason in the log | Fix |
|---|---|
| `no handler for App\Message\Refund … (handled here: …)` | Add `.route(..)`, or route the class elsewhere in `messenger.yaml` |
| `the body does not match the Rust type worker::messages::Sum: missing field b` | Align the struct with the PHP class; `crab-worker peek` shows the JSON |
| `the message has no type header` | `serializer: messenger.transport.symfony_serializer` on the transport |
| `the handler panicked: <message>` | A bug in the handler; the message is retried |
| `the handler was stopped, it took more than 60s` | `.handler_timeout(..)` or Laravel's `$timeout`; the message is retried |

## Warnings at start-up

| Warning | Means |
|---|---|
| `the DSN option blok is not a Redis transport option, it is ignored: check its spelling` | A typo: Symfony's own options are recognised and ignored silently |
| `no handler registered: every message will be rejected` | The consumer has no `.route(..)` |
