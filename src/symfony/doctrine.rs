//! PostgreSQL, as written by Symfony's Doctrine transport.
//!
//! Messages are rows of the `messenger_messages` table. A worker claims a row by setting its
//! `delivered_at`, and deletes it once handled. It wakes up on the `NOTIFY` that Symfony sends
//! on the channel named after the table, with the queue name as payload, when `use_notify` is
//! on (the default for PostgreSQL); recent Symfony versions send it after each insert, older
//! ones from a trigger. It also wakes up when the next delayed message is due, and at the
//! latest every `check_delayed_interval`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use sqlx::Row;
use sqlx::postgres::{PgListener, PgPool, PgPoolOptions, PgRow};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::dsn::Dsn;
use crate::error::{CONNECT_TIMEOUT, Context, Service, connect_within};
use crate::inspect::{Inspect, Peeked, Stats};
use crate::{Delivery, Envelope, Error, Result, Transport};

/// Options matching those of Symfony's Doctrine transport.
#[derive(Debug, Clone)]
pub struct DoctrineOptions {
    /// Table of the messages, optionally with its schema: `myschema.messenger_messages`.
    pub table_name: String,
    /// Only messages of this queue are consumed: give the Rust transport its own queue name.
    pub queue_name: String,
    /// A message claimed for longer than this (its worker probably died) is delivered again.
    pub redeliver_timeout: Duration,
    /// Longest wait between two looks at the table, for delayed messages and missed notifications.
    pub check_delayed_interval: Duration,
    /// Rows claimed per query. Not a Symfony option: set it in code.
    pub batch_size: usize,
}

impl Default for DoctrineOptions {
    fn default() -> Self {
        Self {
            table_name: "messenger_messages".into(),
            queue_name: "default".into(),
            redeliver_timeout: Duration::from_secs(3600),
            check_delayed_interval: Duration::from_secs(60),
            batch_size: 32,
        }
    }
}

impl DoctrineOptions {
    /// Reads a Symfony Messenger DSN, and returns the connection URL with the options.
    ///
    /// - `doctrine://default?queue_name=rust`: the connection comes from `database_url`, which is
    ///   Symfony's `DATABASE_URL`;
    /// - `postgresql://user:pass@host:5432/db?queue_name=rust`: the DSN holds the connection.
    ///
    /// Options: `table_name`, `queue_name`, `redeliver_timeout` (seconds), `check_delayed_interval`
    /// (milliseconds). Symfony's other options are ignored.
    pub fn from_dsn(dsn: &str, database_url: Option<&str>) -> Result<(String, Self)> {
        let mut dsn = Dsn::parse(dsn)?;
        let defaults = Self::default();

        let options = Self {
            table_name: dsn.take("table_name").unwrap_or(defaults.table_name),
            queue_name: dsn.take("queue_name").unwrap_or(defaults.queue_name),
            redeliver_timeout: dsn
                .take_seconds("redeliver_timeout")?
                .unwrap_or(defaults.redeliver_timeout),
            check_delayed_interval: dsn
                .take_millis("check_delayed_interval")?
                .unwrap_or(defaults.check_delayed_interval),
            batch_size: defaults.batch_size,
        };
        for symfony_only in ["auto_setup", "use_notify", "get_notify_timeout"] {
            dsn.take(symfony_only);
        }

        let url = match dsn.url.scheme() {
            "doctrine" => {
                let database_url = database_url.ok_or_else(|| {
                    Error::Config(
                        "a `doctrine://` DSN takes its connection from DATABASE_URL, which is not set: give the \
                         worker the same value as Symfony's .env"
                            .into(),
                    )
                })?;
                // What is left of a doctrine:// DSN can only be a Messenger option, misspelled.
                dsn.warn_unknown("Doctrine transport", &[]);
                postgres_url(database_url)?
            }
            "postgres" | "postgresql" | "pgsql" | "pdo-pgsql" => postgres_url(dsn.url.as_str())?,
            other => {
                return Err(Error::Config(format!(
                    "`{other}://` is not a PostgreSQL DSN: use doctrine://default?queue_name=… or postgresql://…"
                )));
            }
        };

        Ok((url, options))
    }
}

