mod cron;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cron::{validate_tz_offset, CronSchedule};
use deadpool_redis::redis::{self, AsyncCommands};
use deadpool_redis::{Config, Pool, PoolConfig, Runtime};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction};
use napi_derive::napi;
use tokio::sync::{oneshot, watch, Mutex, Semaphore};
use uuid::Uuid;

const DEFAULT_PREFIX: &str = "ferroq";
const DEFAULT_ATTEMPTS: u32 = 3;
const DEFAULT_BACKOFF_MS: u32 = 5_000;
const DEFAULT_FAILED_TTL_SEC: u32 = 86_400;
const DEFAULT_LOCK_DURATION_MS: u32 = 30_000;
const DEFAULT_POLL_INTERVAL_MS: u32 = 250;
const DEFAULT_CONCURRENCY: u32 = 5;

// KEYS[1]=wait, KEYS[2]=delayed, KEYS[3]=jobHash
// ARGV[1]=id, ARGV[2]=name, ARGV[3]=dataJson, ARGV[4]=maxAttempts, ARGV[5]=backoffMs,
// ARGV[6]=removeOnComplete("1"|"0"), ARGV[7]=failedTtlSec, ARGV[8]=nowMs, ARGV[9]=delayMs
const ENQUEUE_LUA: &str = r#"
if redis.call('EXISTS', KEYS[3]) == 1 then
  return 0
end
redis.call('HSET', KEYS[3],
  'id', ARGV[1],
  'name', ARGV[2],
  'data', ARGV[3],
  'attemptsMade', '0',
  'maxAttempts', ARGV[4],
  'backoffMs', ARGV[5],
  'removeOnComplete', ARGV[6],
  'failedTtlSec', ARGV[7],
  'createdAt', ARGV[8]
)
local delay = tonumber(ARGV[9])
if delay > 0 then
  redis.call('ZADD', KEYS[2], tonumber(ARGV[8]) + delay, ARGV[1])
else
  redis.call('LPUSH', KEYS[1], ARGV[1])
end
return 1
"#;

// KEYS[1]=delayed, KEYS[2]=wait
// ARGV[1]=nowMs, ARGV[2]=limit
const PROMOTE_DELAYED_LUA: &str = r#"
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, tonumber(ARGV[2]))
for i = 1, #ids do
  redis.call('ZREM', KEYS[1], ids[i])
  redis.call('LPUSH', KEYS[2], ids[i])
end
return #ids
"#;

// KEYS[1]=active, KEYS[2]=wait, KEYS[3]=failed
// ARGV[1]=nowMs, ARGV[2]=jobKeyPrefix, ARGV[3]=limit
const RECOVER_STALLED_LUA: &str = r#"
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, tonumber(ARGV[3]))
local recovered = 0
for i = 1, #ids do
  local id = ids[i]
  local jobKey = ARGV[2] .. id
  redis.call('ZREM', KEYS[1], id)
  if redis.call('EXISTS', jobKey) == 1 then
    local made = tonumber(redis.call('HGET', jobKey, 'attemptsMade') or '0')
    local maxA = tonumber(redis.call('HGET', jobKey, 'maxAttempts') or '1')
    if made >= maxA then
      redis.call('HSET', jobKey, 'error', 'Job stalled and exceeded max attempts')
      redis.call('ZADD', KEYS[3], tonumber(ARGV[1]), id)
      local ttl = tonumber(redis.call('HGET', jobKey, 'failedTtlSec') or '86400')
      if ttl > 0 then redis.call('EXPIRE', jobKey, ttl) end
    else
      redis.call('LPUSH', KEYS[2], id)
    end
    recovered = recovered + 1
  end
end
return recovered
"#;

// KEYS[1]=wait, KEYS[2]=active
// ARGV[1]=nowMs, ARGV[2]=lockDurationMs, ARGV[3]=jobKeyPrefix
const CLAIM_JOB_LUA: &str = r#"
local id = redis.call('RPOP', KEYS[1])
if not id then
  return nil
end
local jobKey = ARGV[3] .. id
if redis.call('EXISTS', jobKey) == 0 then
  return nil
end
local attemptsMade = redis.call('HINCRBY', jobKey, 'attemptsMade', 1)
redis.call('ZADD', KEYS[2], tonumber(ARGV[1]) + tonumber(ARGV[2]), id)
local name = redis.call('HGET', jobKey, 'name') or ''
local data = redis.call('HGET', jobKey, 'data') or 'null'
local maxAttempts = redis.call('HGET', jobKey, 'maxAttempts') or '1'
return {id, name, data, tostring(attemptsMade), maxAttempts}
"#;

