mod cron;
mod error;
mod scripts;
mod shared;
mod worker;

use std::collections::HashMap;

use cron::{CronSchedule, Zone};
use deadpool_redis::redis::{self, AsyncCommands, Value as RedisValue};
use deadpool_redis::{Connection, Pool};
use ferro_core::{Json, Outcome};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use uuid::Uuid;

use crate::error::{param, pool_error, redis_error, QueueResult};
use crate::shared::{
    check_queue_name, create_pool, now_ms, prefix_or_default, QueueKeys, DEFAULT_ATTEMPTS,
    DEFAULT_BACKOFF_MS, DEFAULT_FAILED_TTL_SEC, DEFAULT_MAX_POOL_SIZE, MAX_PRIORITY,
    MIN_SCHEDULE_EVERY_MS,
};
pub use crate::worker::{QueueEvent, QueueJob, QueueWorker, WorkerOptions};

/// Jobs deleted per `drain` script call, so one call never blocks Redis for long.
const DRAIN_CHUNK: u32 = 1_000;

/// Compute the next fire timestamp (Unix ms) strictly after `afterMs` (defaults to `Date.now()`)
/// for a standard 5-field cron expression (`minute hour dom month dow`). Evaluate it in UTC, a
/// fixed offset (`tzOffsetMinutes`) or an IANA zone (`timezone`, DST-aware; a wall-clock time that
/// does not exist on a DST-gap day is skipped, one that happens twice fires once).
#[napi(catch_unwind)]
pub fn next_cron_timestamp(
    expr: String,
    after_ms: Option<i64>,
    tz_offset_minutes: Option<i32>,
    timezone: Option<String>,
) -> Result<i64> {
    let zone = Zone::parse(timezone.as_deref(), tz_offset_minutes).map_err(Error::from_reason)?;
    let parsed =
        CronSchedule::parse(&expr).map_err(|e| Error::from_reason(format!("Invalid cron: {e}")))?;
    let base = after_ms.unwrap_or_else(now_ms);
    parsed
        .next_after_ms(base, zone)
        .ok_or_else(|| Error::from_reason(format!("Cron '{expr}' has no upcoming fire time")))
}

#[napi(object)]
pub struct QueueOptions {
    /// Redis key prefix (default: `ferroq`). Keys are `{prefix:queue}:...`.
    pub prefix: Option<String>,
    /// Max pooled Redis connections (default: 8; values below 1 are raised to 1).
    pub max_pool_size: Option<u32>,
    /// Default max attempts per job (default: 3; at least 1).
    pub default_attempts: Option<u32>,
    /// Default exponential backoff base delay in ms (default: 5000).
    pub default_backoff_ms: Option<u32>,
    /// Default failed job TTL in seconds (default: 86400; 0 keeps them until trimmed).
    pub default_failed_ttl_seconds: Option<u32>,
    /// Give up opening a Redis connection after this many ms (default: 10000; 0 disables).
    pub connect_timeout_ms: Option<u32>,
    /// Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables).
    pub pool_timeout_ms: Option<u32>,
}

#[napi(object)]
pub struct EnqueueOptions {
    /// Deduplication job ID: if a job with this id exists in any state, nothing is enqueued.
    pub job_id: Option<String>,
    /// Delay before first attempt in milliseconds (default: 0; negative values are treated as 0).
    pub delay_ms: Option<i64>,
    /// Max total attempts including retries (default: queue default; at least 1).
    pub attempts: Option<u32>,
    /// Exponential backoff base delay in milliseconds.
    pub backoff_ms: Option<u32>,
    /// Delete the job hash on success (default: true). With `true`, finished jobs never show up in
    /// `getCounts().completed`; set `false` to keep them (bounded by the worker's `keepCompleted`).
    pub remove_on_complete: Option<bool>,
    /// TTL in seconds for failed job metadata (default: queue default).
    pub failed_ttl_seconds: Option<u32>,
    /// 1 (most urgent) to 100. Prioritized jobs are claimed before ordinary ones, lowest number
    /// first, FIFO within a level. Omit for ordinary FIFO jobs.
    pub priority: Option<u32>,
}