/// A Doctrine database URL as sqlx reads it: `postgresql://` scheme, no Doctrine-only options.
pub(crate) fn postgres_url(url: &str) -> Result<String> {
    let mut dsn = Dsn::parse(url)?;
    if !matches!(dsn.url.scheme(), "postgres" | "postgresql" | "pgsql" | "pdo-pgsql") {
        return Err(Error::Config(format!(
            "DATABASE_URL is a `{}://` URL; the Doctrine transport needs PostgreSQL (postgresql://…)",
            dsn.url.scheme()
        )));
    }
    for doctrine_only in ["serverVersion", "charset", "driver"] {
        dsn.take(doctrine_only);
    }
    // Also drops Messenger options, which a postgresql:// DSN mixes with the connection's.
    for messenger in [
        "table_name",
        "queue_name",
        "redeliver_timeout",
        "check_delayed_interval",
        "auto_setup",
        "use_notify",
        "get_notify_timeout",
    ] {
        dsn.take(messenger);
    }

    let path = dsn.url.path().to_owned();
    let url = dsn.connection_url(&path, true);
    let (_, rest) = url.split_once("://").expect("a parsed URL has a scheme");

    Ok(format!("postgresql://{rest}"))
}

/// Identifies a claimed row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoctrineReceipt {
    pub id: i64,
}

impl std::fmt::Debug for DoctrineTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoctrineTransport")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

pub struct DoctrineTransport {
    pool: PgPool,
    listener: Mutex<PgListener>,
    options: DoctrineOptions,
    sql: Arc<Sql>,
    channel: String,
    /// Rows claimed but not handed out yet.
    claimed: Arc<Mutex<VecDeque<Delivery<DoctrineReceipt>>>>,
}

struct Sql {
    claim: String,
    next_due: String,
    delete: String,
    retry: String,
    release: String,
    stats: String,
    peek: String,
    send: String,
}

impl DoctrineTransport {
    /// Connects with a URL such as `postgresql://app:secret@localhost:5432/app`.
    pub async fn connect(url: &str, options: DoctrineOptions) -> Result<Self> {
        let pool = connect_within(
            Service::PostgreSql,
            url,
            PgPoolOptions::new()
                .max_connections(10)
                .acquire_timeout(CONNECT_TIMEOUT)
                .connect(url),
        )
        .await?;

        Self::from_pool(pool, options).await
    }

    /// Connects from Symfony's Messenger DSN; a `doctrine://` DSN takes the connection from the
    /// `DATABASE_URL` environment variable, as Symfony does. See [`DoctrineOptions::from_dsn`].
    pub async fn from_dsn(dsn: &str) -> Result<Self> {
        let database_url = std::env::var("DATABASE_URL").ok();
        let (url, options) = DoctrineOptions::from_dsn(dsn, database_url.as_deref())?;

        Self::connect(&url, options).await
    }

