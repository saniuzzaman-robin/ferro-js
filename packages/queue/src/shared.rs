//! Keys, defaults and pool setup shared by `Queue` and `QueueWorker`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use deadpool_redis::redis::AsyncConnectionConfig;
use deadpool_redis::{Manager, Pool, PoolConfig, Runtime, Timeouts};
use napi::bindgen_prelude::*;

pub const DEFAULT_PREFIX: &str = "ferroq";
pub const DEFAULT_ATTEMPTS: u32 = 3;
pub const DEFAULT_BACKOFF_MS: u32 = 5_000;
pub const DEFAULT_FAILED_TTL_SEC: u32 = 86_400;
pub const DEFAULT_MAX_POOL_SIZE: u32 = 8;
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_RESPONSE_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_POOL_TIMEOUT_MS: u64 = 30_000;
pub const MAX_PRIORITY: u32 = 100;
pub const MIN_SCHEDULE_EVERY_MS: i64 = 100;

#[derive(Clone)]
pub struct QueueKeys {
    pub wait: String,
    pub prio: String,
    pub delayed: String,
    pub active: String,
    pub completed: String,
    pub failed: String,
    pub sched: String,
    pub seq: String,
    pub paused: String,
    pub rate: String,
    pub job_prefix: String,
    sched_prefix: String,
}

impl QueueKeys {
    /// All keys of one queue share the `{prefix:name}` hash tag, so multi-key scripts stay valid
    /// on Redis Cluster (every key lands in the same slot).
    pub fn new(prefix: &str, name: &str) -> Self {
        let base = format!("{{{prefix}:{name}}}");
        Self {
            wait: format!("{base}:wait"),
            prio: format!("{base}:prio"),
            delayed: format!("{base}:delayed"),
            active: format!("{base}:active"),
            completed: format!("{base}:completed"),
            failed: format!("{base}:failed"),
            sched: format!("{base}:sched"),
            seq: format!("{base}:seq"),
            paused: format!("{base}:paused"),
            rate: format!("{base}:rate"),
            job_prefix: format!("{base}:job:"),
            sched_prefix: format!("{base}:sched:"),
        }
    }

    pub fn job(&self, id: &str) -> String {
        format!("{}{id}", self.job_prefix)
    }

    pub fn sched_meta(&self, id: &str) -> String {
        format!("{}{id}", self.sched_prefix)
    }
}

#[inline]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `0` disables a timeout; `None` uses `default_ms`.
pub fn timeout(value: Option<u32>, default_ms: u64) -> Option<Duration> {
    match value {
        Some(0) => None,
        Some(v) => Some(Duration::from_millis(u64::from(v))),
        None => Some(Duration::from_millis(default_ms)),
    }
}

pub fn prefix_or_default(prefix: Option<&str>) -> Result<&str> {
    let prefix = prefix.unwrap_or(DEFAULT_PREFIX);
    if prefix.trim().is_empty() {
        return Err(Error::from_reason("prefix cannot be empty"));
    }
    Ok(prefix)
}

pub fn check_queue_name(name: &str) -> Result<&str> {
    if name.trim().is_empty() {
        return Err(Error::from_reason("queueName cannot be empty"));
    }
    Ok(name)
}

pub fn create_pool(
    url: &str,
    max_size: usize,
    connect_timeout_ms: Option<u32>,
    pool_timeout_ms: Option<u32>,
) -> Result<Pool> {
    let connect = timeout(connect_timeout_ms, DEFAULT_CONNECT_TIMEOUT_MS);
    let connection = AsyncConnectionConfig::new()
        .set_connection_timeout(connect)
        .set_response_timeout(Some(Duration::from_millis(DEFAULT_RESPONSE_TIMEOUT_MS)));
    let manager = Manager::new_with_config(url, connection)
        .map_err(|e| Error::from_reason(format!("Invalid Redis URL: {e}")))?;
    let mut pool_cfg = PoolConfig::new(max_size.max(1));
    pool_cfg.timeouts = Timeouts {
        wait: timeout(pool_timeout_ms, DEFAULT_POOL_TIMEOUT_MS),
        create: connect,
        recycle: connect,
    };
    Pool::builder(manager)
        .config(pool_cfg)
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to create Redis pool: {e}")))
}
