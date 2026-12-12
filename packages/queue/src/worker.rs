//! `QueueWorker`: claims jobs, runs the JS processor, and keeps the queue healthy.
//!
//! Two independent Tokio tasks run per worker: the *claim loop* (bounded by `concurrency`) and the
//! *maintenance loop* (promote delayed jobs, recover stalled ones, fire schedules, trim history).
//! Maintenance never waits for a free concurrency slot, so a fully busy worker still recovers
//! stalled jobs and fires schedules on time.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use deadpool_redis::redis::{self, AsyncCommands};
use deadpool_redis::Pool;
use ferro_core::{js_to_json, CodedError, JsonOptions, Outcome};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{
    ErrorStrategy, ThreadSafeCallContext, ThreadsafeFunction, ThreadsafeFunctionCallMode,
};
use napi::{JsFunction, JsUnknown};
use napi_derive::napi;
use tokio::sync::{oneshot, watch, Mutex, Semaphore};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::cron::{CronSchedule, Zone};
use crate::error::{pool_error, redis_error, QueueResult};
use crate::scripts;
use crate::shared::{
    check_queue_name, create_pool, now_ms, prefix_or_default, QueueKeys, MIN_SCHEDULE_EVERY_MS,
};

const DEFAULT_CONCURRENCY: u32 = 5;
const DEFAULT_LOCK_DURATION_MS: u32 = 30_000;
const DEFAULT_POLL_INTERVAL_MS: u32 = 250;
const DEFAULT_MAINTENANCE_INTERVAL_MS: u32 = 1_000;
const DEFAULT_CLOSE_TIMEOUT_MS: u32 = 30_000;
const DEFAULT_KEEP: u32 = 1_000;
const DEFAULT_MAX_BACKOFF_MS: u32 = 3_600_000;
const DEFAULT_BACKOFF_JITTER: f64 = 0.2;
/// Schedules fired per maintenance pass (per batch; batches repeat until none are due).
const SCHEDULE_BATCH: usize = 20;
const MAX_SCHEDULE_BATCHES: usize = 25;
/// How far a schedule with an unusable definition is pushed forward so it can't block the rest.
const BROKEN_SCHEDULE_DELAY_MS: i64 = 60_000;
/// The same error is reported at most this often.
const REPORT_THROTTLE: Duration = Duration::from_secs(5);
const MAX_ERROR_BACKOFF_MS: u64 = 5_000;

#[napi(object)]
pub struct QueueJob {
    pub id: String,
    pub name: String,
    #[napi(ts_type = "any")]
    pub data: serde_json::Value,
    /// Attempt number of this run, starting at 1.
    pub attempts_made: u32,
    pub max_attempts: u32,
    /// Last value passed to `job.updateProgress()` (from an earlier attempt), if any.
    #[napi(ts_type = "any")]
    pub progress: Option<serde_json::Value>,
}

#[napi(object)]
pub struct QueueEvent {
    /// `completed` | `failed` (an attempt failed; see `willRetry`) | `stalled` (lock expired, job
    /// recovered) | `lockLost` (this worker finished a job it no longer owned; result discarded).
    #[napi(
        js_name = "type",
        ts_type = "'completed' | 'failed' | 'stalled' | 'lockLost'"
    )]
    pub event_type: String,
    pub job_id: String,
    pub name: Option<String>,
    pub error: Option<String>,
    pub attempts_made: Option<u32>,
    /// For `failed` / `stalled`: whether the job will run again.
    pub will_retry: Option<bool>,
    /// For `completed` / `failed`: how long the processor ran.
    pub duration_ms: Option<i64>,
}

#[napi(object)]
pub struct WorkerLimiter {
    /// At most this many jobs are claimed per `durationMs` across all workers of the queue.
    pub max: u32,
    pub duration_ms: u32,
}

