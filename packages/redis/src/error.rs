//! Maps Redis and pool failures to JS errors with a useful `.code`.
//!
//! Server errors keep the Redis error code as `.code` (`"WRONGTYPE"`, `"NOAUTH"`, `"BUSY"`,
//! `"NOSCRIPT"`, ...); client-side failures get a `REDIS_*` code.

use deadpool_redis::redis::{RedisError, ServerError};
use deadpool_redis::PoolError;
use ferro_core::CodedError;

pub type RedisResult<T> = std::result::Result<T, CodedError>;

pub fn client_error(code: &str, message: impl Into<String>) -> CodedError {
    CodedError::new(code, message)
}

pub fn redis_error(context: &str, e: &RedisError) -> CodedError {
    let code = if let Some(code) = e.code() {
        code.to_owned()
    } else if e.is_timeout() {
        "REDIS_TIMEOUT".to_owned()
    } else if e.is_connection_refusal() {
        "REDIS_CONNECTION_REFUSED".to_owned()
    } else if e.is_connection_dropped() || e.is_io_error() {
        "REDIS_CONNECTION".to_owned()
    } else {
        "REDIS_CLIENT".to_owned()
    };
    CodedError::new(code, format!("{context}: {e}"))
}

pub fn server_error(context: &str, e: &ServerError) -> CodedError {
    let message = match e.details() {
        Some(details) => format!("{context}: {} {details}", e.code()),
        None => format!("{context}: {}", e.code()),
    };
    CodedError::new(e.code().to_owned(), message)
}

pub fn pool_error(e: PoolError) -> CodedError {
    match e {
        PoolError::Timeout(kind) => CodedError::new(
            "REDIS_POOL_TIMEOUT",
            format!(
                "Timed out waiting for a Redis connection ({kind:?}); raise poolTimeoutMs/connectTimeoutMs or maxSize"
            ),
        ),
        PoolError::Backend(e) => redis_error("Redis connection error", &e),
        PoolError::Closed => CodedError::new("REDIS_POOL_CLOSED", "Redis pool is closed"),
        other => CodedError::new("REDIS_POOL", format!("Redis pool error: {other}")),
    }
}