    /// Uses an existing pool; one of its connections is kept for `LISTEN`.
    pub async fn from_pool(pool: PgPool, options: DoctrineOptions) -> Result<Self> {
        let table = TableName::parse(&options.table_name)?;

        let channel = table.channel();
        let mut listener = PgListener::connect_with(&pool).await.context(Service::PostgreSql, || {
            "open the connection that listens for notifications".into()
        })?;
        listener.listen(&channel).await.context(Service::PostgreSql, || {
            format!("listen for notifications on channel \"{channel}\"")
        })?;

        // Symfony stores dates in UTC, in columns without time zone.
        let now = "timezone('UTC', now())";
        let t = table.sql();

        // `ORDER BY available_at` alone lets PostgreSQL walk Symfony's index on
        // (queue_name, available_at, delivered_at, id) instead of sorting the whole table.
        let sql = Sql {
            claim: format!(
                "UPDATE {t} SET delivered_at = {now} \
                 WHERE id IN ( \
                     SELECT id FROM {t} \
                     WHERE queue_name = $1 \
                       AND available_at <= {now} \
                       AND (delivered_at IS NULL OR delivered_at < {now} - make_interval(secs => $2)) \
                     ORDER BY available_at \
                     LIMIT $3 \
                     FOR UPDATE SKIP LOCKED \
                 ) \
                 RETURNING id, body, headers"
            ),
            next_due: format!(
                "SELECT EXTRACT(EPOCH FROM min(available_at) - {now})::float8 FROM {t} \
                 WHERE queue_name = $1 AND delivered_at IS NULL AND available_at > {now}"
            ),
            delete: format!("DELETE FROM {t} WHERE id = $1"),
            retry: format!(
                "UPDATE {t} SET delivered_at = NULL, available_at = {now} + make_interval(secs => $2), headers = $3 \
                 WHERE id = $1"
            ),
            release: format!("UPDATE {t} SET delivered_at = NULL WHERE id = ANY($1)"),
            // Symfony notifies the workers after each insert; so do we.
            send: format!(
                "WITH sent AS ( \
                   INSERT INTO {t} (body, headers, queue_name, created_at, available_at) \
                   VALUES ($1, $2, $3, {now}, {now}) RETURNING id \
                 ) SELECT pg_notify($4, $3) FROM sent"
            ),
            stats: format!(
                "SELECT \
                   count(*) FILTER (WHERE available_at <= {now} AND {waiting}), \
                   count(*) FILTER (WHERE available_at > {now} AND {waiting}), \
                   count(*) FILTER (WHERE NOT {waiting}) \
                 FROM {t} WHERE queue_name = $1",
                waiting = format_args!("(delivered_at IS NULL OR delivered_at < {now} - make_interval(secs => $2))"),
            ),
            peek: format!(
                "SELECT id, body, headers, \
                   CASE WHEN delivered_at IS NOT NULL AND delivered_at >= {now} - make_interval(secs => $2) \
                          THEN 'in progress since ' || delivered_at || ' UTC' \
                        WHEN available_at > {now} THEN 'delayed until ' || available_at || ' UTC' \
                        ELSE 'ready' END AS state \
                 FROM {t} WHERE queue_name = $1 ORDER BY available_at, id LIMIT $3"
            ),
        };

        Ok(Self {
            pool,
            listener: Mutex::new(listener),
            options,
            sql: Arc::new(sql),
            channel: table.channel(),
            claimed: Arc::new(Mutex::new(VecDeque::new())),
        })
    }

    /// The next claimed row, claiming a new batch when none is left.
    async fn next_claimed(&self) -> Result<Option<Delivery<DoctrineReceipt>>> {
        // Taken before the task starts, so that `close` waits for a claim under way.
        let mut claimed = Arc::clone(&self.claimed).lock_owned().await;
        if let Some(next) = claimed.pop_front() {
            return Ok(Some(next));
        }

        let (pool, sql) = (self.pool.clone(), Arc::clone(&self.sql));
        let (queue, redeliver, batch) = (
            self.options.queue_name.clone(),
            self.options.redeliver_timeout.as_secs_f64(),
            i64::try_from(self.options.batch_size.max(1)).unwrap_or(i64::MAX),
        );

        // In its own task: if the consumer stops while a batch is being claimed, the rows still
        // reach the buffer, and `close` gives them back instead of leaving them claimed.
        let task = tokio::spawn(async move {
            let rows = sqlx::query(&sql.claim)
                .bind(&queue)
                .bind(redeliver)
                .bind(batch)
                .fetch_all(&pool)
                .await?;
            let mut batch = rows.iter().map(delivery).collect::<Result<Vec<_>>>()?;
            batch.sort_by_key(|delivery| delivery.receipt.id);
            claimed.extend(batch);
            Ok::<_, Error>(())
        });

        match task.await {
            // Taken out here and not in the task, whose result is lost if the consumer stops.
            Ok(claim) => claim?,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
        Ok(self.claimed.lock().await.pop_front())
    }

    /// Seconds until the next delayed message of the queue is due, if there is one.
    async fn next_due_in(&self) -> Result<Option<Duration>> {
        let seconds: Option<f64> = sqlx::query_scalar(&self.sql.next_due)
            .bind(&self.options.queue_name)
            .fetch_one(&self.pool)
            .await?;

        Ok(seconds.map(|seconds| Duration::from_secs_f64(seconds.max(0.0))))
    }

    async fn wait_for_notification(&self) -> Result<()> {
        let mut wait = self.options.check_delayed_interval;
        if let Some(next_due_in) = self.next_due_in().await? {
            wait = wait.min(next_due_in);
        }

        let mut listener = self.listener.lock().await;
        let deadline = Instant::now() + wait;

        loop {
            match tokio::time::timeout_at(deadline, listener.try_recv()).await {
                // Time to look at the table again.
                Err(_elapsed) => return Ok(()),
                Ok(Ok(Some(notification))) if notification.payload() == self.options.queue_name => return Ok(()),
                // A message for another queue of the same table.
                Ok(Ok(Some(_))) => {}
                // The connection was lost and will be reopened: notifications may have been missed.
                Ok(Ok(None)) => return Ok(()),
                Ok(Err(error)) => return Err(error.into()),
            }
        }
    }
}

fn delivery(row: &PgRow) -> Result<Delivery<DoctrineReceipt>> {
    let id: i64 = row.try_get("id")?;
    let body: String = row.try_get("body")?;
    let raw_headers: String = row.try_get("headers")?;

    let headers = Envelope::headers_from_json(&raw_headers).unwrap_or_else(|error| {
        tracing::warn!(id, %error, "the headers of the message are not JSON");
        HashMap::new()
    });

    Ok(Delivery {
        envelope: Envelope::new(body, headers),
        receipt: DoctrineReceipt { id },
    })
}

impl DoctrineTransport {
    /// Adds a message to the table, for the queue of this transport, and notifies its workers.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        sqlx::query(&self.sql.send)
            .bind(envelope.body())
            .bind(serde_json::to_string(envelope.headers())?)
            .bind(&self.options.queue_name)
            .bind(&self.channel)
            .execute(&self.pool)
            .await
            .context(Service::PostgreSql, || {
                format!(
                    "insert a message into table {} (queue \"{}\")",
                    self.options.table_name, self.options.queue_name
                )
            })?;