// KEYS[1]=active, KEYS[2]=completed, KEYS[3]=jobHash
// ARGV[1]=id, ARGV[2]=nowMs
const COMPLETE_JOB_LUA: &str = r#"
redis.call('ZREM', KEYS[1], ARGV[1])
local remove = redis.call('HGET', KEYS[3], 'removeOnComplete')
if remove == '1' then
  redis.call('DEL', KEYS[3])
else
  redis.call('ZADD', KEYS[2], tonumber(ARGV[2]), ARGV[1])
end
return 1
"#;

// KEYS[1]=active, KEYS[2]=delayed, KEYS[3]=failed, KEYS[4]=jobHash
// ARGV[1]=id, ARGV[2]=nowMs, ARGV[3]=errorMsg
const FAIL_JOB_LUA: &str = r#"
redis.call('ZREM', KEYS[1], ARGV[1])
if redis.call('EXISTS', KEYS[4]) == 0 then
  return 0
end
redis.call('HSET', KEYS[4], 'error', ARGV[3])
local made = tonumber(redis.call('HGET', KEYS[4], 'attemptsMade') or '1')
local maxA = tonumber(redis.call('HGET', KEYS[4], 'maxAttempts') or '1')
if made < maxA then
  local base = tonumber(redis.call('HGET', KEYS[4], 'backoffMs') or '5000')
  local delay = base * math.pow(2, made - 1)
  redis.call('ZADD', KEYS[2], tonumber(ARGV[2]) + delay, ARGV[1])
  return 1
else
  redis.call('ZADD', KEYS[3], tonumber(ARGV[2]), ARGV[1])
  local ttl = tonumber(redis.call('HGET', KEYS[4], 'failedTtlSec') or '86400')
  if ttl > 0 then
    redis.call('EXPIRE', KEYS[4], ttl)
  end
  return 2
end
"#;

// KEYS[1]=schedZset, KEYS[2]=wait, KEYS[3]=jobHash
// ARGV[1]=schedId, ARGV[2]=expectedScore, ARGV[3]=nextScore, ARGV[4]=newJobId,
// ARGV[5]=name, ARGV[6]=dataJson, ARGV[7]=maxAttempts, ARGV[8]=backoffMs, ARGV[9]=failedTtlSec, ARGV[10]=nowMs
const FIRE_SCHEDULE_LUA: &str = r#"
local cur = redis.call('ZSCORE', KEYS[1], ARGV[1])
if not cur or tonumber(cur) ~= tonumber(ARGV[2]) then
  return 0
end
redis.call('ZADD', KEYS[1], tonumber(ARGV[3]), ARGV[1])
redis.call('HSET', KEYS[3],
  'id', ARGV[4],
  'name', ARGV[5],
  'data', ARGV[6],
  'attemptsMade', '0',
  'maxAttempts', ARGV[7],
  'backoffMs', ARGV[8],
  'removeOnComplete', '1',
  'failedTtlSec', ARGV[9],
  'createdAt', ARGV[10]
)
redis.call('LPUSH', KEYS[2], ARGV[4])
return 1
"#;

// KEYS[1]=wait, KEYS[2]=delayed
// ARGV[1]=jobKeyPrefix
const DRAIN_LUA: &str = r#"
local waitIds = redis.call('LRANGE', KEYS[1], 0, -1)
for i = 1, #waitIds do
  redis.call('DEL', ARGV[1] .. waitIds[i])
end
local delayedIds = redis.call('ZRANGE', KEYS[2], 0, -1)
for i = 1, #delayedIds do
  redis.call('DEL', ARGV[1] .. delayedIds[i])
end
redis.call('DEL', KEYS[1], KEYS[2])
return #waitIds + #delayedIds
"#;

static ENQUEUE_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| redis::Script::new(ENQUEUE_LUA));
static PROMOTE_DELAYED_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(PROMOTE_DELAYED_LUA));
static RECOVER_STALLED_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(RECOVER_STALLED_LUA));
static CLAIM_JOB_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(CLAIM_JOB_LUA));
static COMPLETE_JOB_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(COMPLETE_JOB_LUA));
static FAIL_JOB_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(FAIL_JOB_LUA));
static FIRE_SCHEDULE_SCRIPT: LazyLock<redis::Script> =
    LazyLock::new(|| redis::Script::new(FIRE_SCHEDULE_LUA));
static DRAIN_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| redis::Script::new(DRAIN_LUA));

#[derive(Clone)]
struct QueueKeys {
    wait: String,
    delayed: String,
    active: String,
    completed: String,
    failed: String,
    sched: String,
    job_prefix: String,
    sched_prefix: String,
}

impl QueueKeys {
    fn new(prefix: &str, name: &str) -> Self {
        let base = format!("{prefix}:{name}");
        Self {
            wait: format!("{base}:wait"),
            delayed: format!("{base}:delayed"),
            active: format!("{base}:active"),
            completed: format!("{base}:completed"),
            failed: format!("{base}:failed"),
            sched: format!("{base}:sched"),
            job_prefix: format!("{base}:job:"),
            sched_prefix: format!("{base}:sched:"),
        }
    }

