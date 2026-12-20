//! Laravel's queues, read and written as Laravel does: Redis and the database (`jobs` table).
//!
//! The configuration comes from Laravel's own environment, as `config/queue.php` reads it:
//!
//! ```text
//! CRAB_WORKER_DSN=laravel://redis?queue=rust      # REDIS_HOST, REDIS_PORT, REDIS_PASSWORD, REDIS_PREFIX...
//! CRAB_WORKER_DSN=laravel://database?queue=rust   # DB_CONNECTION, DB_HOST, DB_DATABASE..., DB_QUEUE_TABLE
//! CRAB_WORKER_DSN=laravel://?queue=rust           # the driver of QUEUE_CONNECTION
//! ```
//!
//! Give the Rust worker its own queue (`->onQueue('rust')`): it takes every job of its queue.
//!
//! A job reaches handlers as JSON of its properties ([`php`] reads PHP's `serialize()`), with
//! its class as message type: `App\Jobs\SendInvoice`. `$tries`, `$backoff` and `retryUntil()`
//! of the job apply. A job that fails for good goes to `failed_jobs`, so `php artisan
//! queue:failed` and `queue:retry` work as usual.
//!
//! Not supported, rejected with an explicit reason: closures, encrypted jobs
//! (`ShouldBeEncrypted`), chains and batches, queued event listeners, mailables and
//! notifications. Keep those on a PHP queue.

#[cfg(any(feature = "postgres", feature = "mysql"))]
pub mod database;
mod failed;
mod payload;
pub use payload::UUID_HEADER;
pub mod php;
#[cfg(feature = "redis")]
pub mod redis;

use std::time::Duration;

use crate::dsn::Dsn;
use crate::{Error, Result};

