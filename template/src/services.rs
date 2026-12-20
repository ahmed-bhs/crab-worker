//! What handlers need besides the message: database, PHP, HTTP clients...
//!
//! Built once at start-up, then cloned for each message: keep fields cheap to clone.

use crab_worker::Sender;
use crab_worker::sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct Services {
    /// The PHP app's database, from its own `.env`. For MariaDB/MySQL: `MySqlPool` and
    /// `crab_worker::database::mysql()`, with the crate's `mysql` feature.
    pub db: PgPool,
    /// Sends messages back to PHP, for its handlers to persist with Doctrine or Eloquent.
    pub php: Sender,
}

impl Services {
    pub async fn from_env() -> crab_worker::Result<Self> {
        Ok(Self {
            db: crab_worker::database::postgres().await?,
            php: Sender::from_env().await?,
        })
    }

    /// For tests: a database pool that never connects, and a sender that keeps the messages.
    #[must_use]
    pub fn for_tests() -> Self {
        Self {
            db: PgPool::connect_lazy("postgresql://localhost/unused").expect("a valid URL"),
            php: Sender::memory(),
        }
    }
}
