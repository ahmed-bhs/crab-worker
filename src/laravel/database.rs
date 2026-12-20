//! Laravel's database queue: rows of the `jobs` table, on PostgreSQL, MySQL or MariaDB, taken
//! and released as Laravel's `DatabaseQueue` does.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::{AnyPool, Row};

use super::failed::FailedJobs;
use super::failed::sql::{self, Dialect};
use super::payload;
use super::{Driver, LaravelConfig};
use crate::error::{Context, Service};
use crate::inspect::{Inspect, Peeked, Stats};
use crate::{Delivery, Envelope, Error, Result, Transport};

/// A reserved row: its id, payload and attempts (this one included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaravelDatabaseReceipt {
    pub id: i64,
    pub payload: String,
    pub attempts: i64,
}

pub struct LaravelDatabaseTransport {
    pool: AnyPool,
    service: Service,
    table: String,
    queue: String,
    retry_after: Duration,
    /// How long to wait when the queue is empty, as `queue:work --sleep`.
    sleep: Duration,
    failed: FailedJobs,
    sql: Sql,
}

impl std::fmt::Debug for LaravelDatabaseTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaravelDatabaseTransport")
            .field("table", &self.table)
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

struct Sql {
    claim: String,
    reserve: String,
    delete: String,
    insert: String,
    stats: String,
    peek: String,
}

impl LaravelDatabaseTransport {
    /// Connects to the database queue of `config`, whose driver must be the database.
    pub async fn connect(config: &LaravelConfig) -> Result<Self> {
        let Driver::Database { url, table } = &config.driver else {
            return Err(Error::Config(
                "this Laravel configuration is not a database queue".into(),
            ));
        };
        let dialect = Dialect::of(url);
        let t = sql::table(table)?;
        let attempts = dialect.bigint("attempts");
        let id = dialect.bigint("id");
        let q = |text: &str| dialect.numbered(text);

        let sql = Sql {
            // Laravel's getNextAvailableJob(), with the lock it uses on recent databases.
            claim: q(&format!(
                "SELECT {id} AS id, payload, {attempts} AS attempts FROM {t} \
                 WHERE queue = ? AND ((reserved_at IS NULL AND available_at <= ?) OR reserved_at <= ?) \
                 ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED"
            )),
            reserve: q(&format!(
                "UPDATE {t} SET reserved_at = ?, attempts = attempts + 1 WHERE id = ?"
            )),
            delete: q(&format!("DELETE FROM {t} WHERE id = ?")),
            insert: q(&format!(
                "INSERT INTO {t} (queue, payload, attempts, reserved_at, available_at, created_at) \
                 VALUES (?, ?, ?, NULL, ?, ?)"
            )),
            stats: q(&format!(
                "SELECT \
                   {ready} AS ready_jobs, {delayed} AS delayed_jobs, {reserved} AS reserved_jobs FROM {t} WHERE queue = ?",
                ready = dialect
                    .bigint("COALESCE(SUM(CASE WHEN reserved_at IS NULL AND available_at <= ? THEN 1 ELSE 0 END), 0)"),
                delayed = dialect
                    .bigint("COALESCE(SUM(CASE WHEN reserved_at IS NULL AND available_at > ? THEN 1 ELSE 0 END), 0)"),
                reserved = dialect.bigint("COALESCE(SUM(CASE WHEN reserved_at IS NOT NULL THEN 1 ELSE 0 END), 0)"),
            )),
            peek: q(&format!(
                "SELECT {id} AS id, payload, {attempts} AS attempts, {available} AS available_at, \
                   {reserved} AS is_reserved FROM {t} WHERE queue = ? ORDER BY id LIMIT ?",
                available = dialect.bigint("available_at"),
                reserved = dialect.bigint("CASE WHEN reserved_at IS NULL THEN 0 ELSE 1 END"),
            )),
        };

        Ok(Self {
            pool: sql::pool(url).await?,
            service: dialect.service(),
            table: t,
            queue: config.queue.clone(),
            retry_after: config.retry_after,
            sleep: Duration::from_secs(1),
            failed: FailedJobs::connect(config).await?,
            sql,
        })
    }

