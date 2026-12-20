//! A Rust consumer for [Symfony Messenger](https://symfony.com/doc/current/messenger.html).
//!
//! Symfony dispatches as usual to PostgreSQL (Doctrine), `RabbitMQ` (AMQP) or Redis Streams. A Rust
//! worker reads the same transport, decodes each message into your type, runs your handler, then
//! acknowledges, retries or rejects it the way a Symfony worker would.
//!
//! The worker reads the transport DSN Symfony already uses, so the configuration lives in one place:
//!
//! ```no_run
//! use crab_worker::{Consumer, HandlerResult};
//! use serde::Deserialize;
//!
//! #[derive(Deserialize)]
//! struct Sum { a: i64, b: i64 }
//!
//! async fn sum(message: Sum) -> HandlerResult {
//!     println!("{} + {} = {}", message.a, message.b, message.a + message.b);
//!     Ok(())
//! }
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! // CRAB_WORKER_DSN=doctrine://default?queue_name=rust, as in Symfony's .env
//! let transport = crab_worker::connect(&std::env::var("CRAB_WORKER_DSN")?).await?;
//!
//! Consumer::new(transport)
//!     .handle(r"App\Message\Sum", sum)
//!     .concurrency(32)
//!     .run_until(crab_worker::shutdown_signal())
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! The Symfony transport must use `messenger.transport.symfony_serializer`: the body is then JSON
//! and the `type` header holds the PHP class, which is what [`Consumer::handle`] routes on.

mod consumer;
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub mod database;
#[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
mod dsn;
#[cfg(feature = "dotenv")]
pub mod env;
mod envelope;
mod error;
mod handler;
mod inspect;
#[cfg(any(feature = "postgres", feature = "mysql", feature = "redis"))]
pub mod laravel;
mod message;
#[cfg(feature = "redis")]
mod redis_link;
mod retry;
mod sender;
mod shutdown;
#[cfg(any(feature = "postgres", feature = "amqp", feature = "redis"))]
pub mod symfony;
pub mod testing;
pub mod transport;

pub use consumer::Consumer;
pub use envelope::{Envelope, RETRY_COUNT_HEADER, TYPE_HEADER};
pub use error::{Error, Result, Service, redact};
pub use handler::{BoxError, HandlerError, HandlerResult};
pub use inspect::{Inspect, Peeked, Stats};
pub use message::Message;
pub use retry::{
    BACKOFF_HEADER, FAIL_ON_TIMEOUT_HEADER, MAX_RETRIES_ENV, MAX_RETRIES_HEADER, RETRY_DELAY_ENV, RETRY_MAX_DELAY_ENV,
    RETRY_MULTIPLIER_ENV, RETRY_UNTIL_HEADER, RetryPolicy, TIMEOUT_HEADER,
};
pub use sender::Sender;
pub use shutdown::shutdown_signal;
#[cfg(any(feature = "postgres", feature = "mysql", feature = "amqp", feature = "redis"))]
pub use transport::any::{AnyTransport, connect};
pub use transport::{Delivery, Transport};

/// The `sqlx` version this crate uses, for queries in handlers. See [`database`].
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub use sqlx;