    fn job(&self, id: &str) -> String {
        format!("{}{id}", self.job_prefix)
    }

    fn sched_meta(&self, id: &str) -> String {
        format!("{}{id}", self.sched_prefix)
    }
}

#[inline]
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn create_pool(url: &str, max_size: usize) -> Result<Pool> {
    let mut cfg = Config::from_url(url);
    cfg.pool = Some(PoolConfig::new(max_size));
    cfg.create_pool(Some(Runtime::Tokio1))
        .map_err(|e| Error::from_reason(format!("Failed to create Redis pool: {e}")))
}

/// Compute the next fire timestamp (Unix ms) strictly after `afterMs` (defaults to `Date.now()`)
/// for a standard 5-field cron expression (`minute hour dom month dow`).
#[napi(catch_unwind)]
pub fn next_cron_timestamp(
    expr: String,
    after_ms: Option<i64>,
    tz_offset_minutes: Option<i32>,
) -> Result<i64> {
    let tz = tz_offset_minutes.unwrap_or(0);
    validate_tz_offset(tz).map_err(Error::from_reason)?;
    let parsed =
        CronSchedule::parse(&expr).map_err(|e| Error::from_reason(format!("Invalid cron: {e}")))?;
    let base = after_ms.unwrap_or_else(now_ms);
    parsed
        .next_after_ms(base, tz)
        .ok_or_else(|| Error::from_reason(format!("Cron '{expr}' has no upcoming fire time")))
}

#[napi(object)]
pub struct QueueOptions {
    /// Redis key prefix (default: `ferroq`).
    pub prefix: Option<String>,
    /// Max pooled Redis connections (default: 8).
    pub max_pool_size: Option<u32>,
    /// Default max attempts per job (default: 3).
    pub default_attempts: Option<u32>,
    /// Default exponential backoff base delay in ms (default: 5000).
    pub default_backoff_ms: Option<u32>,
    /// Default failed job TTL in seconds (default: 86400).
    pub default_failed_ttl_seconds: Option<u32>,
}

#[napi(object)]
pub struct EnqueueOptions {
    /// Optional deduplication job ID (if already exists, enqueue is a no-op).
    pub job_id: Option<String>,
    /// Delay before first attempt in milliseconds (default: 0).
    pub delay_ms: Option<i64>,
    /// Max total attempts including retries (default: queue default).
    pub attempts: Option<u32>,
    /// Exponential backoff base delay in milliseconds.
    pub backoff_ms: Option<u32>,
    /// Delete job hash immediately on success (default: true).
    pub remove_on_complete: Option<bool>,
    /// TTL in seconds for failed job metadata (default: 86400).
    pub failed_ttl_seconds: Option<u32>,
}

#[napi(object)]
pub struct BatchEnqueueItem {
    pub name: String,
    pub data: serde_json::Value,
    pub options: Option<EnqueueOptions>,
}

#[napi(object)]
pub struct ScheduleOptions {
    /// Repeat every N milliseconds (mutually exclusive with `cron`).
    pub every_ms: Option<i64>,
    /// Standard 5-field cron expression (mutually exclusive with `everyMs`).
    pub cron: Option<String>,
    /// Fixed UTC timezone offset in minutes for cron evaluation (e.g. `360` for UTC+6; default: 0).
    pub tz_offset_minutes: Option<i32>,
    pub attempts: Option<u32>,
    pub backoff_ms: Option<u32>,
}

#[napi(object)]
pub struct QueueCounts {
    pub waiting: i64,
    pub delayed: i64,
    pub active: i64,
    pub completed: i64,
    pub failed: i64,
}

#[napi(object)]
pub struct FailedJob {
    pub id: String,
    pub name: String,
    pub data: serde_json::Value,
    pub error: String,
    pub attempts_made: u32,
}

#[napi(object)]
pub struct QueueJob {
    pub id: String,
    pub name: String,
    pub data: serde_json::Value,
    pub attempts_made: u32,
    pub max_attempts: u32,
}

#[napi(object)]
pub struct WorkerOptions {
    /// Redis key prefix (must match Queue prefix; default: `ferroq`).
    pub prefix: Option<String>,
    /// Max concurrent jobs processed in parallel (default: 5).
    pub concurrency: Option<u32>,
    /// Visibility lock duration in ms before an unresponsive job is considered stalled (default: 30000).
    pub lock_duration_ms: Option<u32>,
    /// Poll interval in ms when the queue is idle (default: 250).
    pub poll_interval_ms: Option<u32>,
}