#[napi(object)]
pub struct WorkerOptions {
    /// Redis key prefix (must match the Queue's; default: `ferroq`).
    pub prefix: Option<String>,
    /// Max jobs processed in parallel (default: 5; clamped to 1..=512).
    pub concurrency: Option<u32>,
    /// How long a claimed job stays locked without a heartbeat before it counts as stalled
    /// (default: 30000; values below 1000 are raised to 1000). Locks are renewed automatically.
    pub lock_duration_ms: Option<u32>,
    /// Poll interval in ms when the queue is idle (default: 250; at least 20).
    pub poll_interval_ms: Option<u32>,
    /// How often promotion, stall recovery, schedules and trimming run (default: 1000; at least 100).
    pub maintenance_interval_ms: Option<u32>,
    /// Fail an attempt that runs longer than this (default: none). The JS handler cannot be
    /// interrupted and keeps running; its eventual result is discarded.
    pub job_timeout_ms: Option<u32>,
    /// How long `close()` waits for running jobs (default: 30000; 0 waits forever). Jobs still
    /// running afterwards are abandoned and recovered as stalled.
    pub close_timeout_ms: Option<u32>,
    /// Newest completed jobs kept (only for jobs enqueued with `removeOnComplete: false`; default: 1000).
    pub keep_completed: Option<u32>,
    /// Newest failed jobs kept (default: 1000).
    pub keep_failed: Option<u32>,
    /// Upper bound for the exponential retry backoff (default: 3600000).
    pub max_backoff_ms: Option<u32>,
    /// Randomizes each retry delay by +-this fraction (0..1; default: 0.2; 0 disables).
    pub backoff_jitter: Option<f64>,
    /// Queue-wide claim rate limit.
    pub limiter: Option<WorkerLimiter>,
    /// Give up opening a Redis connection after this many ms (default: 10000; 0 disables).
    pub connect_timeout_ms: Option<u32>,
    /// Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables).
    pub pool_timeout_ms: Option<u32>,
    /// Called with an `Error` (`.code` = Redis error code or `QUEUE_*`) for Redis/script failures
    /// the worker survives, at most once per 5s per distinct error. Without it they go to stderr.
    #[napi(ts_type = "(error: Error) => void")]
    pub on_error: Option<JsFunction>,
    /// Called for job lifecycle events.
    #[napi(ts_type = "(event: QueueEvent) => void")]
    pub on_event: Option<JsFunction>,
}

#[derive(Clone)]
struct Config {
    concurrency: usize,
    lock_duration_ms: u32,
    poll_interval_ms: u64,
    maintenance_interval_ms: u64,
    job_timeout: Option<Duration>,
    close_timeout: Option<Duration>,
    keep_completed: u32,
    keep_failed: u32,
    max_backoff_ms: u32,
    backoff_jitter: f64,
    limiter: Option<(u32, u32)>,
}

/// What the processor wrapper receives; the JS-side job object (with `updateProgress`) is built
/// from it on the JS thread.
struct JobContext {
    job: QueueJob,
    pool: Pool,
    keys: Arc<QueueKeys>,
    token: String,
}

type ProcessorFn = ThreadsafeFunction<JobContext, ErrorStrategy::Fatal>;
type EventFn = ThreadsafeFunction<QueueEvent, ErrorStrategy::Fatal>;
type ErrorFn = ThreadsafeFunction<CodedError, ErrorStrategy::Fatal>;

struct Reporter {
    on_error: Option<ErrorFn>,
    last: StdMutex<HashMap<String, Instant>>,
}

impl Reporter {
    fn report(&self, err: CodedError) {
        let key = format!(
            "{}:{}",
            err.code,
            err.message.chars().take(60).collect::<String>()
        );
        if let Ok(mut last) = self.last.lock() {
            let now = Instant::now();
            if last
                .get(&key)
                .is_some_and(|t| now.duration_since(*t) < REPORT_THROTTLE)
            {
                return;
            }
            last.insert(key, now);
            if last.len() > 256 {
                last.retain(|_, t| now.duration_since(*t) < REPORT_THROTTLE);
            }
        }
        match &self.on_error {
            Some(f) => {
                f.call(err, ThreadsafeFunctionCallMode::NonBlocking);
            }
            None => eprintln!("[ferro-js/queue] {err}"),
        }
    }
}

