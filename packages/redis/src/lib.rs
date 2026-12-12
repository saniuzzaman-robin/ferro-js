use std::collections::HashMap;

use deadpool_redis::redis::{self, AsyncCommands, Value as RedisValue};
use deadpool_redis::{Config, Pool, PoolConfig, Runtime};
use napi::bindgen_prelude::*;
use napi_derive::napi;

const RATE_LIMIT_LUA: &str = r#"
local current = redis.call('INCR', KEYS[1])
if current == 1 then
  redis.call('EXPIRE', KEYS[1], ARGV[1])
end
local ttl = redis.call('TTL', KEYS[1])
return {current, ttl}
"#;

#[napi(object)]
pub struct RedisPoolOptions {
    /// Maximum number of pooled connections (default: 16).
    pub max_size: Option<u32>,
}

#[napi(object)]
pub struct RateLimitResult {
    pub allowed: bool,
    pub count: i64,
    pub remaining: i64,
    pub reset_in_seconds: i64,
}

fn redis_value_to_json(val: RedisValue) -> Result<serde_json::Value> {
    match val {
        RedisValue::Nil => Ok(serde_json::Value::Null),
        RedisValue::Int(i) => Ok(serde_json::Value::from(i)),
        RedisValue::Double(f) => Ok(serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null)),
        RedisValue::Boolean(b) => Ok(serde_json::Value::Bool(b)),
        RedisValue::SimpleString(s) => Ok(serde_json::Value::String(s)),
        RedisValue::Okay => Ok(serde_json::Value::String("OK".to_owned())),
        RedisValue::BulkString(bytes) => Ok(match String::from_utf8(bytes) {
            Ok(s) => serde_json::Value::String(s),
            Err(e) => serde_json::Value::String(String::from_utf8_lossy(e.as_bytes()).into_owned()),
        }),
        RedisValue::Array(items) | RedisValue::Set(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(redis_value_to_json(item)?);
            }
            Ok(serde_json::Value::Array(out))
        }
        RedisValue::Map(pairs) => {
            let mut map = serde_json::Map::with_capacity(pairs.len());
            for (k, v) in pairs {
                let key = match redis_value_to_json(k)? {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                map.insert(key, redis_value_to_json(v)?);
            }
            Ok(serde_json::Value::Object(map))
        }
        RedisValue::ServerError(err) => Err(Error::from_reason(format!("Redis error: {err}"))),
        other => Ok(serde_json::Value::String(format!("{other:?}"))),
    }
}

/// Multi-threaded pooled async Redis client (`redis://` & TLS `rediss://`) backed by
/// `deadpool-redis` + `tokio`, with native pipelining and atomic Lua rate limiting.
#[napi]
pub struct RedisClient {
    pool: Pool,
}