/// High-throughput Redis-backed job queue producer & inspector powered by Rust + Tokio.
#[napi]
pub struct Queue {
    pool: Pool,
    keys: QueueKeys,
    default_attempts: u32,
    default_backoff_ms: u32,
    default_failed_ttl_sec: u32,
}

#[napi]
impl Queue {
    #[napi(factory, catch_unwind)]
    pub fn connect(
        redis_url: String,
        queue_name: String,
        options: Option<QueueOptions>,
    ) -> Result<Self> {
        if queue_name.trim().is_empty() {
            return Err(Error::from_reason("queueName cannot be empty"));
        }
        let prefix = options
            .as_ref()
            .and_then(|o| o.prefix.as_deref())
            .unwrap_or(DEFAULT_PREFIX);
        if prefix.trim().is_empty() {
            return Err(Error::from_reason("prefix cannot be empty"));
        }
        let max_pool = options
            .as_ref()
            .and_then(|o| o.max_pool_size)
            .unwrap_or(8)
            .max(1) as usize;

        let pool = create_pool(&redis_url, max_pool)?;

        Ok(Self {
            pool,
            keys: QueueKeys::new(prefix, &queue_name),
            default_attempts: options
                .as_ref()
                .and_then(|o| o.default_attempts)
                .unwrap_or(DEFAULT_ATTEMPTS)
                .max(1),
            default_backoff_ms: options
                .as_ref()
                .and_then(|o| o.default_backoff_ms)
                .unwrap_or(DEFAULT_BACKOFF_MS),
            default_failed_ttl_sec: options
                .as_ref()
                .and_then(|o| o.default_failed_ttl_seconds)
                .unwrap_or(DEFAULT_FAILED_TTL_SEC),
        })
    }

