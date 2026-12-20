//! Laravel's Redis queue: a list of jobs, a sorted set of reserved ones and one of delayed ones,
//! changed with the same Lua scripts as Laravel's `RedisQueue`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redis::Script;
use redis::aio::{ConnectionManager, MultiplexedConnection};
use tokio::sync::Mutex;

use super::failed::FailedJobs;
use super::payload;
use super::{Driver, LaravelConfig};
use crate::error::{Context, Service, connect_within};
use crate::inspect::{Inspect, Peeked, Stats};
use crate::{Delivery, Envelope, Error, Result, Transport};

// Laravel's LuaScripts, unchanged.
const PUSH: &str = r"
redis.call('rpush', KEYS[1], ARGV[1])
redis.call('rpush', KEYS[2], 1)";

const POP: &str = r"
local job = redis.call('lpop', KEYS[1])
local reserved = false
if(job ~= false) then
    reserved = cjson.decode(job)
    reserved['attempts'] = reserved['attempts'] + 1
    reserved = cjson.encode(reserved)
    redis.call('zadd', KEYS[2], ARGV[1], reserved)
    redis.call('lpop', KEYS[3])
end
return {job, reserved}";

const RELEASE: &str = r"
redis.call('zrem', KEYS[2], ARGV[1])
redis.call('zadd', KEYS[1], ARGV[2], ARGV[1])
return true";

