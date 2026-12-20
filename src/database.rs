//! Symfony's database, for handlers that read or write it.
//!
//! The pools come from Symfony's `DATABASE_URL`, written as Doctrine reads it: Doctrine-only
//! options such as `serverVersion` are dropped. Doctrine migrations stay the only owner of the
//! schema; handlers write SQL against the tables they create.
//!
//! ```no_run
//! # async fn run() -> crab_worker::Result<()> {
//! let db = crab_worker::database::postgres().await?; // or database::mysql() for MariaDB/MySQL
//! let orders: i64 = crab_worker::sqlx::query_scalar("SELECT count(*) FROM orders")
//!     .fetch_one(&db)
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! To persist through Doctrine itself (entities, listeners, validation), send a message that a
//! PHP handler saves instead: see [`Sender`](crate::Sender).

#[allow(unused_imports)]
use crate::error::Service;
use crate::{Error, Result};

/// Connections a pool opens at most, by default.
const MAX_CONNECTIONS: u32 = 10;

fn database_url() -> Result<String> {
    std::env::var("DATABASE_URL")
        .map_err(|_| Error::Config("DATABASE_URL is not set: the worker needs the same value as Symfony's .env".into()))
}

/// A pool to Symfony's PostgreSQL database, from `DATABASE_URL`.
#[cfg(feature = "postgres")]
pub async fn postgres() -> Result<sqlx::PgPool> {
    postgres_from_url(&database_url()?, MAX_CONNECTIONS).await
}

/// A pool to a PostgreSQL database, from a Doctrine URL.
#[cfg(feature = "postgres")]
pub async fn postgres_from_url(url: &str, max_connections: u32) -> Result<sqlx::PgPool> {
    let url = crate::symfony::doctrine::postgres_url(url)?;

    let connecting = sqlx::postgres::PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(&url);
    crate::error::connect_within(Service::PostgreSql, &url, connecting).await
}

/// A pool to Symfony's MariaDB or MySQL database, from `DATABASE_URL`. Needs the `mysql` feature.
#[cfg(feature = "mysql")]
pub async fn mysql() -> Result<sqlx::MySqlPool> {
    mysql_from_url(&database_url()?, MAX_CONNECTIONS).await
}

/// A pool to a MariaDB or MySQL database, from a Doctrine URL such as
/// `mysql://app:secret@127.0.0.1:3306/app?serverVersion=10.11.2-MariaDB&charset=utf8mb4`.
#[cfg(feature = "mysql")]
pub async fn mysql_from_url(url: &str, max_connections: u32) -> Result<sqlx::MySqlPool> {
    let url = mysql_url(url)?;

    let connecting = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(max_connections)
        .connect(&url);
    crate::error::connect_within(Service::MySql, &url, connecting).await
}

/// A Doctrine MySQL URL as sqlx reads it: `mysql://` scheme, Doctrine-only options dropped.
#[cfg_attr(not(feature = "mysql"), allow(dead_code))]
fn mysql_url(url: &str) -> Result<String> {
    let mut dsn = crate::dsn::Dsn::parse(url)?;
    if !matches!(
        dsn.url.scheme(),
        "mysql" | "mysql2" | "mysqli" | "pdo-mysql" | "mariadb"
    ) {
        return Err(Error::Config(format!(
            "`{}://` is not a MySQL or MariaDB URL",
            dsn.url.scheme()
        )));
    }
    for doctrine_only in ["serverVersion", "driver", "unix_socket", "default_dbname"] {
        dsn.take(doctrine_only);
    }

    let path = dsn.url.path().to_owned();
    let url = dsn.connection_url(&path, true);
    let (_, rest) = url.split_once("://").expect("a parsed URL has a scheme");

    Ok(format!("mysql://{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_doctrine_mariadb_url() {
        let url = mysql_url("mysql://app:s%40cret@db:3306/app?serverVersion=10.11.2-MariaDB&charset=utf8mb4").unwrap();

        assert_eq!(url, "mysql://app:s%40cret@db:3306/app?charset=utf8mb4");
    }

    #[test]
    fn refuses_another_database() {
        mysql_url("postgresql://app@db/app").expect_err("not MySQL");
    }
}