    #[napi(catch_unwind)]
    pub async fn ping(&self) -> Result<String> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Redis PING failed: {e}")))
    }

    /// Enqueue a single job (immediate or delayed) atomically in Redis. Returns the job ID.
    #[napi(catch_unwind)]
    pub async fn enqueue(
        &self,
        name: String,
        data: serde_json::Value,
        options: Option<EnqueueOptions>,
    ) -> Result<String> {
        let id = options
            .as_ref()
            .and_then(|o| o.job_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let delay_ms = options
            .as_ref()
            .and_then(|o| o.delay_ms)
            .unwrap_or(0)
            .max(0);
        let attempts = options
            .as_ref()
            .and_then(|o| o.attempts)
            .unwrap_or(self.default_attempts)
            .max(1);
        let backoff_ms = options
            .as_ref()
            .and_then(|o| o.backoff_ms)
            .unwrap_or(self.default_backoff_ms);
        let remove_on_complete = if options
            .as_ref()
            .and_then(|o| o.remove_on_complete)
            .unwrap_or(true)
        {
            "1"
        } else {
            "0"
        };
        let failed_ttl = options
            .as_ref()
            .and_then(|o| o.failed_ttl_seconds)
            .unwrap_or(self.default_failed_ttl_sec);

        let data_json = serde_json::to_string(&data)
            .map_err(|e| Error::from_reason(format!("Failed to serialize job data: {e}")))?;

        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let _: i64 = ENQUEUE_SCRIPT
            .key(&self.keys.wait)
            .key(&self.keys.delayed)
            .key(self.keys.job(&id))
            .arg(&id)
            .arg(&name)
            .arg(&data_json)
            .arg(attempts)
            .arg(backoff_ms)
            .arg(remove_on_complete)
            .arg(failed_ttl)
            .arg(now_ms())
            .arg(delay_ms)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to enqueue job: {e}")))?;

        Ok(id)
    }

    /// Enqueue many jobs in a single Redis pipeline round-trip (with automatic NOSCRIPT recovery).
    #[napi(catch_unwind)]
    pub async fn enqueue_batch(&self, jobs: Vec<BatchEnqueueItem>) -> Result<Vec<String>> {
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let now = now_ms();
        let sha = ENQUEUE_SCRIPT.get_hash();
        let mut ids = Vec::with_capacity(jobs.len());
        let mut pipe = redis::pipe();

        for item in jobs {
            let opts = item.options.as_ref();
            let id = opts
                .and_then(|o| o.job_id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let delay_ms = opts.and_then(|o| o.delay_ms).unwrap_or(0).max(0);
            let attempts = opts
                .and_then(|o| o.attempts)
                .unwrap_or(self.default_attempts)
                .max(1);
            let backoff_ms = opts
                .and_then(|o| o.backoff_ms)
                .unwrap_or(self.default_backoff_ms);
            let remove_on_complete = if opts.and_then(|o| o.remove_on_complete).unwrap_or(true) {
                "1"
            } else {
                "0"
            };
            let failed_ttl = opts
                .and_then(|o| o.failed_ttl_seconds)
                .unwrap_or(self.default_failed_ttl_sec);
            let data_json = serde_json::to_string(&item.data)
                .map_err(|e| Error::from_reason(format!("Failed to serialize job data: {e}")))?;

            pipe.cmd("EVALSHA")
                .arg(sha)
                .arg(3)
                .arg(&self.keys.wait)
                .arg(&self.keys.delayed)
                .arg(self.keys.job(&id))
                .arg(&id)
                .arg(&item.name)
                .arg(&data_json)
                .arg(attempts)
                .arg(backoff_ms)
                .arg(remove_on_complete)
                .arg(failed_ttl)
                .arg(now)
                .arg(delay_ms);
            ids.push(id);
        }

        let res: std::result::Result<Vec<i64>, redis::RedisError> =
            pipe.query_async(&mut conn).await;
        match res {
            Ok(_) => Ok(ids),
            Err(err) if err.code() == Some("NOSCRIPT") => {
                ENQUEUE_SCRIPT.load_async(&mut conn).await.map_err(|e| {
                    Error::from_reason(format!("Failed to load enqueue script: {e}"))
                })?;
                let _: Vec<i64> = pipe
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| Error::from_reason(format!("Failed to enqueue batch: {e}")))?;
                Ok(ids)
            }
            Err(err) => Err(Error::from_reason(format!(
                "Failed to enqueue batch: {err}"
            ))),
        }
    }

    /// Register or update a repeatable job schedule (fixed `everyMs` interval or 5-field `cron`).
    #[napi(catch_unwind)]
    pub async fn upsert_schedule(
        &self,
        schedule_id: String,
        name: String,
        data: serde_json::Value,
        options: ScheduleOptions,
    ) -> Result<()> {
        if schedule_id.trim().is_empty() {
            return Err(Error::from_reason("scheduleId cannot be empty"));
        }
        let now = now_ms();
        let tz_offset = options.tz_offset_minutes.unwrap_or(0);
        validate_tz_offset(tz_offset).map_err(Error::from_reason)?;

        let (every_ms_str, cron_str, next_fire_ms) = match (options.every_ms, options.cron) {
            (Some(every), None) => {
                if every < 100 {
                    return Err(Error::from_reason("everyMs must be >= 100"));
                }
                (every.to_string(), String::new(), now + every)
            }
            (None, Some(expr)) => {
                let parsed = CronSchedule::parse(&expr)
                    .map_err(|e| Error::from_reason(format!("Invalid cron schedule: {e}")))?;
                let next = parsed.next_after_ms(now, tz_offset).ok_or_else(|| {
                    Error::from_reason(format!("Cron '{expr}' has no upcoming fire time"))
                })?;
                (String::new(), expr, next)
            }
            _ => {
                return Err(Error::from_reason(
                    "ScheduleOptions must set exactly one of everyMs or cron",
                ))
            }
        };

        let data_json = serde_json::to_string(&data)
            .map_err(|e| Error::from_reason(format!("Failed to serialize schedule data: {e}")))?;
        let attempts = options.attempts.unwrap_or(self.default_attempts).max(1);
        let backoff_ms = options.backoff_ms.unwrap_or(self.default_backoff_ms);

        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let meta_key = self.keys.sched_meta(&schedule_id);
        let tz_str = tz_offset.to_string();
        let attempts_str = attempts.to_string();
        let backoff_str = backoff_ms.to_string();
        let ttl_str = self.default_failed_ttl_sec.to_string();

        let mut pipe = redis::pipe();
        pipe.hset_multiple(
            &meta_key,
            &[
                ("name", name.as_str()),
                ("data", data_json.as_str()),
                ("everyMs", every_ms_str.as_str()),
                ("cron", cron_str.as_str()),
                ("tzOffsetMin", tz_str.as_str()),
                ("maxAttempts", attempts_str.as_str()),
                ("backoffMs", backoff_str.as_str()),
                ("failedTtlSec", ttl_str.as_str()),
            ],
        )
        .zadd(&self.keys.sched, &schedule_id, next_fire_ms);

        let _: () = pipe
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to upsert schedule: {e}")))?;

        Ok(())
    }

    #[napi(catch_unwind)]
    pub async fn remove_schedule(&self, schedule_id: String) -> Result<bool> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        let (removed, _): (i64, i64) = redis::pipe()
            .zrem(&self.keys.sched, &schedule_id)
            .del(self.keys.sched_meta(&schedule_id))
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to remove schedule: {e}")))?;
        Ok(removed > 0)
    }

    #[napi(catch_unwind)]
    pub async fn get_counts(&self) -> Result<QueueCounts> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        let (waiting, delayed, active, completed, failed): (i64, i64, i64, i64, i64) =
            redis::pipe()
                .llen(&self.keys.wait)
                .zcard(&self.keys.delayed)
                .zcard(&self.keys.active)
                .zcard(&self.keys.completed)
                .zcard(&self.keys.failed)
                .query_async(&mut conn)
                .await
                .map_err(|e| Error::from_reason(format!("Failed to get queue counts: {e}")))?;

        Ok(QueueCounts {
            waiting,
            delayed,
            active,
            completed,
            failed,
        })
    }

    #[napi(catch_unwind)]
    pub async fn get_failed(&self, limit: Option<u32>) -> Result<Vec<FailedJob>> {
        let count = limit.unwrap_or(50).min(500) as isize;
        if count <= 0 {
            return Ok(Vec::new());
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        let ids: Vec<String> = conn
            .zrevrange(&self.keys.failed, 0, count - 1)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to list failed jobs: {e}")))?;

        if ids.is_empty() {
            return Ok(Vec::new());
        }

        // Fetch all failed job hashes in a single Redis pipeline round-trip.
        let mut pipe = redis::pipe();
        for id in &ids {
            pipe.hgetall(self.keys.job(id));
        }
        let hashes: Vec<HashMap<String, String>> = pipe
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to fetch failed job details: {e}")))?;

        let mut out = Vec::with_capacity(ids.len());
        for (id, map) in ids.into_iter().zip(hashes) {
            if map.is_empty() {
                continue;
            }
            let data = map
                .get("data")
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(serde_json::Value::Null);
            let attempts_made = map
                .get("attemptsMade")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            out.push(FailedJob {
                id,
                name: map.get("name").cloned().unwrap_or_default(),
                data,
                error: map.get("error").cloned().unwrap_or_default(),
                attempts_made,
            });
        }
        Ok(out)
    }

    /// Re-queue a failed job by ID (resets `attemptsMade` to 0).
    #[napi(catch_unwind)]
    pub async fn retry_failed(&self, job_id: String) -> Result<bool> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        let job_key = self.keys.job(&job_id);
        let exists: bool = conn
            .exists(&job_key)
            .await
            .map_err(|e| Error::from_reason(format!("Redis error: {e}")))?;
        if !exists {
            return Ok(false);
        }
        let mut pipe = redis::pipe();
        pipe.zrem(&self.keys.failed, &job_id)
            .persist(&job_key)
            .hset(&job_key, "attemptsMade", "0")
            .hdel(&job_key, "error")
            .lpush(&self.keys.wait, &job_id);
        let _: () = pipe
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to retry job '{job_id}': {e}")))?;
        Ok(true)
    }

    /// Remove all waiting and delayed jobs (and their job hashes) from the queue.
    #[napi(catch_unwind)]
    pub async fn drain(&self) -> Result<i64> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        let removed: i64 = DRAIN_SCRIPT
            .key(&self.keys.wait)
            .key(&self.keys.delayed)
            .arg(&self.keys.job_prefix)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Failed to drain queue: {e}")))?;
        Ok(removed)
    }

    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}