const MIGRATE_EXPIRED: &str = r"
local val = redis.call('zrangebyscore', KEYS[1], '-inf', ARGV[1], 'limit', 0, ARGV[2])
if(next(val) ~= nil) then
    redis.call('zremrangebyrank', KEYS[1], 0, #val - 1)
    for i = 1, #val, 100 do
        redis.call('rpush', KEYS[2], unpack(val, i, math.min(i+99, #val)))
        for j = i, math.min(i+99, #val) do
            redis.call('rpush', KEYS[3], 1)
        end
    end
end
return val";

/// Identifies a reserved job: its payload in the reserved set, as Laravel's `RedisJob` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaravelRedisReceipt {
    pub reserved: String,
}

pub struct LaravelRedisTransport {
    /// Waits on the notify list (BLPOP), away from the other commands.
    reader: Mutex<MultiplexedConnection>,
    writer: ConnectionManager,
    keys: Keys,
    retry_after: Duration,
    failed: FailedJobs,
    scripts: Scripts,
}

impl std::fmt::Debug for LaravelRedisTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaravelRedisTransport")
            .field("queue", &self.keys.queue)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Keys {
    queue: String,
    reserved: String,
    delayed: String,
    notify: String,
}

struct Scripts {
    push: Script,
    pop: Script,
    release: Script,
    migrate: Script,
}

impl LaravelRedisTransport {
    /// Connects to the Redis queue of `config`, whose driver must be Redis.
    pub async fn connect(config: &LaravelConfig) -> Result<Self> {
        let Driver::Redis { url, prefix } = &config.driver else {
            return Err(Error::Config("this Laravel configuration is not a Redis queue".into()));
        };
        let client = redis::Client::open(url.as_str())
            .map_err(|error| Error::Config(format!("invalid Redis URL {}: {error}", crate::redact(url))))?;
        let reader = connect_within(Service::Redis, url, client.get_multiplexed_async_connection()).await?;
        let writer = connect_within(Service::Redis, url, client.get_connection_manager()).await?;
        let queue = format!("{prefix}queues:{}", config.queue);

        Ok(Self {
            reader: Mutex::new(reader),
            writer,
            keys: Keys {
                reserved: format!("{queue}:reserved"),
                delayed: format!("{queue}:delayed"),
                notify: format!("{queue}:notify"),
                queue,
            },
            retry_after: config.retry_after,
            failed: FailedJobs::connect(config).await?,
            scripts: Scripts {
                push: Script::new(PUSH),
                pop: Script::new(POP),
                release: Script::new(RELEASE),
                migrate: Script::new(MIGRATE_EXPIRED),
            },
        })
    }

    /// Adds a job, as `dispatch()` on a Redis queue does.
    pub async fn send(&self, envelope: &Envelope) -> Result<()> {
        let payload = payload::from_envelope(envelope, now(), true).map_err(Error::Config)?;
        let _: () = self
            .scripts
            .push
            .key(&self.keys.queue)
            .key(&self.keys.notify)
            .arg(payload)
            .invoke_async(&mut self.writer.clone())
            .await
            .context(Service::Redis, || format!("push a job onto {}", self.keys.queue))?;
        Ok(())
    }

    /// Moves due delayed jobs, and jobs reserved by a worker that died, back to the queue.
    async fn migrate(&self) -> Result<()> {
        let mut writer = self.writer.clone();
        let now = now();
        // Delayed jobs that are due, and reservations past retry_after (scored with their end).
        for from in [&self.keys.delayed, &self.keys.reserved] {
            let _: Vec<String> = self
                .scripts
                .migrate
                .key(from)
                .key(&self.keys.queue)
                .key(&self.keys.notify)
                .arg(now)
                .arg(100)
                .invoke_async(&mut writer)
                .await?;
        }
        Ok(())
    }

    async fn receive_raw(&self) -> Result<Delivery<LaravelRedisReceipt>> {
        loop {
            self.migrate().await?;

            let reserve_until = now() + self.retry_after.as_secs();
            let (job, reserved): (Option<String>, Option<String>) = self
                .scripts
                .pop
                .key(&self.keys.queue)
                .key(&self.keys.reserved)
                .key(&self.keys.notify)
                .arg(reserve_until)
                .invoke_async(&mut self.writer.clone())
                .await?;

            let (Some(_job), Some(reserved)) = (job, reserved) else {
                // Nothing yet: wait for a push notification, at most a second (delayed jobs).
                let _: Option<(String, String)> = redis::cmd("BLPOP")
                    .arg(&self.keys.notify)
                    .arg(1)
                    .query_async(&mut *self.reader.lock().await)
                    .await?;
                continue;
            };

            let attempts = serde_json::from_str::<serde_json::Value>(&reserved)
                .ok()
                .and_then(|payload| payload["attempts"].as_u64())
                .unwrap_or(1);
            match payload::envelope(&reserved, attempts) {
                Ok(envelope) => {
                    return Ok(Delivery {
                        envelope,
                        receipt: LaravelRedisReceipt { reserved },
                    });
                }
                Err(reason) => {
                    tracing::error!(
                        queue = self.keys.queue,
                        "a Laravel job cannot be handled in Rust: {reason}"
                    );
                    self.fail(&reserved, &reason).await?;
                }
            }
        }
    }

    async fn fail(&self, reserved: &str, reason: &str) -> Result<()> {
        let _: u64 = redis::cmd("ZREM")
            .arg(&self.keys.reserved)
            .arg(reserved)
            .query_async(&mut self.writer.clone())
            .await?;
        self.failed.record(reserved, reason).await
    }
}

impl Transport for LaravelRedisTransport {
    type Receipt = LaravelRedisReceipt;

    async fn receive(&self) -> Result<Delivery<LaravelRedisReceipt>> {
        self.receive_raw().await.context(Service::Redis, || {
            format!("take a job from the Laravel queue {}", self.keys.queue)
        })
    }

    async fn ack(&self, receipt: LaravelRedisReceipt) -> Result<()> {
        let _: u64 = redis::cmd("ZREM")
            .arg(&self.keys.reserved)
            .arg(&receipt.reserved)
            .query_async(&mut self.writer.clone())
            .await
            .context(Service::Redis, || {
                format!("delete a handled job from {}", self.keys.reserved)
            })?;
        Ok(())
    }

    async fn retry(&self, receipt: LaravelRedisReceipt, _envelope: Envelope, delay: Duration) -> Result<()> {
        // As Laravel's release(): the reserved payload, attempts counted, goes to the delayed set.
        let _: bool = self
            .scripts
            .release
            .key(&self.keys.delayed)
            .key(&self.keys.reserved)
            .arg(&receipt.reserved)
            .arg(now() + delay.as_secs())
            .invoke_async(&mut self.writer.clone())
            .await
            .context(Service::Redis, || format!("release a job to {}", self.keys.delayed))?;
        Ok(())
    }

    async fn reject(&self, receipt: LaravelRedisReceipt, reason: &str) -> Result<()> {
        self.fail(&receipt.reserved, reason)
            .await
            .context(Service::Redis, || format!("fail a job of {}", self.keys.queue))
    }
}

impl Inspect for LaravelRedisTransport {
    async fn stats(&self) -> Result<Stats> {
        let mut writer = self.writer.clone();
        let (ready, delayed, reserved): (u64, u64, u64) = redis::pipe()
            .cmd("LLEN")
            .arg(&self.keys.queue)
            .cmd("ZCARD")
            .arg(&self.keys.delayed)
            .cmd("ZCARD")
            .arg(&self.keys.reserved)
            .query_async(&mut writer)
            .await
            .context(Service::Redis, || format!("count the jobs of {}", self.keys.queue))?;
        Ok(Stats {
            ready: Some(ready),
            delayed: Some(delayed),
            in_progress: Some(reserved),
        })
    }

    async fn peek(&self, limit: usize) -> Result<Vec<Peeked>> {
        let mut writer = self.writer.clone();
        let last = isize::try_from(limit).unwrap_or(isize::MAX).saturating_sub(1);
        let mut found = Vec::new();
        let ready: Vec<String> = redis::cmd("LRANGE")
            .arg(&self.keys.queue)
            .arg(0)
            .arg(last)
            .query_async(&mut writer)
            .await
            .context(Service::Redis, || format!("read the jobs of {}", self.keys.queue))?;
        let delayed: Vec<(String, u64)> = redis::cmd("ZRANGE")
            .arg(&self.keys.delayed)
            .arg(0)
            .arg(last)
            .arg("WITHSCORES")
            .query_async(&mut writer)
            .await
            .context(Service::Redis, || format!("read the jobs of {}", self.keys.delayed))?;

        let jobs = ready.into_iter().map(|job| (job, "ready".to_owned())).chain(
            delayed
                .into_iter()
                .map(|(job, at)| (job, format!("delayed until {at} (Unix time)"))),
        );
        for (job, state) in jobs.take(limit) {
            let attempts = serde_json::from_str::<serde_json::Value>(&job)
                .ok()
                .and_then(|payload| payload["attempts"].as_u64())
                .unwrap_or(0);
            let (id, envelope) = match payload::envelope(&job, attempts + 1) {
                Ok(envelope) => (
                    envelope.header(payload::UUID_HEADER).unwrap_or("?").to_owned(),
                    envelope,
                ),
                Err(reason) => (
                    "?".to_owned(),
                    Envelope::new(
                        format!("not readable in Rust: {reason}"),
                        std::collections::HashMap::default(),
                    ),
                ),
            };
            found.push(Peeked { id, envelope, state });
        }
        Ok(found)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