struct Core {
    pool: Pool,
    keys: Arc<QueueKeys>,
    cfg: Config,
    processor: ProcessorFn,
    events: Option<EventFn>,
    reporter: Reporter,
}

impl Core {
    fn emit(&self, event: QueueEvent) {
        if let Some(f) = &self.events {
            f.call(event, ThreadsafeFunctionCallMode::NonBlocking);
        }
    }

    fn event(kind: &str, job_id: &str) -> QueueEvent {
        QueueEvent {
            event_type: kind.to_owned(),
            job_id: job_id.to_owned(),
            name: None,
            error: None,
            attempts_made: None,
            will_retry: None,
            duration_ms: None,
        }
    }
}

enum Claim {
    Nothing,
    /// Rate limited: try again in this many ms.
    Limited(u64),
    Job(Box<QueueJob>, String),
}

async fn claim_job(core: &Core) -> QueueResult<Claim> {
    let mut conn = core.pool.get().await.map_err(pool_error)?;
    let token = Uuid::new_v4().to_string();
    let (limit_max, limit_duration) = core.cfg.limiter.unwrap_or((0, 0));
    let fields: Option<Vec<String>> = scripts::claim()
        .key(&core.keys.wait)
        .key(&core.keys.active)
        .key(&core.keys.prio)
        .key(&core.keys.paused)
        .key(&core.keys.rate)
        .arg(now_ms())
        .arg(core.cfg.lock_duration_ms)
        .arg(&core.keys.job_prefix)
        .arg(&token)
        .arg(limit_max)
        .arg(limit_duration)
        .invoke_async(&mut conn)
        .await
        .map_err(|e| redis_error("Failed to claim a job", &e))?;
    let Some(fields) = fields else {
        return Ok(Claim::Nothing);
    };
    if fields.len() == 2 {
        return Ok(Claim::Limited(fields[0].parse().unwrap_or(1_000)));
    }
    if fields.len() < 6 {
        return Ok(Claim::Nothing);
    }
    let progress = (!fields[5].is_empty())
        .then(|| serde_json::from_str(&fields[5]).ok())
        .flatten();
    Ok(Claim::Job(
        Box::new(QueueJob {
            id: fields[0].clone(),
            name: fields[1].clone(),
            data: serde_json::from_str(&fields[2]).unwrap_or(serde_json::Value::Null),
            attempts_made: fields[3].parse().unwrap_or(1),
            max_attempts: fields[4].parse().unwrap_or(1),
            progress,
        }),
        token,
    ))
}

/// Keep the job's lock alive while the JS handler runs.
async fn renew_loop(
    core: Arc<Core>,
    job_id: String,
    token: String,
    mut stop: oneshot::Receiver<()>,
) {
    let every = Duration::from_millis(u64::from((core.cfg.lock_duration_ms / 2).max(500)));
    let mut interval = tokio::time::interval(every);
    interval.tick().await; // the first tick is immediate
    loop {
        tokio::select! {
            _ = &mut stop => return,
            _ = interval.tick() => {
                let renewed: QueueResult<i64> = async {
                    let mut conn = core.pool.get().await.map_err(pool_error)?;
                    scripts::renew()
                        .key(&core.keys.active)
                        .key(core.keys.job(&job_id))
                        .arg(&job_id)
                        .arg(now_ms() + i64::from(core.cfg.lock_duration_ms))
                        .arg(&token)
                        .invoke_async(&mut conn)
                        .await
                        .map_err(|e| redis_error("Failed to renew a job lock", &e))
                }.await;
                match renewed {
                    Ok(0) => {
                        core.reporter.report(CodedError::new(
                            "QUEUE_LOCK_LOST",
                            format!("Lost the lock on job '{job_id}' (it stalled and was re-queued); its result will be discarded"),
                        ));
                        return;
                    }
                    Ok(_) => {}
                    Err(e) => core.reporter.report(e),
                }
            }
        }
    }
}

