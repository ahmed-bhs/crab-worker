//! What handlers need besides the message: database, Symfony, HTTP clients...
//!
//! Built once at start-up, then cloned for each message: keep fields cheap to clone.

use crab_worker::Sender;
use crab_worker::sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct Services {
    /// Symfony's database, from `DATABASE_URL`. For MariaDB/MySQL: `MySqlPool` and
    /// `crab_worker::database::mysql()`, with the crate's `mysql` feature.
    pub db: PgPool,
    /// Sends messages back to Symfony, for PHP handlers to persist with Doctrine.
    pub symfony: Sender,
}

impl Services {
    pub async fn from_env() -> crab_worker::Result<Self> {
        let symfony_dsn = std::env::var("MESSENGER_TRANSPORT_DSN").map_err(|_| {
            crab_worker::Error::Config(
                "MESSENGER_TRANSPORT_DSN is not set: the transport PHP consumes, from Symfony's .env".into(),
            )
        })?;

        Ok(Self {
            db: crab_worker::database::postgres().await?,
            symfony: Sender::connect(&symfony_dsn).await?,
        })
    }

    /// For tests: a database pool that never connects, and a sender that keeps the messages.
    #[must_use]
    pub fn for_tests() -> Self {
        Self {
            db: PgPool::connect_lazy("postgresql://localhost/unused").expect("a valid URL"),
            symfony: Sender::memory(),
        }
    }
}