        Ok(())
    }
}

impl Inspect for DoctrineTransport {
    async fn stats(&self) -> Result<Stats> {
        let (ready, delayed, in_progress): (i64, i64, i64) = sqlx::query_as(&self.sql.stats)
            .bind(&self.options.queue_name)
            .bind(self.options.redeliver_timeout.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;

        let count = |value: i64| Some(u64::try_from(value).unwrap_or_default());
        Ok(Stats {
            ready: count(ready),
            delayed: count(delayed),
            in_progress: count(in_progress),
        })
    }

    async fn peek(&self, limit: usize) -> Result<Vec<Peeked>> {
        let rows = sqlx::query(&self.sql.peek)
            .bind(&self.options.queue_name)
            .bind(self.options.redeliver_timeout.as_secs_f64())
            .bind(i64::try_from(limit).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await?;

        rows.iter()
            .map(|row| {
                let delivery = delivery(row)?;
                Ok(Peeked {
                    id: delivery.receipt.id.to_string(),
                    envelope: delivery.envelope,
                    state: row.try_get("state")?,
                })
            })
            .collect()
    }
}

// The operations, without the context their errors get in `impl Transport` below.
impl DoctrineTransport {
    async fn receive_raw(&self) -> Result<Delivery<DoctrineReceipt>> {
        loop {
            if let Some(delivery) = self.next_claimed().await? {
                return Ok(delivery);
            }

            self.wait_for_notification().await?;
        }
    }

    async fn ack_raw(&self, receipt: DoctrineReceipt) -> Result<()> {
        sqlx::query(&self.sql.delete)
            .bind(receipt.id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    async fn retry_raw(&self, receipt: DoctrineReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        sqlx::query(&self.sql.retry)
            .bind(receipt.id)
            .bind(delay.as_secs_f64())
            .bind(serde_json::to_string(envelope.headers())?)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    async fn reject_raw(&self, receipt: DoctrineReceipt) -> Result<()> {
        // Symfony's Doctrine transport deletes rejected messages too.
        self.ack(receipt).await
    }

    async fn close_raw(&self) -> Result<()> {
        let mut claimed = self.claimed.lock().await;
        let ids: Vec<i64> = claimed.drain(..).map(|delivery| delivery.receipt.id).collect();

        if !ids.is_empty() {
            sqlx::query(&self.sql.release).bind(&ids).execute(&self.pool).await?;
        }

        Ok(())
    }
}

impl Transport for DoctrineTransport {
    type Receipt = DoctrineReceipt;

    async fn receive(&self) -> Result<Delivery<DoctrineReceipt>> {
        self.receive_raw().await.context(Service::PostgreSql, || {
            format!(
                "receive messages from table {} (queue \"{}\")",
                self.options.table_name, self.options.queue_name
            )
        })
    }

    async fn ack(&self, receipt: DoctrineReceipt) -> Result<()> {
        let id = receipt.id;
        self.ack_raw(receipt).await.context(Service::PostgreSql, || {
            format!("delete handled message {id} from table {}", self.options.table_name)
        })
    }

    async fn retry(&self, receipt: DoctrineReceipt, envelope: Envelope, delay: Duration) -> Result<()> {
        let id = receipt.id;
        self.retry_raw(receipt, envelope, delay)
            .await
            .context(Service::PostgreSql, || {
                format!("schedule message {id} of table {} for a retry", self.options.table_name)
            })
    }

    async fn reject(&self, receipt: DoctrineReceipt, _reason: &str) -> Result<()> {
        let id = receipt.id;
        self.reject_raw(receipt).await.context(Service::PostgreSql, || {
            format!("delete rejected message {id} from table {}", self.options.table_name)
        })
    }

    async fn close(&self) -> Result<()> {
        self.close_raw().await.context(Service::PostgreSql, || {
            format!(
                "give back the messages claimed in advance in table {}",
                self.options.table_name
            )
        })
    }
}

/// `table` or `schema.table`, with or without double quotes around each part.
#[derive(Debug, PartialEq, Eq)]
struct TableName {
    parts: Vec<String>,
}

impl TableName {
    fn parse(raw: &str) -> Result<Self> {
        let parts: Vec<String> = raw
            .split('.')
            .map(|part| part.trim().trim_matches('"').to_owned())
            .collect();

        let valid =
            (1..=2).contains(&parts.len()) && parts.iter().all(|part| !part.is_empty() && !part.contains(['"', '\0']));

        if !valid {
            return Err(Error::Config(format!(
                "`{raw}` is not a table name (`table` or `schema.table`)"
            )));
        }

        Ok(Self { parts })
    }

    /// Quoted for SQL: `"schema"."table"`.
    fn sql(&self) -> String {
        self.parts
            .iter()
            .map(|part| format!("\"{part}\""))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// Channel of Symfony's `NOTIFY`: the table name as configured, `schema.table`.
    fn channel(&self) -> String {
        self.parts.join(".")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctrine_dsn_uses_the_database_url() {
        let (url, options) = DoctrineOptions::from_dsn(
            "doctrine://default?queue_name=rust&auto_setup=0&check_delayed_interval=5000",
            Some("postgresql://app:secret@db:5432/app?serverVersion=16&charset=utf8"),
        )
        .unwrap();

        assert_eq!(url, "postgresql://app:secret@db:5432/app");
        assert_eq!(options.queue_name, "rust");
        assert_eq!(options.table_name, "messenger_messages");
        assert_eq!(options.check_delayed_interval, Duration::from_secs(5));
    }

    #[test]
    fn postgresql_dsn_holds_the_connection() {
        let (url, options) = DoctrineOptions::from_dsn(
            "postgresql://app:secret@db/app?sslmode=require&table_name=queue.messages&queue_name=rust",
            None,
        )
        .unwrap();

        assert_eq!(url, "postgresql://app:secret@db/app?sslmode=require");
        assert_eq!(options.table_name, "queue.messages");
        assert_eq!(options.queue_name, "rust");
    }

    #[test]
    fn doctrine_dsn_without_database_url_is_refused() {
        assert!(DoctrineOptions::from_dsn("doctrine://default", None).is_err());
        assert!(DoctrineOptions::from_dsn("doctrine://default", Some("mysql://app@db/app")).is_err());
        assert!(DoctrineOptions::from_dsn("redis://localhost", None).is_err());
    }

    #[test]
    fn table_without_schema() {
        let table = TableName::parse("messenger_messages").unwrap();

        assert_eq!(table.sql(), r#""messenger_messages""#);
        assert_eq!(table.channel(), "messenger_messages");
    }

    #[test]
    fn table_with_schema_quoted_or_not() {
        for raw in ["myschema.messenger_messages", r#""myschema"."messenger_messages""#] {
            let table = TableName::parse(raw).unwrap();

            assert_eq!(table.sql(), r#""myschema"."messenger_messages""#);
            assert_eq!(table.channel(), "myschema.messenger_messages");
        }
    }

    #[test]
    fn invalid_tables_are_refused() {
        for raw in ["", "a.b.c", "a..b", r#"evil"; DROP TABLE x; --"#] {
            assert!(TableName::parse(raw).is_err(), "{raw}");
        }
    }
}