#[napi(object)]
pub struct BatchEnqueueItem {
    pub name: String,
    #[napi(ts_type = "any")]
    pub data: Json,
    pub options: Option<EnqueueOptions>,
}

#[napi(object)]
pub struct EnqueueResult {
    pub id: String,
    /// `false` when a job with this id already existed and nothing was enqueued.
    pub created: bool,
}

#[napi(object)]
pub struct BatchEnqueueResult {
    pub id: String,
    pub created: bool,
    /// Set when this item failed (invalid input or a Redis error); the other items are unaffected.
    pub error: Option<String>,
}

#[napi(object)]
pub struct ScheduleOptions {
    /// Repeat every N milliseconds (>= 100; mutually exclusive with `cron`).
    pub every_ms: Option<i64>,
    /// Standard 5-field cron expression (mutually exclusive with `everyMs`).
    pub cron: Option<String>,
    /// Fixed UTC offset in minutes for cron evaluation (e.g. `360` for UTC+6; default: 0).
    pub tz_offset_minutes: Option<i32>,
    /// IANA zone for cron evaluation (e.g. `"Asia/Dhaka"`, DST-aware). Not combinable with
    /// `tzOffsetMinutes`.
    pub timezone: Option<String>,
    pub attempts: Option<u32>,
    pub backoff_ms: Option<u32>,
}

#[napi(object)]
pub struct QueueCounts {
    /// Ordinary plus prioritized jobs waiting to be claimed.
    pub waiting: i64,
    pub delayed: i64,
    pub active: i64,
    /// Only jobs enqueued with `removeOnComplete: false` are kept here.
    pub completed: i64,
    pub failed: i64,
    pub paused: bool,
}

#[napi(object)]
pub struct FailedJob {
    pub id: String,
    pub name: String,
    #[napi(ts_type = "any")]
    pub data: serde_json::Value,
    pub error: String,
    pub attempts_made: u32,
}

#[napi(object)]
pub struct JobInfo {
    pub id: String,
    pub name: String,
    #[napi(ts_type = "any")]
    pub data: serde_json::Value,
    /// `waiting` | `delayed` | `active` | `completed` | `failed`
    pub state: String,
    pub attempts_made: u32,
    pub max_attempts: u32,
    /// 0 for ordinary jobs, otherwise 1..=100.
    pub priority: u32,
    #[napi(ts_type = "any")]
    pub progress: Option<serde_json::Value>,
    pub error: Option<String>,
    /// Unix ms.
    pub created_at: i64,
    /// Unix ms, for completed and failed jobs.
    pub finished_at: Option<i64>,
}

struct EnqueueSpec {
    id: String,
    name: String,
    data_json: String,
    attempts: u32,
    backoff_ms: u32,
    remove_on_complete: &'static str,
    failed_ttl: u32,
    delay_ms: i64,
    priority: u32,
}

/// High-throughput Redis-backed job queue producer & inspector powered by Rust + Tokio.
///
/// Failed calls reject with an `Error` whose `.code` is the Redis error code or a `QUEUE_*` code
/// (`QUEUE_PARAM`, `QUEUE_TIMEOUT`, `QUEUE_POOL_TIMEOUT`, `QUEUE_JOB_ACTIVE`, ...).
#[napi]
pub struct Queue {
    pool: Pool,
    keys: QueueKeys,
    default_attempts: u32,
    default_backoff_ms: u32,
    default_failed_ttl_sec: u32,
}

impl Queue {
    async fn conn(&self) -> QueueResult<Connection> {
        self.pool.get().await.map_err(pool_error)
    }

