//! Maps Redis and pool failures to JS errors with a useful `.code`: the Redis error code
//! (`NOSCRIPT`, `OOM`, `READONLY`, ...) for server errors, or a `QUEUE_*` code for client-side ones.

use deadpool_redis::redis::RedisError;
use deadpool_redis::PoolError;
use ferro_core::CodedError;

pub type QueueResult<T> = std::result::Result<T, CodedError>;

pub fn param(message: impl Into<String>) -> CodedError {
    CodedError::new("QUEUE_PARAM", message)
}

pub fn redis_error(context: &str, e: &RedisError) -> CodedError {
    let code = if let Some(code) = e.code() {
        code.to_owned()
    } else if e.is_timeout() {
        "QUEUE_TIMEOUT".to_owned()
    } else if e.is_connection_refusal() || e.is_connection_dropped() || e.is_io_error() {
        "QUEUE_CONNECTION".to_owned()
    } else {
        "QUEUE_REDIS".to_owned()
    };
    CodedError::new(code, format!("{context}: {e}"))
}

pub fn pool_error(e: PoolError) -> CodedError {
    match e {
        PoolError::Timeout(kind) => CodedError::new(
            "QUEUE_POOL_TIMEOUT",
            format!("Timed out waiting for a Redis connection ({kind:?}); raise poolTimeoutMs or maxPoolSize"),
        ),
        PoolError::Backend(e) => redis_error("Redis connection error", &e),
        PoolError::Closed => CodedError::new("QUEUE_CLOSED", "Redis pool is closed"),
        other => CodedError::new("QUEUE_POOL", format!("Redis pool error: {other}")),
    }
}