async fn run_job(core: Arc<Core>, job: QueueJob, token: String) {
    let started = Instant::now();
    let (job_id, name, attempts_made, max_attempts) = (
        job.id.clone(),
        job.name.clone(),
        job.attempts_made,
        job.max_attempts,
    );

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let renew = tokio::spawn(renew_loop(
        core.clone(),
        job_id.clone(),
        token.clone(),
        stop_rx,
    ));

    let context = JobContext {
        job,
        pool: core.pool.clone(),
        keys: core.keys.clone(),
        token: token.clone(),
    };
    let call = async {
        match core.processor.call_async::<Promise<()>>(context).await {
            Ok(promise) => promise.await.map_err(|e| e.reason),
            Err(e) => Err(e.reason),
        }
    };
    let outcome: std::result::Result<(), String> = match core.cfg.job_timeout {
        Some(limit) => match tokio::time::timeout(limit, call).await {
            Ok(result) => result,
            Err(_) => Err(format!("Job timed out after {} ms", limit.as_millis())),
        },
        None => call.await,
    };

    let _ = stop_tx.send(());
    let _ = renew.await;
    let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

    let finish: QueueResult<QueueEvent> = async {
        let mut conn = core.pool.get().await.map_err(pool_error)?;
        match &outcome {
            Ok(()) => {
                let applied: i64 = scripts::complete()
                    .key(&core.keys.active)
                    .key(&core.keys.completed)
                    .key(core.keys.job(&job_id))
                    .arg(&job_id)
                    .arg(now_ms())
                    .arg(&token)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to complete a job", &e))?;
                let mut ev = Core::event(
                    if applied == 1 {
                        "completed"
                    } else {
                        "lockLost"
                    },
                    &job_id,
                );
                ev.name = Some(name.clone());
                ev.attempts_made = Some(attempts_made);
                ev.duration_ms = Some(duration_ms);
                Ok(ev)
            }
            Err(message) => {
                let jitter = core.cfg.backoff_jitter;
                let factor = 1.0 + jitter * (rand::random::<f64>() * 2.0 - 1.0);
                let status: i64 = scripts::fail()
                    .key(&core.keys.active)
                    .key(&core.keys.delayed)
                    .key(&core.keys.failed)
                    .key(core.keys.job(&job_id))
                    .arg(&job_id)
                    .arg(now_ms())
                    .arg(message)
                    .arg(&token)
                    .arg(core.cfg.max_backoff_ms)
                    .arg(factor)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to fail a job", &e))?;
                let mut ev = Core::event(if status == 0 { "lockLost" } else { "failed" }, &job_id);
                ev.name = Some(name.clone());
                ev.error = Some(message.clone());
                ev.attempts_made = Some(attempts_made);
                ev.will_retry = Some(status == 1 && attempts_made < max_attempts);
                ev.duration_ms = Some(duration_ms);
                Ok(ev)
            }
        }
    }
    .await;
    match finish {
        Ok(event) => core.emit(event),
        // The job stays `active` until its lock expires, then stall recovery re-queues it.
        Err(e) => core.reporter.report(e),
    }
}

async fn maintenance_pass(core: &Core) {
    let now = now_ms();
    let promoted: QueueResult<()> = async {
        let mut conn = core.pool.get().await.map_err(pool_error)?;
        let _: i64 = scripts::promote_delayed()
            .key(&core.keys.delayed)
            .key(&core.keys.wait)
            .key(&core.keys.prio)
            .arg(now)
            .arg(100)
            .arg(&core.keys.job_prefix)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| redis_error("Failed to promote delayed jobs", &e))?;
        let recovered: Vec<String> = scripts::recover_stalled()
            .key(&core.keys.active)
            .key(&core.keys.wait)
            .key(&core.keys.failed)
            .key(&core.keys.prio)
            .arg(now)
            .arg(&core.keys.job_prefix)
            .arg(50)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| redis_error("Failed to recover stalled jobs", &e))?;
        for pair in recovered.chunks(2) {
            if let [id, outcome] = pair {
                let mut ev = Core::event("stalled", id);
                ev.error = Some("Job stalled: its lock expired without a heartbeat".to_owned());
                ev.will_retry = Some(outcome == "requeued");
                core.emit(ev);
            }
        }
        let _: i64 = scripts::trim()
            .key(&core.keys.completed)
            .key(&core.keys.failed)
            .arg(&core.keys.job_prefix)
            .arg(core.cfg.keep_completed)
            .arg(core.cfg.keep_failed)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| redis_error("Failed to trim finished jobs", &e))?;
        Ok(())
    }
    .await;
    if let Err(e) = promoted {
        core.reporter.report(e);
    }
    if let Err(e) = process_due_schedules(core).await {
        core.reporter.report(e);
    }
}