    fn spec(
        &self,
        name: String,
        data: &Json,
        options: Option<&EnqueueOptions>,
    ) -> QueueResult<EnqueueSpec> {
        let priority = options.and_then(|o| o.priority).unwrap_or(0);
        if priority > MAX_PRIORITY {
            return Err(param(format!(
                "priority must be between 1 (most urgent) and {MAX_PRIORITY}, got {priority}"
            )));
        }
        let data_json = serde_json::to_string(&data.0)
            .map_err(|e| param(format!("Failed to serialize job data: {e}")))?;
        Ok(EnqueueSpec {
            id: options
                .and_then(|o| o.job_id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            name,
            data_json,
            attempts: options
                .and_then(|o| o.attempts)
                .unwrap_or(self.default_attempts)
                .max(1),
            backoff_ms: options
                .and_then(|o| o.backoff_ms)
                .unwrap_or(self.default_backoff_ms),
            remove_on_complete: if options.and_then(|o| o.remove_on_complete).unwrap_or(true) {
                "1"
            } else {
                "0"
            },
            failed_ttl: options
                .and_then(|o| o.failed_ttl_seconds)
                .unwrap_or(self.default_failed_ttl_sec),
            delay_ms: options.and_then(|o| o.delay_ms).unwrap_or(0).max(0),
            priority,
        })
    }

    async fn enqueue_one(&self, spec: EnqueueSpec) -> QueueResult<EnqueueResult> {
        let mut conn = self.conn().await?;
        let created: i64 = scripts::enqueue()
            .key(&self.keys.wait)
            .key(&self.keys.delayed)
            .key(self.keys.job(&spec.id))
            .key(&self.keys.prio)
            .key(&self.keys.seq)
            .arg(&spec.id)
            .arg(&spec.name)
            .arg(&spec.data_json)
            .arg(spec.attempts)
            .arg(spec.backoff_ms)
            .arg(spec.remove_on_complete)
            .arg(spec.failed_ttl)
            .arg(now_ms())
            .arg(spec.delay_ms)
            .arg(spec.priority)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| redis_error("Failed to enqueue job", &e))?;
        Ok(EnqueueResult {
            id: spec.id,
            created: created == 1,
        })
    }

