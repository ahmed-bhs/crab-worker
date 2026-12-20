//! Laravel's `failed_jobs` table, so that `php artisan queue:failed` and `queue:retry` see the
//! jobs that failed in Rust.

use super::LaravelConfig;
use crate::Result;

/// Records jobs that failed for good, when Laravel's database is one crab-worker reads.
#[derive(Debug)]
pub(crate) struct FailedJobs {
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    database: Option<(sqlx::AnyPool, String, crate::error::Service)>,
    connection: &'static str,
    queue: String,
}

// Without a database feature, nothing is awaited.
#[cfg_attr(
    not(any(feature = "postgres", feature = "mysql")),
    allow(unknown_lints, clippy::unused_async, clippy::unused_async_trait_impl)
)]
impl FailedJobs {
    pub(crate) async fn connect(config: &LaravelConfig) -> Result<Self> {
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        let database = match &config.failed_jobs {
            Some(failed) => {
                let pool = sql::pool(&failed.url).await?;
                let dialect = sql::Dialect::of(&failed.url);
                let insert = dialect.numbered(&format!(
                    "INSERT INTO {} (uuid, connection, queue, payload, exception) VALUES (?, ?, ?, ?, ?)",
                    sql::table(&failed.table)?
                ));
                Some((pool, insert, dialect.service()))
            }
            None => None,
        };
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        if database.is_none() {
            tracing::warn!(
                "Laravel's database is not configured (DB_CONNECTION pgsql, mysql or mariadb): jobs that fail in Rust \
                 will be logged, not recorded in failed_jobs"
            );
        }

        Ok(Self {
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            database,
            connection: config.connection_name(),
            queue: config.queue.clone(),
        })
    }

    /// Records `payload` as failed with `reason`, as Laravel's `DatabaseUuidFailedJobProvider` does.
    pub(crate) async fn record(&self, payload: &str, reason: &str) -> Result<()> {
        let uuid = serde_json::from_str::<serde_json::Value>(payload)
            .ok()
            .and_then(|payload| payload["uuid"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let exception = format!("crab-worker: {reason}");

        #[cfg(any(feature = "postgres", feature = "mysql"))]
        if let Some((pool, insert, service)) = &self.database {
            use crate::error::Context;

            sqlx::query(insert)
                .bind(&uuid)
                .bind(self.connection)
                .bind(&self.queue)
                .bind(payload)
                .bind(&exception)
                .execute(pool)
                .await
                .context(*service, || format!("record the failed job {uuid} in failed_jobs"))?;
            return Ok(());
        }

        tracing::error!(
            uuid,
            connection = self.connection,
            queue = self.queue,
            "job failed, not recorded: {exception}"
        );
        Ok(())
    }
}

/// SQL helpers shared with the database queue.
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) mod sql {
    use crate::error::{Error, Service, connect_within};
    use crate::{Result, redact};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Dialect {
        Postgres,
        MySql,
    }

    impl Dialect {
        pub(crate) fn of(url: &str) -> Self {
            if url.starts_with("mysql") || url.starts_with("mariadb") {
                Self::MySql
            } else {
                Self::Postgres
            }
        }

        /// `?` placeholders as `$1`, `$2`... on PostgreSQL.
        pub(crate) fn numbered(self, sql: &str) -> String {
            match self {
                Self::MySql => sql.to_owned(),
                Self::Postgres => {
                    use std::fmt::Write as _;

                    let mut out = String::with_capacity(sql.len() + 8);
                    let mut index = 0;
                    for character in sql.chars() {
                        if character == '?' {
                            index += 1;
                            let _ = write!(out, "${index}");
                        } else {
                            out.push(character);
                        }
                    }
                    out
                }
            }
        }

        pub(crate) fn service(self) -> Service {
            match self {
                Self::Postgres => Service::PostgreSql,
                Self::MySql => Service::MySql,
            }
        }

        /// A cast to a 64-bit integer, whatever the column's type.
        pub(crate) fn bigint(self, column: &str) -> String {
            match self {
                Self::Postgres => format!("CAST({column} AS BIGINT)"),
                Self::MySql => format!("CAST({column} AS SIGNED)"),
            }
        }
    }

    pub(crate) async fn pool(url: &str) -> Result<sqlx::AnyPool> {
        sqlx::any::install_default_drivers();
        let service = Dialect::of(url).service();
        let url = match url.split_once("://") {
            Some(("mariadb", rest)) => format!("mysql://{rest}"),
            Some(("pgsql", rest)) => format!("postgresql://{rest}"),
            _ => url.to_owned(),
        };
        if !(url.starts_with("postgres") || url.starts_with("mysql")) {
            return Err(Error::Config(format!(
                "Laravel's database {} is neither PostgreSQL nor MySQL/MariaDB",
                redact(&url)
            )));
        }
        connect_within(
            service,
            &url,
            sqlx::any::AnyPoolOptions::new()
                .max_connections(5)
                .acquire_timeout(crate::error::CONNECT_TIMEOUT)
                .connect(&url),
        )
        .await
    }

    /// A text column: through `sqlx::Any`, MySQL and MariaDB give `TEXT` columns as bytes.
    pub(crate) fn text(row: &sqlx::any::AnyRow, column: &str) -> std::result::Result<String, sqlx::Error> {
        use sqlx::Row;

        row.try_get::<String, _>(column).or_else(|_| {
            row.try_get::<Vec<u8>, _>(column)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
    }

    /// A table name, checked so it can go into SQL: letters, digits, `_` and one `.`.
    pub(crate) fn table(name: &str) -> Result<String> {
        let valid = !name.is_empty()
            && name.split('.').count() <= 2
            && name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '.');
        if valid {
            Ok(name.to_owned())
        } else {
            Err(Error::Config(format!(
                "`{name}` is not a table name crab-worker accepts: letters, digits, `_`, and `schema.table`"
            )))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn numbers_placeholders_for_postgres() {
            assert_eq!(Dialect::Postgres.numbered("a = ? AND b = ?"), "a = $1 AND b = $2");
            assert_eq!(Dialect::MySql.numbered("a = ?"), "a = ?");
        }

        #[test]
        fn refuses_odd_table_names() {
            assert!(table("jobs").is_ok());
            assert!(table("queue.jobs").is_ok());
            assert!(table("jobs; DROP TABLE users").is_err());
        }
    }
}