#[napi]
impl RedisClient {
    /// Create a pooled Redis client from a `redis://` or `rediss://` URL.
    #[napi(factory, catch_unwind)]
    pub fn connect(url: String, options: Option<RedisPoolOptions>) -> Result<Self> {
        let mut cfg = Config::from_url(url);
        if let Some(max_size) = options.and_then(|o| o.max_size) {
            if max_size == 0 {
                return Err(Error::from_reason("maxSize must be > 0"));
            }
            cfg.pool = Some(PoolConfig::new(max_size as usize));
        }

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1))
            .map_err(|e| Error::from_reason(format!("Failed to create Redis pool: {e}")))?;

        Ok(Self { pool })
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

    #[napi(catch_unwind)]
    pub async fn get(&self, key: String) -> Result<Option<String>> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.get(key)
            .await
            .map_err(|e| Error::from_reason(format!("Redis GET failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn set(&self, key: String, value: String, ttl_seconds: Option<u32>) -> Result<()> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        match ttl_seconds {
            Some(ttl) => {
                let _: () = conn
                    .set_ex(key, value, u64::from(ttl))
                    .await
                    .map_err(|e| Error::from_reason(format!("Redis SETEX failed: {e}")))?;
            }
            None => {
                let _: () = conn
                    .set(key, value)
                    .await
                    .map_err(|e| Error::from_reason(format!("Redis SET failed: {e}")))?;
            }
        }
        Ok(())
    }

    #[napi(catch_unwind)]
    pub async fn del(&self, keys: Vec<String>) -> Result<i64> {
        if keys.is_empty() {
            return Ok(0);
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.del(keys)
            .await
            .map_err(|e| Error::from_reason(format!("Redis DEL failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn exists(&self, key: String) -> Result<bool> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.exists(key)
            .await
            .map_err(|e| Error::from_reason(format!("Redis EXISTS failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn expire(&self, key: String, seconds: i64) -> Result<bool> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.expire(key, seconds)
            .await
            .map_err(|e| Error::from_reason(format!("Redis EXPIRE failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn ttl(&self, key: String) -> Result<i64> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.ttl(key)
            .await
            .map_err(|e| Error::from_reason(format!("Redis TTL failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn mget(&self, keys: Vec<String>) -> Result<Vec<Option<String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.mget(keys)
            .await
            .map_err(|e| Error::from_reason(format!("Redis MGET failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn incr_by(&self, key: String, delta: i64) -> Result<i64> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.incr(key, delta)
            .await
            .map_err(|e| Error::from_reason(format!("Redis INCRBY failed: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn hgetall(&self, key: String) -> Result<HashMap<String, String>> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;
        conn.hgetall(key)
            .await
            .map_err(|e| Error::from_reason(format!("Redis HGETALL failed: {e}")))
    }

    /// Atomic single-round-trip fixed-window rate limiter implemented via Lua in Redis.
    #[napi(catch_unwind)]
    pub async fn rate_limit(
        &self,
        key: String,
        limit: u32,
        window_seconds: u32,
    ) -> Result<RateLimitResult> {
        if limit == 0 || window_seconds == 0 {
            return Err(Error::from_reason(
                "limit and windowSeconds must both be > 0",
            ));
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let (count, ttl): (i64, i64) = redis::cmd("EVAL")
            .arg(RATE_LIMIT_LUA)
            .arg(1)
            .arg(&key)
            .arg(window_seconds)
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Redis rateLimit failed: {e}")))?;

        let limit_i64 = i64::from(limit);
        Ok(RateLimitResult {
            allowed: count <= limit_i64,
            count,
            remaining: (limit_i64 - count).max(0),
            reset_in_seconds: ttl.max(0),
        })
    }

    /// Execute any raw Redis command (e.g. `["HSET", "user:1", "name", "Alice"]`).
    #[napi(catch_unwind)]
    pub async fn command(&self, args: Vec<String>) -> Result<serde_json::Value> {
        let Some((cmd_name, rest)) = args.split_first() else {
            return Err(Error::from_reason("Redis command args cannot be empty"));
        };
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let mut cmd = redis::cmd(cmd_name);
        for arg in rest {
            cmd.arg(arg);
        }

        let val: RedisValue = cmd
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Redis command '{cmd_name}' failed: {e}")))?;
        redis_value_to_json(val)
    }

    /// Execute a batch of commands in a single network pipeline round-trip on Tokio.
    #[napi(catch_unwind)]
    pub async fn pipeline(&self, commands: Vec<Vec<String>>) -> Result<Vec<serde_json::Value>> {
        if commands.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Redis pool error: {e}")))?;

        let mut pipe = redis::pipe();
        for args in &commands {
            let Some((cmd_name, rest)) = args.split_first() else {
                return Err(Error::from_reason(
                    "Pipeline contains an empty command array",
                ));
            };
            let mut cmd = redis::cmd(cmd_name);
            for arg in rest {
                cmd.arg(arg);
            }
            pipe.add_command(cmd);
        }

        let results: Vec<RedisValue> = pipe
            .query_async(&mut conn)
            .await
            .map_err(|e| Error::from_reason(format!("Redis pipeline failed: {e}")))?;

        let mut out = Vec::with_capacity(results.len());
        for val in results {
            out.push(redis_value_to_json(val)?);
        }
        Ok(out)
    }

    /// Close the connection pool and release idle connections.
    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}