    /// One pipeline round trip; each item succeeds or fails on its own.
    async fn enqueue_many(
        &self,
        items: Vec<BatchEnqueueItem>,
    ) -> QueueResult<Vec<BatchEnqueueResult>> {
        let mut results: Vec<Option<BatchEnqueueResult>> = Vec::with_capacity(items.len());
        let mut specs: Vec<(usize, EnqueueSpec)> = Vec::new();
        for (idx, item) in items.into_iter().enumerate() {
            match self.spec(item.name, &item.data, item.options.as_ref()) {
                Ok(spec) => {
                    results.push(None);
                    specs.push((idx, spec));
                }
                Err(e) => results.push(Some(BatchEnqueueResult {
                    id: String::new(),
                    created: false,
                    error: Some(e.message),
                })),
            }
        }
        if !specs.is_empty() {
            let mut conn = self.conn().await?;
            let now = now_ms();
            let sha = scripts::enqueue().get_hash();
            let build = |specs: &[(usize, EnqueueSpec)]| {
                let mut pipe = redis::pipe();
                pipe.ignore_errors();
                for (_, s) in specs {
                    pipe.cmd("EVALSHA")
                        .arg(sha)
                        .arg(5)
                        .arg(&self.keys.wait)
                        .arg(&self.keys.delayed)
                        .arg(self.keys.job(&s.id))
                        .arg(&self.keys.prio)
                        .arg(&self.keys.seq)
                        .arg(&s.id)
                        .arg(&s.name)
                        .arg(&s.data_json)
                        .arg(s.attempts)
                        .arg(s.backoff_ms)
                        .arg(s.remove_on_complete)
                        .arg(s.failed_ttl)
                        .arg(now)
                        .arg(s.delay_ms)
                        .arg(s.priority);
                }
                pipe
            };
            let run = |pipe: redis::Pipeline| async move {
                let mut conn = self.conn().await?;
                pipe.query_async::<Vec<RedisValue>>(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to enqueue batch", &e))
            };
            let mut values = run(build(&specs)).await?;
            let missing_script = values
                .iter()
                .any(|v| matches!(v, RedisValue::ServerError(e) if e.code() == "NOSCRIPT"));
            if missing_script {
                // Cold Redis (or SCRIPT FLUSH): load once and replay; enqueue is idempotent per id.
                scripts::enqueue()
                    .load_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to load enqueue script", &e))?;
                values = run(build(&specs)).await?;
            }
            for ((idx, spec), value) in specs.into_iter().zip(values) {
                results[idx] = Some(match value {
                    RedisValue::Int(n) => BatchEnqueueResult {
                        id: spec.id,
                        created: n == 1,
                        error: None,
                    },
                    RedisValue::ServerError(e) => BatchEnqueueResult {
                        id: spec.id,
                        created: false,
                        error: Some(format!("{} {}", e.code(), e.details().unwrap_or(""))),
                    },
                    other => BatchEnqueueResult {
                        id: spec.id,
                        created: false,
                        error: Some(format!("Unexpected Redis reply: {other:?}")),
                    },
                });
            }
        }
        Ok(results.into_iter().flatten().collect())
    }
}

macro_rules! run {
    ($self:ident, $conn:ident => $body:expr) => {{
        let result: QueueResult<_> = async {
            let mut $conn = $self.conn().await?;
            $body
        }
        .await;
        Ok(Outcome::from(result))
    }};
}

#[napi]
impl Queue {
    #[napi(factory, catch_unwind)]
    pub fn connect(
        redis_url: String,
        queue_name: String,
        options: Option<QueueOptions>,
    ) -> Result<Self> {
        let name = check_queue_name(&queue_name)?;
        let opts = options.as_ref();
        let prefix = prefix_or_default(opts.and_then(|o| o.prefix.as_deref()))?;
        let pool = create_pool(
            &redis_url,
            opts.and_then(|o| o.max_pool_size)
                .unwrap_or(DEFAULT_MAX_POOL_SIZE) as usize,
            opts.and_then(|o| o.connect_timeout_ms),
            opts.and_then(|o| o.pool_timeout_ms),
        )?;
        Ok(Self {
            pool,
            keys: QueueKeys::new(prefix, name),
            default_attempts: opts
                .and_then(|o| o.default_attempts)
                .unwrap_or(DEFAULT_ATTEMPTS)
                .max(1),
            default_backoff_ms: opts
                .and_then(|o| o.default_backoff_ms)
                .unwrap_or(DEFAULT_BACKOFF_MS),
            default_failed_ttl_sec: opts
                .and_then(|o| o.default_failed_ttl_seconds)
                .unwrap_or(DEFAULT_FAILED_TTL_SEC),
        })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<string>")]
    pub async fn ping(&self) -> Result<Outcome<String>> {
        run!(self, conn => redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .map_err(|e| redis_error("Redis PING failed", &e)))
    }

    /// Enqueue a single job atomically and return its id. A duplicate `jobId` is ignored and the
    /// same id is returned; use `enqueueJob` to learn whether the job was actually created.
    #[napi(catch_unwind, ts_return_type = "Promise<string>")]
    pub async fn enqueue(
        &self,
        name: String,
        #[napi(ts_arg_type = "any")] data: Json,
        options: Option<EnqueueOptions>,
    ) -> Result<Outcome<String>> {
        let result = async {
            let spec = self.spec(name, &data, options.as_ref())?;
            Ok(self.enqueue_one(spec).await?.id)
        }
        .await;
        Ok(Outcome::from(result))
    }

    /// Like `enqueue`, but returns `{ id, created }` (`created: false` for a duplicate `jobId`).
    #[napi(catch_unwind, ts_return_type = "Promise<EnqueueResult>")]
    pub async fn enqueue_job(
        &self,
        name: String,
        #[napi(ts_arg_type = "any")] data: Json,
        options: Option<EnqueueOptions>,
    ) -> Result<Outcome<EnqueueResult>> {
        let result = async {
            let spec = self.spec(name, &data, options.as_ref())?;
            self.enqueue_one(spec).await
        }
        .await;
        Ok(Outcome::from(result))
    }

    /// Enqueue many jobs in one Redis round trip and return their ids (duplicates keep their id).
    /// Rejects if any item failed; use `enqueueBatchJobs` for per-item results.
    #[napi(catch_unwind, ts_return_type = "Promise<string[]>")]
    pub async fn enqueue_batch(&self, jobs: Vec<BatchEnqueueItem>) -> Result<Outcome<Vec<String>>> {
        let result = async {
            let results = self.enqueue_many(jobs).await?;
            if let Some((idx, failed)) = results.iter().enumerate().find(|(_, r)| r.error.is_some())
            {
                return Err(param(format!(
                    "Failed to enqueue batch item {idx}: {}",
                    failed.error.clone().unwrap_or_default()
                )));
            }
            Ok(results.into_iter().map(|r| r.id).collect())
        }
        .await;
        Ok(Outcome::from(result))
    }

    /// Enqueue many jobs in one Redis round trip and report each item (`created`, or `error` for
    /// the items that failed) so a partial failure doesn't hide which jobs made it in.
    #[napi(catch_unwind, ts_return_type = "Promise<Array<BatchEnqueueResult>>")]
    pub async fn enqueue_batch_jobs(
        &self,
        jobs: Vec<BatchEnqueueItem>,
    ) -> Result<Outcome<Vec<BatchEnqueueResult>>> {
        Ok(Outcome::from(self.enqueue_many(jobs).await))
    }

    /// Register or update a repeatable job schedule (fixed `everyMs` interval or 5-field `cron`).
    /// Re-registering with the same schedule keeps the pending fire time; changing the interval,
    /// cron expression or zone reschedules it.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn upsert_schedule(
        &self,
        schedule_id: String,
        name: String,
        #[napi(ts_arg_type = "any")] data: Json,
        options: ScheduleOptions,
    ) -> Result<Outcome<()>> {
        let result = async {
            if schedule_id.trim().is_empty() {
                return Err(param("scheduleId cannot be empty"));
            }
            let now = now_ms();
            let zone = Zone::parse(options.timezone.as_deref(), options.tz_offset_minutes)
                .map_err(param)?;
            let (every, cron, next_fire) = match (options.every_ms, options.cron) {
                (Some(every), None) => {
                    if every < MIN_SCHEDULE_EVERY_MS {
                        return Err(param(format!("everyMs must be >= {MIN_SCHEDULE_EVERY_MS}")));
                    }
                    (every.to_string(), String::new(), now + every)
                }
                (None, Some(expr)) => {
                    let parsed = CronSchedule::parse(&expr)
                        .map_err(|e| param(format!("Invalid cron schedule: {e}")))?;
                    let next = parsed
                        .next_after_ms(now, zone)
                        .ok_or_else(|| param(format!("Cron '{expr}' has no upcoming fire time")))?;
                    (String::new(), expr, next)
                }
                _ => {
                    return Err(param(
                        "ScheduleOptions must set exactly one of everyMs or cron",
                    ))
                }
            };
            let data_json = serde_json::to_string(&data.0)
                .map_err(|e| param(format!("Failed to serialize schedule data: {e}")))?;
            let (tz_offset, timezone) = match zone {
                Zone::Fixed(offset) => (offset.to_string(), String::new()),
                Zone::Iana(_) => (String::new(), options.timezone.clone().unwrap_or_default()),
            };
            let mut conn = self.conn().await?;
            let _: i64 = scripts::upsert_schedule()
                .key(&self.keys.sched)
                .key(self.keys.sched_meta(&schedule_id))
                .arg(&schedule_id)
                .arg(&name)
                .arg(&data_json)
                .arg(&every)
                .arg(&cron)
                .arg(&tz_offset)
                .arg(&timezone)
                .arg(options.attempts.unwrap_or(self.default_attempts).max(1))
                .arg(options.backoff_ms.unwrap_or(self.default_backoff_ms))
                .arg(self.default_failed_ttl_sec)
                .arg(next_fire)
                .invoke_async(&mut conn)
                .await
                .map_err(|e| redis_error("Failed to upsert schedule", &e))?;
            Ok(())
        }
        .await;
        Ok(Outcome::from(result))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn remove_schedule(&self, schedule_id: String) -> Result<Outcome<bool>> {
        run!(self, conn => {
            let (removed, _): (i64, i64) = redis::pipe()
                .zrem(&self.keys.sched, &schedule_id)
                .del(self.keys.sched_meta(&schedule_id))
                .query_async(&mut conn)
                .await
                .map_err(|e| redis_error("Failed to remove schedule", &e))?;
            Ok(removed > 0)
        })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<QueueCounts>")]
    pub async fn get_counts(&self) -> Result<Outcome<QueueCounts>> {
        run!(self, conn => {
            let (waiting, prioritized, delayed, active, completed, failed, paused): (i64, i64, i64, i64, i64, i64, bool) =
                redis::pipe()
                    .llen(&self.keys.wait)
                    .zcard(&self.keys.prio)
                    .zcard(&self.keys.delayed)
                    .zcard(&self.keys.active)
                    .zcard(&self.keys.completed)
                    .zcard(&self.keys.failed)
                    .exists(&self.keys.paused)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to get queue counts", &e))?;
            Ok(QueueCounts { waiting: waiting + prioritized, delayed, active, completed, failed, paused })
        })
    }

    /// The most recently failed jobs (newest first; `limit` defaults to 50 and is capped at 500).
    #[napi(catch_unwind, ts_return_type = "Promise<Array<FailedJob>>")]
    pub async fn get_failed(&self, limit: Option<u32>) -> Result<Outcome<Vec<FailedJob>>> {
        let count = limit.unwrap_or(50).min(500) as isize;
        if count <= 0 {
            return Ok(Outcome::Ok(Vec::new()));
        }
        run!(self, conn => {
            let ids: Vec<String> = conn
                .zrevrange(&self.keys.failed, 0, count - 1)
                .await
                .map_err(|e| redis_error("Failed to list failed jobs", &e))?;
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let mut pipe = redis::pipe();
            for id in &ids {
                pipe.hgetall(self.keys.job(id));
            }
            let hashes: Vec<HashMap<String, String>> = pipe
                .query_async(&mut conn)
                .await
                .map_err(|e| redis_error("Failed to fetch failed job details", &e))?;
            Ok(ids
                .into_iter()
                .zip(hashes)
                .filter(|(_, map)| !map.is_empty())
                .map(|(id, map)| FailedJob {
                    id,
                    name: map.get("name").cloned().unwrap_or_default(),
                    data: parse_json(map.get("data")).unwrap_or(serde_json::Value::Null),
                    error: map.get("error").cloned().unwrap_or_default(),
                    attempts_made: map.get("attemptsMade").and_then(|s| s.parse().ok()).unwrap_or(0),
                })
                .collect())
        })
    }

    /// One job's current state, or `null` if it doesn't exist (removed, expired or never created).
    #[napi(catch_unwind, ts_return_type = "Promise<JobInfo | null>")]
    pub async fn get_job(&self, job_id: String) -> Result<Outcome<Option<JobInfo>>> {
        run!(self, conn => {
            let map: HashMap<String, String> = conn
                .hgetall(self.keys.job(&job_id))
                .await
                .map_err(|e| redis_error("Failed to read job", &e))?;
            if map.is_empty() {
                return Ok(None);
            }
            let number = |k: &str| map.get(k).and_then(|s| s.parse::<i64>().ok());
            Ok(Some(JobInfo {
                id: job_id,
                name: map.get("name").cloned().unwrap_or_default(),
                data: parse_json(map.get("data")).unwrap_or(serde_json::Value::Null),
                state: map.get("state").cloned().unwrap_or_else(|| "waiting".to_owned()),
                attempts_made: number("attemptsMade").unwrap_or(0) as u32,
                max_attempts: number("maxAttempts").unwrap_or(1) as u32,
                priority: number("priority").unwrap_or(0) as u32,
                progress: parse_json(map.get("progress")),
                error: map.get("error").cloned(),
                created_at: number("createdAt").unwrap_or(0),
                finished_at: number("finishedAt"),
            }))
        })
    }

    /// Re-queue a failed job by ID (resets `attemptsMade` to 0). Atomic: concurrent retries of the
    /// same job re-queue it once. Returns `false` if the job isn't in the failed set.
    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn retry_failed(&self, job_id: String) -> Result<Outcome<bool>> {
        run!(self, conn => {
            let requeued: i64 = scripts::retry_failed()
                .key(&self.keys.failed)
                .key(&self.keys.wait)
                .key(&self.keys.prio)
                .key(self.keys.job(&job_id))
                .arg(&job_id)
                .invoke_async(&mut conn)
                .await
                .map_err(|e| redis_error(&format!("Failed to retry job '{job_id}'"), &e))?;
            Ok(requeued == 1)
        })
    }

    /// Remove a job in any state except `active`. Returns `false` if it doesn't exist and rejects
    /// with `QUEUE_JOB_ACTIVE` while a worker is running it.
    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn remove(&self, job_id: String) -> Result<Outcome<bool>> {
        run!(self, conn => {
            let status: i64 = scripts::remove_job()
                .key(&self.keys.wait)
                .key(&self.keys.prio)
                .key(&self.keys.delayed)
                .key(&self.keys.active)
                .key(&self.keys.completed)
                .key(&self.keys.failed)
                .key(self.keys.job(&job_id))
                .arg(&job_id)
                .invoke_async(&mut conn)
                .await
                .map_err(|e| redis_error(&format!("Failed to remove job '{job_id}'"), &e))?;
            if status == -1 {
                return Err(ferro_core::CodedError::new(
                    "QUEUE_JOB_ACTIVE",
                    format!("Job '{job_id}' is being processed and cannot be removed"),
                ));
            }
            Ok(status == 1)
        })
    }

    /// Stop workers from claiming new jobs (running jobs finish). Enqueueing still works.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn pause(&self) -> Result<Outcome<()>> {
        run!(self, conn => conn
            .set::<_, _, ()>(&self.keys.paused, "1")
            .await
            .map_err(|e| redis_error("Failed to pause queue", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn resume(&self) -> Result<Outcome<()>> {
        run!(self, conn => conn
            .del::<_, ()>(&self.keys.paused)
            .await
            .map_err(|e| redis_error("Failed to resume queue", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn is_paused(&self) -> Result<Outcome<bool>> {
        run!(self, conn => conn
            .exists::<_, bool>(&self.keys.paused)
            .await
            .map_err(|e| redis_error("Failed to read pause state", &e)))
    }

    /// Remove all waiting, prioritized and delayed jobs (and their job hashes), in chunks so Redis
    /// is never blocked for long. Returns how many were removed; active, completed and failed
    /// jobs are left alone.
    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn drain(&self) -> Result<Outcome<i64>> {
        run!(self, conn => {
            let mut total = 0i64;
            loop {
                let removed: i64 = scripts::drain()
                    .key(&self.keys.wait)
                    .key(&self.keys.delayed)
                    .key(&self.keys.prio)
                    .arg(&self.keys.job_prefix)
                    .arg(DRAIN_CHUNK)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to drain queue", &e))?;
                if removed == 0 {
                    break;
                }
                total += removed;
            }
            Ok(total)
        })
    }

    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}

fn parse_json(raw: Option<&String>) -> Option<serde_json::Value> {
    raw.filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str(s).ok())
}