/// Next fire time for a schedule that just fired at `score`. Interval schedules advance from the
/// previous fire time (no drift) and skip intervals that were missed while no worker ran.
fn next_fire(
    meta: &HashMap<String, String>,
    score: i64,
    now: i64,
) -> std::result::Result<i64, String> {
    if let Some(every) = meta.get("everyMs").filter(|s| !s.is_empty()) {
        let every: i64 = every
            .parse()
            .map_err(|_| format!("invalid everyMs '{every}'"))?;
        if every < MIN_SCHEDULE_EVERY_MS {
            return Err(format!("everyMs must be >= {MIN_SCHEDULE_EVERY_MS}"));
        }
        let missed = (now - score).max(0) / every;
        return Ok(score + every * (missed + 1));
    }
    if let Some(expr) = meta.get("cron").filter(|s| !s.is_empty()) {
        let timezone = meta
            .get("timezone")
            .filter(|s| !s.is_empty())
            .map(String::as_str);
        let offset = meta.get("tzOffsetMin").and_then(|s| s.parse::<i32>().ok());
        let zone = Zone::parse(timezone, offset)?;
        let cron = CronSchedule::parse(expr)?;
        return cron
            .next_after_ms(now, zone)
            .ok_or_else(|| format!("cron '{expr}' has no upcoming fire time"));
    }
    Err("schedule has neither everyMs nor cron".to_owned())
}

async fn process_due_schedules(core: &Core) -> QueueResult<()> {
    let mut conn = core.pool.get().await.map_err(pool_error)?;
    for _ in 0..MAX_SCHEDULE_BATCHES {
        let now = now_ms();
        let due: Vec<(String, f64)> = redis::cmd("ZRANGEBYSCORE")
            .arg(&core.keys.sched)
            .arg("-inf")
            .arg(now)
            .arg("WITHSCORES")
            .arg("LIMIT")
            .arg(0)
            .arg(SCHEDULE_BATCH)
            .query_async(&mut conn)
            .await
            .map_err(|e| redis_error("Failed to read due schedules", &e))?;
        if due.is_empty() {
            return Ok(());
        }
        let batch_len = due.len();
        for (sched_id, score) in due {
            let score = score.round() as i64;
            let meta: HashMap<String, String> = conn
                .hgetall(core.keys.sched_meta(&sched_id))
                .await
                .map_err(|e| redis_error("Failed to read a schedule", &e))?;
            if meta.is_empty() {
                // The definition is gone (removed or expired): drop the dangling entry.
                let _: i64 = conn
                    .zrem(&core.keys.sched, &sched_id)
                    .await
                    .map_err(|e| redis_error("Failed to drop a schedule", &e))?;
                continue;
            }
            let next = match next_fire(&meta, score, now) {
                Ok(next) => next,
                Err(why) => {
                    // Unusable definition: report it and push it forward so it can't block the others.
                    core.reporter.report(CodedError::new(
                        "QUEUE_BAD_SCHEDULE",
                        format!("Schedule '{sched_id}' cannot be evaluated: {why}"),
                    ));
                    let _: i64 = conn
                        .zadd(&core.keys.sched, &sched_id, now + BROKEN_SCHEDULE_DELAY_MS)
                        .await
                        .map_err(|e| redis_error("Failed to postpone a schedule", &e))?;
                    continue;
                }
            };
            let field =
                |k: &str, default: &str| meta.get(k).cloned().unwrap_or_else(|| default.to_owned());
            let new_id = Uuid::new_v4().to_string();
            let _: i64 = scripts::fire_schedule()
                .key(&core.keys.sched)
                .key(&core.keys.wait)
                .key(core.keys.job(&new_id))
                .arg(&sched_id)
                .arg(score)
                .arg(next)
                .arg(&new_id)
                .arg(field("name", ""))
                .arg(field("data", "null"))
                .arg(field("maxAttempts", "3"))
                .arg(field("backoffMs", "5000"))
                .arg(field("failedTtlSec", "86400"))
                .arg(now)
                .invoke_async(&mut conn)
                .await
                .map_err(|e| redis_error("Failed to fire a schedule", &e))?;
        }
        if batch_len < SCHEDULE_BATCH {
            return Ok(());
        }
    }
    Ok(())
}