/// Where a Laravel queue is, read from Laravel's environment and the DSN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaravelConfig {
    pub driver: Driver,
    /// The queue consumed, and the one jobs are sent to.
    pub queue: String,
    /// A job reserved longer than this (its worker died) is handed out again.
    pub retry_after: Duration,
    /// The database where failed jobs are recorded, if Laravel has one crab-worker reads.
    pub failed_jobs: Option<FailedJobsConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Driver {
    /// `QUEUE_CONNECTION=redis`. `prefix` is put before every key, as Laravel does.
    Redis { url: String, prefix: String },
    /// `QUEUE_CONNECTION=database`: rows of `table`.
    Database { url: String, table: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJobsConfig {
    pub url: String,
    pub table: String,
}

impl LaravelConfig {
    /// Reads a `laravel://` DSN, and Laravel's variables from the process environment.
    pub fn from_dsn(dsn: &str) -> Result<Self> {
        Self::from_dsn_and_env(dsn, |name| std::env::var(name).ok())
    }

    /// Like [`from_dsn`](Self::from_dsn), with the variables from `env`, for tests.
    pub fn from_dsn_and_env(dsn: &str, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let env = |name: &str| laravel_env(env(name));
        let mut dsn = Dsn::parse(dsn)?;
        if dsn.url.scheme() != "laravel" {
            return Err(Error::Config(format!(
                "`{}://` is not a Laravel DSN: use laravel://redis, laravel://database or laravel://",
                dsn.url.scheme()
            )));
        }

        let driver_name = match dsn.url.host_str().filter(|host| !host.is_empty()) {
            Some(driver) => driver.to_owned(),
            None => env("QUEUE_CONNECTION").unwrap_or_else(|| "database".into()),
        };
        let (driver, env_queue, env_retry_after) = match driver_name.as_str() {
            "redis" => (redis_driver(&env, &mut dsn), "REDIS_QUEUE", "REDIS_QUEUE_RETRY_AFTER"),
            "database" => (database_driver(&env, &mut dsn)?, "DB_QUEUE", "DB_QUEUE_RETRY_AFTER"),
            other => {
                return Err(Error::Config(format!(
                    "the Laravel queue connection `{other}` is not one crab-worker reads: use redis or database \
                     (QUEUE_CONNECTION, or laravel://redis / laravel://database)"
                )));
            }
        };

        let queue = dsn
            .take("queue")
            .or_else(|| env(env_queue))
            .unwrap_or_else(|| "default".into());
        let retry_after = match dsn.take_seconds("retry_after")? {
            Some(retry_after) => retry_after,
            None => Duration::from_secs(parse_env(&env, env_retry_after)?.unwrap_or(90)),
        };
        let failed_jobs = match env("QUEUE_FAILED_DRIVER").as_deref() {
            Some("null") => None,
            _ => database_url(&env).ok().map(|url| FailedJobsConfig {
                url,
                table: "failed_jobs".into(),
            }),
        };
        dsn.warn_unknown("Laravel queue", &[]);

        Ok(Self {
            driver,
            queue,
            retry_after,
            failed_jobs,
        })
    }

    /// The connection name Laravel records in `failed_jobs`.
    pub(crate) fn connection_name(&self) -> &'static str {
        match self.driver {
            Driver::Redis { .. } => "redis",
            Driver::Database { .. } => "database",
        }
    }
}

fn redis_driver(env: &impl Fn(&str) -> Option<String>, dsn: &mut Dsn) -> Driver {
    let url = if let Some(url) = env("REDIS_URL").filter(|url| !url.is_empty()) {
        url
    } else {
        {
            let host = env("REDIS_HOST").unwrap_or_else(|| "127.0.0.1".into());
            let port = env("REDIS_PORT").unwrap_or_else(|| "6379".into());
            let database = env("REDIS_DB").unwrap_or_else(|| "0".into());
            let credentials = match (env("REDIS_USERNAME"), env("REDIS_PASSWORD")) {
                (None, None) => String::new(),
                (user, password) => format!(
                    "{}:{}@",
                    encode(&user.unwrap_or_default()),
                    encode(&password.unwrap_or_default())
                ),
            };
            format!("redis://{credentials}{host}:{port}/{database}")
        }
    };
    if env("REDIS_QUEUE_CONNECTION").is_some_and(|connection| connection != "default") {
        tracing::warn!(
            "REDIS_QUEUE_CONNECTION is not `default`: crab-worker uses the default Redis connection (REDIS_HOST...)"
        );
    }
    // Laravel's default: Str::slug(APP_NAME) . '-database-'.
    let prefix = dsn.take("prefix").or_else(|| env("REDIS_PREFIX")).unwrap_or_else(|| {
        format!(
            "{}-database-",
            slug(&env("APP_NAME").unwrap_or_else(|| "laravel".into()))
        )
    });

    Driver::Redis { url, prefix }
}

fn database_driver(env: &impl Fn(&str) -> Option<String>, dsn: &mut Dsn) -> Result<Driver> {
    if env("DB_QUEUE_CONNECTION").is_some() {
        tracing::warn!("DB_QUEUE_CONNECTION is set: crab-worker uses the default database connection (DB_HOST...)");
    }
    Ok(Driver::Database {
        url: database_url(env)?,
        table: dsn
            .take("table")
            .or_else(|| env("DB_QUEUE_TABLE"))
            .unwrap_or_else(|| "jobs".into()),
    })
}

/// [`database_url`] from raw variables, where `null` and `empty` mean what they do in Laravel.
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) fn app_database_url(env: impl Fn(&str) -> Option<String>) -> Result<String> {
    database_url(&|name: &str| laravel_env(env(name)))
}

/// Laravel's database, from `DB_URL` or `DB_CONNECTION`, `DB_HOST`, `DB_PORT`...
fn database_url(env: &impl Fn(&str) -> Option<String>) -> Result<String> {
    // `DB_URL=`, left empty, counts as not set.
    if let Some(url) = env("DB_URL").filter(|url| !url.is_empty()) {
        return Ok(url);
    }
    let connection = env("DB_CONNECTION").unwrap_or_else(|| "sqlite".into());
    let (scheme, port) = match connection.as_str() {
        "pgsql" => ("postgresql", "5432"),
        "mysql" | "mariadb" => ("mysql", "3306"),
        other => {
            return Err(Error::Config(format!(
                "DB_CONNECTION is `{other}`: crab-worker reads Laravel's database on PostgreSQL (pgsql), MySQL or \
                 MariaDB"
            )));
        }
    };
    Ok(format!(
        "{scheme}://{}:{}@{}:{}/{}",
        encode(&env("DB_USERNAME").unwrap_or_else(|| "root".into())),
        encode(&env("DB_PASSWORD").unwrap_or_default()),
        env("DB_HOST").unwrap_or_else(|| "127.0.0.1".into()),
        env("DB_PORT").unwrap_or_else(|| port.into()),
        env("DB_DATABASE").unwrap_or_else(|| "laravel".into()),
    ))
}

