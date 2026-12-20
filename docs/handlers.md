# Writing handlers

For PHP developers moving a message from a Symfony handler to Rust.

## Where the code goes

The worker is its own small Rust project, next to the Symfony app, in the same repository:

```text
my-app/
├── .env                         # CRAB_WORKER_DSN, read by both sides
├── config/packages/messenger.yaml
├── src/Message/Sum.php          # the message, unchanged
└── worker/                      # the Rust worker: copy template/ from this repository
    ├── Cargo.toml
    ├── Makefile
    ├── src/
    │   ├── main.rs              # connects and runs; rarely touched
    │   ├── lib.rs               # routing: one line per message class
    │   ├── messages.rs          # one struct per PHP message class
    │   ├── services.rs          # database pool, Sender to Symfony... shared by handlers
    │   └── handlers/
    │       ├── mod.rs
    │       └── sum.rs           # one file per handler
    └── tests/
        └── sum.rs               # one file per handler
```

| Symfony                                   | Rust worker                         |
|-------------------------------------------|-------------------------------------|
| `src/Message/Sum.php`                     | `src/messages.rs`, struct `Sum`     |
| `src/MessageHandler/SumHandler.php`       | `src/handlers/sum.rs`, fn `sum`     |
| `#[AsMessageHandler]`                     | `.route(handlers::sum)` in `lib.rs` |
| constructor injection (`EntityManager`…)  | `Services`, with `.route_with(..)`  |
| `tests/MessageHandler/SumHandlerTest.php` | `tests/sum.rs`                      |

## Adding a message, step by step

**1. Route the class to the Rust transport**, in `messenger.yaml`:

```yaml
routing:
    App\Message\Sum: rust
```

**2. Describe the message** in `src/messages.rs`. Fields mirror the PHP properties:

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sum {
    pub a: i64,
    pub b: i64,
}

impl Message for Sum {
    const TYPE: &'static str = r"App\Message\Sum";
}
```

| PHP                       | Rust                                         |
|---------------------------|----------------------------------------------|
| `int`                     | `i64`                                        |
| `float`                   | `f64`                                        |
| `string`                  | `String`                                     |
| `bool`                    | `bool`                                       |
| `?string`                 | `Option<String>`                             |
| `array` (list)            | `Vec<T>`                                     |
| `array` (map)             | `HashMap<String, T>`                         |
| another object            | another struct with `#[derive(Deserialize)]` |
| `\DateTimeImmutable`      | `String` (RFC 3339), or `chrono` with serde  |
| `$camelCase` property     | `#[serde(rename_all = "camelCase")]` on the struct |

Not sure of the JSON? `make peek` shows the body Symfony really sent.

**3. Write the handler** in `src/handlers/sum.rs`:

```rust
pub async fn sum(message: Sum) -> HandlerResult {
    let total = message.a.checked_add(message.b)
        .ok_or_else(|| HandlerError::reject("the sum overflows"))?;
    tracing::info!(total, "sum handled");
    Ok(())
}
```

What the handler returns decides what happens to the message:

| PHP handler                                      | Rust handler                      | Message              |
|--------------------------------------------------|-----------------------------------|----------------------|
| returns                                          | `Ok(())`                          | removed              |
| throws an exception                              | `Err(error)`, or `?` on any error | retried, then removed |
| throws `UnrecoverableMessageHandlingException`   | `Err(HandlerError::reject(..))`   | removed at once      |

**4. Register it** in `src/lib.rs`:

```rust
Consumer::new(transport)
    .route(handlers::sum)
    .route(handlers::send_invoice)
```

**5. Test it** in `tests/sum.rs`, then `make test`.

## What the package gives you

| Item                         | Use                                                              |
|------------------------------|------------------------------------------------------------------|
| `Message`                    | Ties a struct to its PHP class                                   |
| `HandlerResult`              | The return type of every handler                                 |
| `HandlerError::reject`       | Give up on a message that will never succeed                     |
| `Consumer::route`            | Register a handler; the class comes from its argument            |
| `Consumer::route_with`       | Register a handler that also receives `Services`                 |
| `database::postgres()`, `database::mysql()` | A pool to Symfony's database, from its `DATABASE_URL` |
| `Sender`                     | Send a message to Symfony, for a PHP handler                     |
| `sqlx`                       | Re-exported, to write queries with the same version              |
| `Consumer::fallback`         | Handle raw envelopes of unknown classes                          |
| `Consumer::concurrency`      | How many messages run at once                                    |
| `Consumer::retry_policy`     | Retries and delays: `RetryPolicy::from_env()` shares Symfony's   |
| `testing::MemoryTransport`   | Run the worker in tests, no broker                               |
| `testing::envelope`          | Build an envelope as Symfony would send it                       |
| `crab-worker` command     | Look at the queue without consuming it                           |