fn wrap_callback(env: &Env, label: &str, callback: JsFunction) -> Result<JsFunction> {
    let script = format!(
        "((fn) => (arg) => {{ try {{ fn(arg); }} catch (err) {{ console.error('[ferro-js/queue] {label} handler threw:', err); }} }})"
    );
    let factory: JsFunction = env
        .run_script(&script)
        .map_err(|e| Error::from_reason(format!("Failed to wrap {label} handler: {e}")))?;
    factory.call(None, &[callback])?.try_into()
}

/// Multi-threaded Tokio job worker that runs polling, delayed-job promotion, cron scheduling,
/// automatic lock renewal, stall recovery, and exponential backoff retries off Node's event loop.
#[napi]
pub struct QueueWorker {
    shutdown_tx: watch::Sender<bool>,
    handles: Mutex<Option<(tokio::task::JoinHandle<()>, tokio::task::JoinHandle<()>)>>,
    pool: Pool,
}

impl Drop for QueueWorker {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

#[napi]
impl QueueWorker {
    /// Start consuming jobs from `queueName`. `processor` may be sync or async (return a Promise);
    /// it receives the job plus `job.updateProgress(value)`.
    #[napi(factory, catch_unwind)]
    pub fn start(
        env: Env,
        redis_url: String,
        queue_name: String,
        #[napi(
            ts_arg_type = "(job: QueueJob & { updateProgress(progress: unknown): Promise<void> }) => Promise<unknown> | unknown"
        )]
        processor: JsFunction,
        mut options: Option<WorkerOptions>,
    ) -> Result<Self> {
        let name = check_queue_name(&queue_name)?;
        let on_event = options.as_mut().and_then(|o| o.on_event.take());
        let on_error = options.as_mut().and_then(|o| o.on_error.take());
        let opts = options.as_ref();
        let prefix = prefix_or_default(opts.and_then(|o| o.prefix.as_deref()))?;

        let jitter = opts
            .and_then(|o| o.backoff_jitter)
            .unwrap_or(DEFAULT_BACKOFF_JITTER);
        if !(0.0..=1.0).contains(&jitter) {
            return Err(Error::from_reason("backoffJitter must be between 0 and 1"));
        }
        let limiter = match opts.and_then(|o| o.limiter.as_ref()) {
            Some(l) if l.max == 0 || l.duration_ms == 0 => {
                return Err(Error::from_reason(
                    "limiter.max and limiter.durationMs must be > 0",
                ))
            }
            Some(l) => Some((l.max, l.duration_ms)),
            None => None,
        };
        let optional_ms = |v: Option<u32>, default: u32| -> Option<Duration> {
            match v.unwrap_or(default) {
                0 => None,
                ms => Some(Duration::from_millis(u64::from(ms))),
            }
        };
        let cfg = Config {
            concurrency: opts
                .and_then(|o| o.concurrency)
                .unwrap_or(DEFAULT_CONCURRENCY)
                .clamp(1, 512) as usize,
            lock_duration_ms: opts
                .and_then(|o| o.lock_duration_ms)
                .unwrap_or(DEFAULT_LOCK_DURATION_MS)
                .max(1_000),
            poll_interval_ms: u64::from(
                opts.and_then(|o| o.poll_interval_ms)
                    .unwrap_or(DEFAULT_POLL_INTERVAL_MS)
                    .max(20),
            ),
            maintenance_interval_ms: u64::from(
                opts.and_then(|o| o.maintenance_interval_ms)
                    .unwrap_or(DEFAULT_MAINTENANCE_INTERVAL_MS)
                    .max(100),
            ),
            job_timeout: optional_ms(opts.and_then(|o| o.job_timeout_ms), 0),
            close_timeout: optional_ms(
                opts.and_then(|o| o.close_timeout_ms),
                DEFAULT_CLOSE_TIMEOUT_MS,
            ),
            keep_completed: opts.and_then(|o| o.keep_completed).unwrap_or(DEFAULT_KEEP),
            keep_failed: opts.and_then(|o| o.keep_failed).unwrap_or(DEFAULT_KEEP),
            max_backoff_ms: opts
                .and_then(|o| o.max_backoff_ms)
                .unwrap_or(DEFAULT_MAX_BACKOFF_MS),
            backoff_jitter: jitter,
            limiter,
        };
        let pool = create_pool(
            &redis_url,
            (cfg.concurrency + 4).min(64),
            opts.and_then(|o| o.connect_timeout_ms),
            opts.and_then(|o| o.pool_timeout_ms),
        )?;

        // The processor runs through an async wrapper: synchronous throws become rejected promises
        // (a throw inside a threadsafe-function callback would abort the process) and any return
        // value is discarded.
        let wrapper_factory: JsFunction = env
            .run_script("((fn) => async (job) => { await fn(job); })")
            .map_err(|e| Error::from_reason(format!("Failed to wrap processor: {e}")))?;
        let wrapped: JsFunction = wrapper_factory.call(None, &[processor])?.try_into()?;
        let processor_tsfn: ProcessorFn =
            wrapped.create_threadsafe_function(0, build_job_object)?;

        let events = on_event
            .map(|f| -> Result<EventFn> {
                wrap_callback(&env, "onEvent", f)?
                    .create_threadsafe_function(0, |ctx| Ok(vec![ctx.value]))
            })
            .transpose()?;
        let on_error = on_error
            .map(|f| -> Result<ErrorFn> {
                wrap_callback(&env, "onError", f)?.create_threadsafe_function(
                    0,
                    |ctx: ThreadSafeCallContext<CodedError>| {
                        Ok(vec![ctx.value.to_js_object(&ctx.env)?.into_unknown()])
                    },
                )
            })
            .transpose()?;

        let core = Arc::new(Core {
            pool: pool.clone(),
            keys: Arc::new(QueueKeys::new(prefix, name)),
            cfg,
            processor: processor_tsfn,
            events,
            reporter: Reporter {
                on_error,
                last: StdMutex::new(HashMap::new()),
            },
        });
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let claim_handle =
            napi::bindgen_prelude::spawn(claim_loop(core.clone(), shutdown_rx.clone()));
        let maintenance_handle = napi::bindgen_prelude::spawn(maintenance_loop(core, shutdown_rx));

        Ok(Self {
            shutdown_tx,
            handles: Mutex::new(Some((claim_handle, maintenance_handle))),
            pool,
        })
    }

    /// Stop claiming new jobs, wait for running jobs (up to `closeTimeoutMs`), and close the
    /// Redis pool. Safe to call more than once.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn close(&self) -> Result<Outcome<()>> {
        let _ = self.shutdown_tx.send(true);
        let handles = { self.handles.lock().await.take() };
        if let Some((claim, maintenance)) = handles {
            let _ = claim.await;
            let _ = maintenance.await;
        }
        self.pool.close();
        Ok(Outcome::Ok(()))
    }
}