async fn process_due_schedules(pool: &Pool, keys: &QueueKeys) {
    let Ok(mut conn) = pool.get().await else {
        return;
    };
    let now = now_ms();
    let due: Vec<(String, f64)> = match redis::cmd("ZRANGEBYSCORE")
        .arg(&keys.sched)
        .arg("-inf")
        .arg(now)
        .arg("WITHSCORES")
        .arg("LIMIT")
        .arg(0)
        .arg(20)
        .query_async(&mut conn)
        .await
    {
        Ok(v) => v,
        Err(_) => return,
    };

    for (sched_id, score) in due {
        let meta: HashMap<String, String> = match conn
            .hgetall::<_, HashMap<String, String>>(keys.sched_meta(&sched_id))
            .await
        {
            Ok(m) if !m.is_empty() => m,
            _ => continue,
        };
        let next_ms = if let Some(every_s) = meta.get("everyMs").filter(|s| !s.is_empty()) {
            match every_s.parse::<i64>() {
                Ok(every) if every >= 100 => now + every,
                _ => continue,
            }
        } else if let Some(expr) = meta.get("cron").filter(|s| !s.is_empty()) {
            let tz = meta
                .get("tzOffsetMin")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            match CronSchedule::parse(expr)
                .ok()
                .and_then(|c| c.next_after_ms(now, tz))
            {
                Some(n) => n,
                None => continue,
            }
        } else {
            continue;
        };

        let new_id = Uuid::new_v4().to_string();
        let name = meta.get("name").map(String::as_str).unwrap_or("");
        let data = meta.get("data").map(String::as_str).unwrap_or("null");
        let max_attempts = meta.get("maxAttempts").map(String::as_str).unwrap_or("3");
        let backoff_ms = meta.get("backoffMs").map(String::as_str).unwrap_or("5000");
        let failed_ttl = meta
            .get("failedTtlSec")
            .map(String::as_str)
            .unwrap_or("86400");

        let _: std::result::Result<i64, _> = FIRE_SCHEDULE_SCRIPT
            .key(&keys.sched)
            .key(&keys.wait)
            .key(keys.job(&new_id))
            .arg(&sched_id)
            .arg(score.round() as i64)
            .arg(next_ms)
            .arg(&new_id)
            .arg(name)
            .arg(data)
            .arg(max_attempts)
            .arg(backoff_ms)
            .arg(failed_ttl)
            .arg(now)
            .invoke_async(&mut conn)
            .await;
    }
}