fn parse_env(env: &impl Fn(&str) -> Option<String>, name: &str) -> Result<Option<u64>> {
    env(name)
        .map(|value| {
            value
                .parse()
                .map_err(|_| Error::Config(format!("{name} is `{value}`, which is not a number of seconds")))
        })
        .transpose()
}

/// Laravel's `env()`: `null` is no value, `empty` an empty one.
fn laravel_env(value: Option<String>) -> Option<String> {
    match value.as_deref() {
        None | Some("null" | "(null)") => None,
        Some("empty" | "(empty)") => Some(String::new()),
        Some(_) => value,
    }
}

fn encode(part: &str) -> String {
    percent_encoding::utf8_percent_encode(part, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// Laravel's `Str::slug` for ASCII names: `My App` gives `my-app`.
fn slug(text: &str) -> String {
    let mut slug = String::new();
    for character in text.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(dsn: &str, vars: &[(&str, &str)]) -> Result<LaravelConfig> {
        let vars: HashMap<String, String> = vars.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        LaravelConfig::from_dsn_and_env(dsn, |name| vars.get(name).cloned())
    }

    #[test]
    fn reads_redis_from_laravel_env() {
        let config = config(
            "laravel://redis?queue=rust",
            &[
                ("APP_NAME", "My Shop"),
                ("REDIS_HOST", "cache"),
                ("REDIS_PASSWORD", "s3cr:t"),
                ("REDIS_PORT", "6380"),
                ("REDIS_QUEUE_RETRY_AFTER", "120"),
                ("DB_CONNECTION", "pgsql"),
                ("DB_HOST", "db"),
                ("DB_DATABASE", "shop"),
                ("DB_USERNAME", "shop"),
                ("DB_PASSWORD", "pw"),
            ],
        )
        .unwrap();

        assert_eq!(
            config.driver,
            Driver::Redis {
                url: "redis://:s3cr%3At@cache:6380/0".into(),
                prefix: "my-shop-database-".into()
            }
        );
        assert_eq!(config.queue, "rust");
        assert_eq!(config.retry_after, Duration::from_secs(120));
        assert_eq!(config.failed_jobs.unwrap().url, "postgresql://shop:pw@db:5432/shop");
    }

    #[test]
    fn redis_password_null_means_none() {
        let config = config("laravel://redis", &[("REDIS_PASSWORD", "null")]).unwrap();

        assert_eq!(
            config.driver,
            Driver::Redis {
                url: "redis://127.0.0.1:6379/0".into(),
                prefix: "laravel-database-".into()
            }
        );
        assert_eq!(config.queue, "default");
        assert_eq!(config.failed_jobs, None, "SQLite by default: not read");
    }

    #[test]
    fn reads_the_database_queue() {
        let config = config(
            "laravel://",
            &[
                ("QUEUE_CONNECTION", "database"),
                ("DB_CONNECTION", "mariadb"),
                ("DB_HOST", "db"),
                ("DB_DATABASE", "shop"),
                ("DB_QUEUE", "rust"),
                ("DB_QUEUE_TABLE", "queue_jobs"),
            ],
        )
        .unwrap();

        assert_eq!(
            config.driver,
            Driver::Database {
                url: "mysql://root:@db:3306/shop".into(),
                table: "queue_jobs".into()
            }
        );
        assert_eq!(config.queue, "rust");
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let sqlite = config("laravel://database", &[("DB_CONNECTION", "sqlite")]).unwrap_err();
        assert!(sqlite.to_string().contains("sqlite"), "{sqlite}");

        let sqs = config("laravel://sqs", &[]).unwrap_err();
        assert!(sqs.to_string().contains("`sqs`"), "{sqs}");
    }

    #[test]
    fn slugs_like_laravel() {
        assert_eq!(slug("Laravel"), "laravel");
        assert_eq!(slug("My  Shop!"), "my-shop");
    }
}