/// Runs on the JS thread: turn a claimed job into the object handed to the user's processor,
/// including a working `updateProgress`.
fn build_job_object(ctx: ThreadSafeCallContext<JobContext>) -> Result<Vec<JsUnknown>> {
    let env = ctx.env;
    let JobContext {
        job,
        pool,
        keys,
        token,
    } = ctx.value;
    let mut obj = env.create_object()?;
    obj.set_named_property("id", job.id.as_str())?;
    obj.set_named_property("name", job.name.as_str())?;
    obj.set_named_property("data", env.to_js_value(&job.data)?)?;
    obj.set_named_property("attemptsMade", job.attempts_made)?;
    obj.set_named_property("maxAttempts", job.max_attempts)?;
    if let Some(progress) = &job.progress {
        obj.set_named_property("progress", env.to_js_value(progress)?)?;
    }
    let job_id = job.id;
    let update = env.create_function_from_closure("updateProgress", move |cx| {
        let value: JsUnknown = cx.get(0)?;
        let json = js_to_json(cx.env, value, &JsonOptions::default())?;
        let (pool, keys, token, job_id) = (pool.clone(), keys.clone(), token.clone(), job_id.clone());
        cx.env.spawn_future(async move {
            let result: QueueResult<()> = async {
                let payload = serde_json::to_string(&json)
                    .map_err(|e| crate::error::param(format!("Failed to serialize progress: {e}")))?;
                let mut conn = pool.get().await.map_err(pool_error)?;
                let applied: i64 = scripts::update_progress()
                    .key(keys.job(&job_id))
                    .arg(&token)
                    .arg(&payload)
                    .invoke_async(&mut conn)
                    .await
                    .map_err(|e| redis_error("Failed to update job progress", &e))?;
                if applied == 0 {
                    return Err(CodedError::new(
                        "QUEUE_LOCK_LOST",
                        format!("Cannot update progress: job '{job_id}' is no longer locked by this worker"),
                    ));
                }
                Ok(())
            }
            .await;
            Ok(Outcome::from(result))
        })
    })?;
    obj.set_named_property("updateProgress", update)?;
    Ok(vec![obj.into_unknown()])
}