/// Multi-threaded Tokio job worker that runs polling, delayed-job promotion, cron scheduling,
/// automatic lock renewal, stall recovery, and exponential backoff retries off Node's event loop.
#[napi]
pub struct QueueWorker {
    shutdown_tx: watch::Sender<bool>,
    handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pool: Pool,
}

impl Drop for QueueWorker {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

#[napi]
impl QueueWorker {
    /// Start consuming jobs from `queueName`. `processor` may be sync or async (return a Promise).
    #[napi(factory, catch_unwind)]
    pub fn start(
        env: Env,
        redis_url: String,
        queue_name: String,
        #[napi(ts_arg_type = "(job: QueueJob) => Promise<unknown> | unknown")]
        processor: JsFunction,
        options: Option<WorkerOptions>,
    ) -> Result<Self> {
        if queue_name.trim().is_empty() {
            return Err(Error::from_reason("queueName cannot be empty"));
        }

        let prefix = options
            .as_ref()
            .and_then(|o| o.prefix.as_deref())
            .unwrap_or(DEFAULT_PREFIX);
        if prefix.trim().is_empty() {
            return Err(Error::from_reason("prefix cannot be empty"));
        }
        let concurrency = options
            .as_ref()
            .and_then(|o| o.concurrency)
            .unwrap_or(DEFAULT_CONCURRENCY)
            .clamp(1, 512) as usize;
        let lock_duration_ms = options
            .as_ref()
            .and_then(|o| o.lock_duration_ms)
            .unwrap_or(DEFAULT_LOCK_DURATION_MS)
            .max(1_000);
        let poll_interval_ms = options
            .as_ref()
            .and_then(|o| o.poll_interval_ms)
            .unwrap_or(DEFAULT_POLL_INTERVAL_MS)
            .max(20);

        // Wrap user processor in an async function so:
        // 1. Synchronous throws become rejected Promises instead of triggering TSFN Fatal errors.
        // 2. Any non-undefined return values (sync or async) are cleanly discarded.
        let wrapper_factory: JsFunction = env
            .run_script("((fn) => async (job) => { await fn(job); })")
            .map_err(|e| Error::from_reason(format!("Failed to wrap processor: {e}")))?;
        let wrapped: JsFunction = wrapper_factory.call(None, &[processor])?.try_into()?;

        let tsfn: ThreadsafeFunction<QueueJob, ErrorStrategy::Fatal> =
            wrapped.create_threadsafe_function(0, |ctx| Ok(vec![ctx.value]))?;
        let tsfn = Arc::new(tsfn);

        let pool = create_pool(&redis_url, (concurrency + 4).min(64))?;
        let keys = Arc::new(QueueKeys::new(prefix, &queue_name));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let worker_pool = pool.clone();
        let worker_keys = keys.clone();

        let handle = napi::bindgen_prelude::spawn(async move {
            let semaphore = Arc::new(Semaphore::new(concurrency));
            let mut last_maintenance = 0i64;
            let renew_interval_ms = u64::from((lock_duration_ms / 2).max(500));

            loop {
                if *shutdown_rx.borrow() {
                    break;
                }

                let now = now_ms();
                if now - last_maintenance >= 1_000 {
                    last_maintenance = now;
                    if let Ok(mut conn) = worker_pool.get().await {
                        let _: std::result::Result<i64, _> = PROMOTE_DELAYED_SCRIPT
                            .key(&worker_keys.delayed)
                            .key(&worker_keys.wait)
                            .arg(now)
                            .arg(100)
                            .invoke_async(&mut conn)
                            .await;
                        let _: std::result::Result<i64, _> = RECOVER_STALLED_SCRIPT
                            .key(&worker_keys.active)
                            .key(&worker_keys.wait)
                            .key(&worker_keys.failed)
                            .arg(now)
                            .arg(&worker_keys.job_prefix)
                            .arg(50)
                            .invoke_async(&mut conn)
                            .await;
                    }
                    process_due_schedules(&worker_pool, &worker_keys).await;
                }

                // Wait for a concurrency slot or shutdown.
                let permit = tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    p = semaphore.clone().acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => break,
                    }
                };

                if *shutdown_rx.borrow() {
                    drop(permit);
                    break;
                }

                let claimed: Option<Vec<String>> = match worker_pool.get().await {
                    Ok(mut conn) => CLAIM_JOB_SCRIPT
                        .key(&worker_keys.wait)
                        .key(&worker_keys.active)
                        .arg(now_ms())
                        .arg(lock_duration_ms)
                        .arg(&worker_keys.job_prefix)
                        .invoke_async(&mut conn)
                        .await
                        .ok()
                        .flatten(),
                    Err(_) => None,
                };

                let Some(fields) = claimed else {
                    drop(permit);
                    tokio::select! {
                        _ = shutdown_rx.changed() => break,
                        _ = tokio::time::sleep(Duration::from_millis(u64::from(poll_interval_ms))) => {}
                    }
                    continue;
                };

                if fields.len() < 5 {
                    drop(permit);
                    continue;
                }

                let job_id = fields[0].clone();
                let job_name = fields[1].clone();
                let job_data = serde_json::from_str(&fields[2]).unwrap_or(serde_json::Value::Null);
                let attempts_made = fields[3].parse::<u32>().unwrap_or(1);
                let max_attempts = fields[4].parse::<u32>().unwrap_or(1);

                let job = QueueJob {
                    id: job_id.clone(),
                    name: job_name,
                    data: job_data,
                    attempts_made,
                    max_attempts,
                };

                let task_pool = worker_pool.clone();
                let task_keys = worker_keys.clone();
                let task_tsfn = tsfn.clone();

                tokio::spawn(async move {
                    let _permit = permit;

                    // Spawn periodic lock-renewal heartbeat while the JS handler executes so
                    // long-running jobs are never falsely marked stalled.
                    let (stop_renew_tx, mut stop_renew_rx) = oneshot::channel::<()>();
                    let renew_pool = task_pool.clone();
                    let renew_active_key = task_keys.active.clone();
                    let renew_job_id = job_id.clone();
                    let renew_handle = tokio::spawn(async move {
                        let mut interval =
                            tokio::time::interval(Duration::from_millis(renew_interval_ms));
                        interval.tick().await; // skip immediate first tick
                        loop {
                            tokio::select! {
                                _ = &mut stop_renew_rx => break,
                                _ = interval.tick() => {
                                    if let Ok(mut conn) = renew_pool.get().await {
                                        let new_expiry = now_ms() + i64::from(lock_duration_ms);
                                        let _: std::result::Result<i64, _> = redis::cmd("ZADD")
                                            .arg(&renew_active_key)
                                            .arg("XX")
                                            .arg(new_expiry)
                                            .arg(&renew_job_id)
                                            .query_async(&mut conn)
                                            .await;
                                    }
                                }
                            }
                        }
                    });

                    let outcome: std::result::Result<(), String> =
                        match task_tsfn.call_async::<Promise<()>>(job).await {
                            Ok(promise) => promise.await.map_err(|e| e.reason),
                            Err(e) => Err(e.reason),
                        };

                    let _ = stop_renew_tx.send(());
                    let _ = renew_handle.await;

                    if let Ok(mut conn) = task_pool.get().await {
                        match outcome {
                            Ok(()) => {
                                let _: std::result::Result<i64, _> = COMPLETE_JOB_SCRIPT
                                    .key(&task_keys.active)
                                    .key(&task_keys.completed)
                                    .key(task_keys.job(&job_id))
                                    .arg(&job_id)
                                    .arg(now_ms())
                                    .invoke_async(&mut conn)
                                    .await;
                            }
                            Err(err_msg) => {
                                let _: std::result::Result<i64, _> = FAIL_JOB_SCRIPT
                                    .key(&task_keys.active)
                                    .key(&task_keys.delayed)
                                    .key(&task_keys.failed)
                                    .key(task_keys.job(&job_id))
                                    .arg(&job_id)
                                    .arg(now_ms())
                                    .arg(&err_msg)
                                    .invoke_async(&mut conn)
                                    .await;
                            }
                        }
                    }
                });
            }

            // Wait for all in-flight jobs to finish before dropping `tsfn` and exiting.
            let _ = semaphore.acquire_many(concurrency as u32).await;
        });

        Ok(Self {
            shutdown_tx,
            handle: Mutex::new(Some(handle)),
            pool,
        })
    }

    /// Gracefully stop claiming new jobs, wait for active jobs to finish, and close the Redis pool.
    #[napi(catch_unwind)]
    pub async fn close(&self) -> Result<()> {
        let _ = self.shutdown_tx.send(true);
        let handle = { self.handle.lock().await.take() };
        if let Some(handle) = handle {
            let _ = handle.await;
        }
        self.pool.close();
        Ok(())
    }
}