    /// Adds a job, as `dispatch()` on a database queue does.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        let payload = payload::from_envelope(envelope, now().unsigned_abs(), false).map_err(Error::Config)?;
        self.insert(&self.pool, &payload, 0, now())
            .await
            .context(self.service, || format!("insert a job into {}", self.table))
    }

    async fn insert(
        &self,
        executor: impl sqlx::Executor<'_, Database = sqlx::Any>,
        payload: &str,
        attempts: i64,
        available_at: i64,
    ) -> Result<()> {
        sqlx::query(&self.sql.insert)
            .bind(&self.queue)
            .bind(payload)
            .bind(attempts)
            .bind(available_at)
            .bind(now())
            .execute(executor)
            .await?;
        Ok(())
    }

    /// Reserves the next available row, as Laravel's `pop()`, in one transaction.
    async fn claim(&self) -> Result<Option<LaravelDatabaseReceipt>> {
        let now = now();
        let retry_after = i64::try_from(self.retry_after.as_secs()).unwrap_or(i64::MAX);
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(&self.sql.claim)
            .bind(&self.queue)
            .bind(now)
            .bind(now - retry_after)
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(row) = row else {
            transaction.commit().await?;
            return Ok(None);
        };
        let receipt = LaravelDatabaseReceipt {
            id: row.try_get("id")?,
            payload: sql::text(&row, "payload")?,
            attempts: row.try_get::<i64, _>("attempts")? + 1,
        };
        sqlx::query(&self.sql.reserve)
            .bind(now)
            .bind(receipt.id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Some(receipt))
    }

    async fn receive_raw(&self) -> Result<Delivery<LaravelDatabaseReceipt>> {
        loop {
            let Some(receipt) = self.claim().await? else {
                tokio::time::sleep(self.sleep).await;
                continue;
            };
            match payload::envelope(&receipt.payload, u64::try_from(receipt.attempts).unwrap_or(1)) {
                Ok(envelope) => return Ok(Delivery { envelope, receipt }),
                Err(reason) => {
                    tracing::error!(
                        id = receipt.id,
                        table = self.table,
                        "a Laravel job cannot be handled in Rust: {reason}"
                    );
                    self.fail(&receipt, &reason).await?;
                }
            }
        }
    }

    async fn delete(&self, id: i64) -> Result<()> {
        sqlx::query(&self.sql.delete).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    async fn fail(&self, receipt: &LaravelDatabaseReceipt, reason: &str) -> Result<()> {
        self.delete(receipt.id).await?;
        self.failed.record(&receipt.payload, reason).await
    }
}

impl Transport for LaravelDatabaseTransport {
    type Receipt = LaravelDatabaseReceipt;

    async fn receive(&self) -> Result<Delivery<LaravelDatabaseReceipt>> {
        self.receive_raw().await.context(self.service, || {
            format!("take a job from {} (queue \"{}\")", self.table, self.queue)
        })
    }

    async fn ack(&self, receipt: LaravelDatabaseReceipt) -> Result<()> {
        let id = receipt.id;
        self.delete(id)
            .await
            .context(self.service, || format!("delete handled job {id} from {}", self.table))
    }

    async fn retry(&self, receipt: LaravelDatabaseReceipt, _envelope: Envelope, delay: Duration) -> Result<()> {
        // As Laravel's release(): the row goes, a new one comes with the attempts so far.
        let id = receipt.id;
        let available_at = now() + i64::try_from(delay.as_secs()).unwrap_or(i64::MAX / 2);
        async {
            // Both or none: a connection lost in between must not lose the job.
            let mut transaction = self.pool.begin().await?;
            let deleted = sqlx::query(&self.sql.delete)
                .bind(id)
                .execute(&mut *transaction)
                .await?;
            // No row: already released, by a first try whose answer was lost.
            if deleted.rows_affected() > 0 {
                self.insert(&mut *transaction, &receipt.payload, receipt.attempts, available_at)
                    .await?;
            }
            transaction.commit().await?;
            Ok::<_, Error>(())
        }
        .await
        .context(self.service, || {
            format!("release job {id} of {} for a retry", self.table)
        })
    }

    async fn reject(&self, receipt: LaravelDatabaseReceipt, reason: &str) -> Result<()> {
        let id = receipt.id;
        self.fail(&receipt, reason)
            .await
            .context(self.service, || format!("fail job {id} of {}", self.table))
    }
}

impl Inspect for LaravelDatabaseTransport {
    async fn stats(&self) -> Result<Stats> {
        let now = now();
        let row = sqlx::query(&self.sql.stats)
            .bind(now)
            .bind(now)
            .bind(&self.queue)
            .fetch_one(&self.pool)
            .await
            .context(self.service, || format!("count the jobs of {}", self.table))?;
        let count = |column: &str| row.try_get::<i64, _>(column).ok().and_then(|n| u64::try_from(n).ok());
        Ok(Stats {
            ready: count("ready_jobs"),
            delayed: count("delayed_jobs"),
            in_progress: count("reserved_jobs"),
        })
    }

    async fn peek(&self, limit: usize) -> Result<Vec<Peeked>> {
        let rows = sqlx::query(&self.sql.peek)
            .bind(&self.queue)
            .bind(i64::try_from(limit).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .context(self.service, || format!("read the jobs of {}", self.table))?;
        let now = now();
        let mut found = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.try_get("id")?;
            let raw = sql::text(&row, "payload")?;
            let attempts: i64 = row.try_get("attempts")?;
            let available_at: i64 = row.try_get("available_at")?;
            let state = if row.try_get::<i64, _>("is_reserved")? == 1 {
                "in progress".to_owned()
            } else if available_at > now {
                format!("delayed until {available_at} (Unix time)")
            } else {
                "ready".to_owned()
            };
            let envelope = payload::envelope(&raw, u64::try_from(attempts + 1).unwrap_or(1)).unwrap_or_else(|reason| {
                Envelope::new(
                    format!("not readable in Rust: {reason}"),
                    std::collections::HashMap::default(),
                )
            });
            found.push(Peeked {
                id: id.to_string(),
                envelope,
                state,
            });
        }
        Ok(found)
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
}