## Saving to Symfony's database

A PHP handler gets the `EntityManager` injected. A Rust handler gets `Services`, built once at
start-up (`src/services.rs`) and passed with `.route_with(services, handler)`. Two ways to save:

| | Write SQL from Rust | Send a message back to Symfony |
|---|---|---|
| How | `sqlx` on a pool from `DATABASE_URL` | `Sender`, then a PHP handler persists with Doctrine |
| Doctrine listeners, validation, events | Skipped | Run |
| Speed | One query | One more message, handled by a PHP worker |
| Databases | PostgreSQL, MariaDB, MySQL | Any |
| Use it for | Simple writes: a status, a counter, a log row | Anything with business rules or relations |

There is no ORM on the Rust side, on purpose: Doctrine migrations stay the only owner of the
schema, and entities with their rules stay in PHP.

### Write SQL

```rust
// src/services.rs: the same DATABASE_URL as Doctrine, serverVersion and charset included
db: crab_worker::database::postgres().await?,   // or database::mysql(): MariaDB, MySQL
```

```rust
// src/handlers/order_placed.rs
pub async fn order_placed(services: Services, message: OrderPlaced) -> HandlerResult {
    let updated = sqlx::query("UPDATE orders SET status = 'placed' WHERE id = $1") // `?` on MySQL
        .bind(message.order_id)
        .execute(&services.db)
        .await?; // a database error is retried

    if updated.rows_affected() == 0 {
        return Err(HandlerError::reject(format!("no order {}", message.order_id)));
    }
    Ok(())
}
```

For MariaDB or MySQL, enable the feature: `crab-worker = { version = "0.1", features = ["mysql"] }`,
and use `MySqlPool` in `Services`. In production, connect to MySQL over TLS (`?ssl-mode=REQUIRED` in
`DATABASE_URL`): without it, the password exchange relies on a crate with a known timing weakness
(RUSTSEC-2023-0071).

### Send a message back to Symfony

```rust
// src/services.rs: the transport PHP consumes, from Symfony's .env
symfony: Sender::connect(&std::env::var("MESSENGER_TRANSPORT_DSN")?).await?,
```

```rust
// src/handlers/sum.rs
pub async fn sum(services: Services, message: Sum) -> HandlerResult {
    let total = message.a + message.b;
    services.symfony.send(&SumComputed { total }).await?; // a send error is retried
    Ok(())
}
```

```php
// src/MessageHandler/SumComputedHandler.php, on the PHP side
#[AsMessageHandler]
final class SumComputedHandler
{
    public function __construct(private EntityManagerInterface $em) {}

    public function __invoke(SumComputed $message): void
    {
        $this->em->persist(new SumResult($message->total));
        $this->em->flush();
    }
}
```

The PHP transport needs the same serializer: `serializer: messenger.transport.symfony_serializer`.

## Testing

Two levels, both without a broker.

The handler alone is a plain async function:

```rust
#[tokio::test]
async fn rejects_an_overflow() {
    let result = sum(Sum { a: i64::MAX, b: 1 }).await;
    assert!(matches!(result, Err(HandlerError::Reject(_))));
}
```

The whole worker, routing and decoding included, against a memory transport:

```rust
#[tokio::test]
async fn the_worker_handles_a_symfony_message() {
    let transport = MemoryTransport::new();
    transport.send_message(&Sum { a: 20, b: 22 });

    let outcomes = transport.drain(worker::consumer(transport.clone())).await;

    assert!(matches!(outcomes[..], [Outcome::Ack(_)]));
}
```

`outcomes` lists every ack, retry (with its delay) and reject, in order.

`Services::for_tests()` gives a database pool that never connects and `Sender::memory()`, which
keeps what the handler sends:

```rust
let services = Services::for_tests();
sum(services.clone(), Sum { a: 1, b: 2 }).await.unwrap();
assert_eq!(services.symfony.sent(), [Envelope::of(&SumComputed { total: 3 }).unwrap()]);
```

Handlers that use the database are tested against it, in a temporary table that only the test's
connection sees (see `template/tests/order_placed.rs`). They are `#[ignore]`d by default:

```bash
make test       # no database needed
make test-db    # also the database tests, with DATABASE_URL from Symfony's .env
make fixtures   # save real messages: tests/contract.rs checks the structs still read them
```