async fn claim_loop(core: Arc<Core>, mut shutdown: watch::Receiver<bool>) {
    let semaphore = Arc::new(Semaphore::new(core.cfg.concurrency));
    let mut jobs: JoinSet<()> = JoinSet::new();
    let mut consecutive_errors: u32 = 0;

    'outer: loop {
        if *shutdown.borrow() {
            break;
        }
        while jobs.try_join_next().is_some() {}

        let permit = tokio::select! {
            _ = shutdown.changed() => break 'outer,
            p = semaphore.clone().acquire_owned() => match p {
                Ok(p) => p,
                Err(_) => break 'outer,
            }
        };

        let pause_ms = match claim_job(&core).await {
            Ok(Claim::Job(job, token)) => {
                consecutive_errors = 0;
                let task_core = core.clone();
                jobs.spawn(async move {
                    let _permit = permit;
                    run_job(task_core, *job, token).await;
                });
                continue;
            }
            Ok(Claim::Nothing) => {
                consecutive_errors = 0;
                core.cfg.poll_interval_ms
            }
            Ok(Claim::Limited(ms)) => {
                consecutive_errors = 0;
                ms.clamp(core.cfg.poll_interval_ms, 1_000)
            }
            Err(e) => {
                core.reporter.report(e);
                consecutive_errors = consecutive_errors.saturating_add(1);
                (core.cfg.poll_interval_ms << consecutive_errors.min(6)).min(MAX_ERROR_BACKOFF_MS)
            }
        };
        drop(permit);
        tokio::select! {
            _ = shutdown.changed() => break 'outer,
            _ = tokio::time::sleep(Duration::from_millis(pause_ms)) => {}
        }
    }

    // Let running jobs finish (bounded by `closeTimeoutMs`), then drop the processor handle.
    let drain = async { while jobs.join_next().await.is_some() {} };
    match core.cfg.close_timeout {
        Some(limit) => {
            if tokio::time::timeout(limit, drain).await.is_err() {
                core.reporter.report(CodedError::new(
                    "QUEUE_CLOSE_TIMEOUT",
                    format!(
                        "close() gave up after {} ms with {} job(s) still running; they will be recovered as stalled",
                        limit.as_millis(),
                        jobs.len()
                    ),
                ));
                jobs.abort_all();
            }
        }
        None => drain.await,
    }
}

async fn maintenance_loop(core: Arc<Core>, mut shutdown: watch::Receiver<bool>) {
    let mut interval =
        tokio::time::interval(Duration::from_millis(core.cfg.maintenance_interval_ms));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = interval.tick() => maintenance_pass(&core).await,
        }
    }
}
