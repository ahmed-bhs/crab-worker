//! The PHP app's database, for handlers that read or write it.
//!
//! The pools come from the app's own variables: Symfony's `DATABASE_URL`, written as Doctrine
//! reads it (Doctrine-only options such as `serverVersion` are dropped), or Laravel's `DB_URL`,
//! `DB_CONNECTION`, `DB_HOST`... PHP migrations stay the only owner of the schema; handlers write
//! SQL against the tables they create.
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
//! To persist through Doctrine or Eloquent (entities, listeners, validation), send a message that a
//! PHP handler saves instead: see [`Sender`](crate::Sender).

#[allow(unused_imports)]
use crate::error::Service;
use crate::{Error, Result};

/// Connections a pool opens at most, by default.
const MAX_CONNECTIONS: u32 = 10;

/// The URL of the PHP app's database: Symfony's `DATABASE_URL`, else Laravel's `DB_URL`, or
/// `DB_CONNECTION`, `DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME` and `DB_PASSWORD`.
///
/// # Errors
///
/// [`Error::Config`] if none is set, or if Laravel's is neither PostgreSQL, MySQL nor MariaDB.
pub fn url() -> Result<String> {
    url_from(|name| std::env::var(name).ok())
}

fn url_from(env: impl Fn(&str) -> Option<String>) -> Result<String> {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(url) = set("DATABASE_URL") {
        return Ok(url);
    }
    if set("DB_URL").is_none() && set("DB_CONNECTION").is_none() {
        return Err(Error::Config(
            "no database is set in the PHP app's .env: DATABASE_URL with Symfony, DB_CONNECTION, DB_HOST... with Laravel"
                .into(),
        ));
    }
    crate::laravel::app_database_url(env)
}

/// A pool to the PHP app's PostgreSQL database, from its [`url()`].
#[cfg(feature = "postgres")]
pub async fn postgres() -> Result<sqlx::PgPool> {
    let url = url()?;
    if url.starts_with("mysql") || url.starts_with("mariadb") {
        return Err(Error::Config(
            "the PHP app's database is MySQL or MariaDB: use crab_worker::database::mysql() and MySqlPool, with the \
             crate's `mysql` feature"
                .into(),
        ));
    }
    postgres_from_url(&url, MAX_CONNECTIONS).await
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

/// A pool to the PHP app's MariaDB or MySQL database, from its [`url()`]. Needs the `mysql` feature.
#[cfg(feature = "mysql")]
pub async fn mysql() -> Result<sqlx::MySqlPool> {
    mysql_from_url(&url()?, MAX_CONNECTIONS).await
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

    fn app(vars: &[(&str, &str)]) -> Result<String> {
        url_from(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn symfony_gives_its_database_url() {
        let url = app(&[("DATABASE_URL", "postgresql://app@db/app"), ("DB_CONNECTION", "mysql")]).unwrap();

        assert_eq!(url, "postgresql://app@db/app");
    }

    #[test]
    fn laravel_gives_its_db_variables() {
        let url = app(&[
            ("DATABASE_URL", ""),
            ("DB_URL", ""),
            ("DB_CONNECTION", "pgsql"),
            ("DB_HOST", "db"),
            ("DB_DATABASE", "shop"),
            ("DB_USERNAME", "app"),
            ("DB_PASSWORD", "s@cret/#"),
        ])
        .unwrap();

        assert_eq!(url, "postgresql://app:s%40cret%2F%23@db:5432/shop");
    }

    #[test]
    fn without_a_database_the_error_names_both_frameworks() {
        let error = app(&[]).unwrap_err().to_string();

        assert!(
            error.contains("DATABASE_URL") && error.contains("DB_CONNECTION"),
            "{error}"
        );
    }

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
