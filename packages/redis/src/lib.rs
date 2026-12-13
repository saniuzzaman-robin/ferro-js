mod error;
mod reply;

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use deadpool::managed::{self, Metrics, PoolConfig, RecycleError, RecycleResult, Timeouts};
use deadpool::Runtime;
use deadpool_redis::redis::aio::MultiplexedConnection;
use deadpool_redis::redis::{
    self, AsyncCommands, AsyncConnectionConfig, Client, RedisError, Script, TlsCertificates,
    Value as RedisValue,
};
use ferro_core::{CodedError, Outcome};
use futures::channel::oneshot;
use futures::lock::Mutex;
use futures::{future, StreamExt};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;

use crate::error::{client_error, pool_error, redis_error, server_error, RedisResult};
use crate::reply::Reply;

const DEFAULT_MAX_SIZE: usize = 16;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_RESPONSE_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_POOL_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_SCAN_COUNT: u32 = 100;
/// A pooled connection used within this window is handed out without a `PING` health check; a
/// connection that fails with `REDIS_CONNECTION` is dropped from the pool instead (see `run!`).
const HEALTH_CHECK_IDLE_AFTER: Duration = Duration::from_secs(1);

/// Fixed-window limiter. `TTL < 0` also (re)arms the expiry, so a key that lost its TTL (crash
/// between INCR and EXPIRE, or a manual PERSIST) cannot stay blocked forever.
const RATE_LIMIT_LUA: &str = r"
local current = redis.call('INCR', KEYS[1])
local ttl = redis.call('TTL', KEYS[1])
if current == 1 or ttl < 0 then
  redis.call('EXPIRE', KEYS[1], ARGV[1])
  ttl = tonumber(ARGV[1])
end
return {current, ttl}
";

#[napi(object)]
pub struct RedisPoolOptions {
    /// Maximum number of pooled connections (default: 16).
    pub max_size: Option<u32>,
    /// Give up opening a connection after this many ms (default: 10000; 0 disables).
    pub connect_timeout_ms: Option<u32>,
    /// Give up waiting for a reply after this many ms (default: 30000; 0 disables). Raise or
    /// disable it for blocking commands such as `BLPOP` / `XREAD BLOCK`.
    pub response_timeout_ms: Option<u32>,
    /// Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables).
    pub pool_timeout_ms: Option<u32>,
    /// PEM-encoded CA certificate(s) for `rediss://`. Replaces the built-in Mozilla roots.
    pub ca: Option<String>,
    /// For `rediss://`, trust the operating system's certificate store instead of the built-in
    /// Mozilla roots (default: false). Combined with `ca`, both are trusted.
    pub use_system_certs: Option<bool>,
}

#[napi(object)]
pub struct RateLimitResult {
    pub allowed: bool,
    pub count: i64,
    pub remaining: i64,
    pub reset_in_seconds: i64,
}

#[napi(object)]
pub struct RedisPipelineOptions {
    /// Run the commands inside `MULTI` / `EXEC` (all or nothing, no interleaving) (default: false).
    pub atomic: Option<bool>,
    /// Return a per-command `Error` (with `.code`) in the result array instead of rejecting the
    /// whole call when a command fails (default: false).
    pub ignore_errors: Option<bool>,
}

#[napi(object)]
pub struct RedisScanOptions {
    /// Glob-style `MATCH` pattern (default: all keys).
    pub pattern: Option<String>,
    /// `COUNT` hint: roughly how many keys the server examines per step (default: 100).
    pub count: Option<u32>,
    /// Only return keys of this type (`string`, `hash`, `list`, `set`, `zset`, `stream`).
    pub key_type: Option<String>,
}

#[napi(object)]
pub struct RedisMessage {
    pub channel: String,
    /// The matching pattern, for `patterns` subscriptions.
    pub pattern: Option<String>,
    pub payload: String,
}

fn ms(value: Option<u32>, default: u64) -> Option<Duration> {
    match value {
        Some(0) => None,
        Some(v) => Some(Duration::from_millis(u64::from(v))),
        None => Some(Duration::from_millis(default)),
    }
}

/// Commands that change per-connection state (the pool hands connections to different callers) or
/// take the connection over, so they cannot work through a shared pool.
fn blocked_reason(args: &[Vec<u8>]) -> Option<&'static str> {
    let upper = |i: usize| {
        args.get(i)
            .map(|a| String::from_utf8_lossy(a).to_ascii_uppercase())
            .unwrap_or_default()
    };
    match upper(0).as_str() {
        "SELECT" => Some("SELECT changes the database of a shared pooled connection; put the database in the URL (redis://host/2)"),
        "MULTI" | "EXEC" | "DISCARD" | "WATCH" | "UNWATCH" => Some("transactions need a dedicated connection; use pipeline(commands, { atomic: true }) for MULTI/EXEC"),
        "MONITOR" => Some("MONITOR takes over the connection"),
        "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "UNSUBSCRIBE" | "PUNSUBSCRIBE" | "SUNSUBSCRIBE" => Some("use subscribe() for pub/sub"),
        "AUTH" | "HELLO" | "RESET" => Some("authentication and protocol state belong in the connection URL"),
        "CLIENT" if matches!(upper(1).as_str(), "SETNAME" | "SETINFO" | "REPLY" | "TRACKING" | "NO-EVICT" | "NO-TOUCH" | "CACHING" | "KILL") => {
            Some("this CLIENT subcommand changes shared connection state")
        }
        _ => None,
    }
}

fn blocked_error(args: &[Vec<u8>]) -> Option<CodedError> {
    blocked_reason(args).map(|reason| {
        client_error(
            "REDIS_BLOCKED_COMMAND",
            format!(
                "Command '{}' is not allowed on a pooled connection: {reason}",
                String::from_utf8_lossy(&args[0]).to_ascii_uppercase()
            ),
        )
    })
}

fn build_cmd(args: &[Vec<u8>]) -> redis::Cmd {
    let mut cmd = redis::cmd(&String::from_utf8_lossy(&args[0]));
    for arg in &args[1..] {
        cmd.arg(arg.as_slice());
    }
    cmd
}

fn to_bytes(args: Vec<Either<String, Buffer>>) -> Vec<Vec<u8>> {
    args.into_iter()
        .map(|a| match a {
            Either::A(s) => s.into_bytes(),
            Either::B(b) => b.to_vec(),
        })
        .collect()
}

/// The operating system's trusted CAs as one PEM bundle (the redis TLS API only takes PEM).
fn system_roots_pem() -> Result<Vec<u8>> {
    let loaded = rustls_native_certs::load_native_certs();
    if loaded.certs.is_empty() {
        let why = loaded
            .errors
            .first()
            .map_or_else(|| "none found".to_owned(), ToString::to_string);
        return Err(Error::from_reason(format!(
            "Failed to load system certificates: {why}"
        )));
    }
    let mut pem = String::new();
    for cert in &loaded.certs {
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        for line in ferro_core::base64_encode(cert.as_ref())
            .as_bytes()
            .chunks(64)
        {
            pem.push_str(&String::from_utf8_lossy(line));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    Ok(pem.into_bytes())
}

fn build_client(url: &str, ca: Option<&str>, system_certs: bool) -> Result<Client> {
    let mut root_cert = Vec::new();
    if let Some(ca) = ca {
        if !ca.contains("-----BEGIN CERTIFICATE-----") {
            return Err(Error::from_reason(
                "`ca` contains no PEM certificates (expected -----BEGIN CERTIFICATE-----)",
            ));
        }
        root_cert.extend_from_slice(ca.as_bytes());
        root_cert.push(b'\n');
    }
    if system_certs {
        root_cert.extend(system_roots_pem()?);
    }
    let client = if root_cert.is_empty() {
        Client::open(url)
    } else {
        Client::build_with_tls(
            url,
            TlsCertificates {
                client_tls: None,
                root_cert: Some(root_cert),
            },
        )
    };
    client.map_err(|e| Error::from_reason(format!("Invalid Redis URL or TLS settings: {e}")))
}

struct Manager {
    client: Client,
    config: AsyncConnectionConfig,
}

impl managed::Manager for Manager {
    type Type = MultiplexedConnection;
    type Error = RedisError;

    async fn create(&self) -> std::result::Result<MultiplexedConnection, RedisError> {
        self.client
            .get_multiplexed_async_connection_with_config(&self.config)
            .await
    }

    async fn recycle(
        &self,
        conn: &mut MultiplexedConnection,
        metrics: &Metrics,
    ) -> RecycleResult<RedisError> {
        if metrics.last_used() < HEALTH_CHECK_IDLE_AFTER {
            return Ok(());
        }
        let pong: String = redis::cmd("PING")
            .query_async(conn)
            .await
            .map_err(RecycleError::Backend)?;
        if pong == "PONG" {
            Ok(())
        } else {
            Err(RecycleError::message("unexpected reply to PING"))
        }
    }
}

type Pool = managed::Pool<Manager>;

macro_rules! run {
    ($self:ident, $conn:ident => $body:expr) => {{
        let result: RedisResult<_> = match $self.conn().await {
            Err(e) => Err(e),
            Ok(mut obj) => {
                let result: RedisResult<_> = async {
                    let $conn: &mut MultiplexedConnection = &mut obj;
                    $body
                }
                .await;
                // A dead connection must not go back into the pool: it is no longer PINGed on
                // every checkout.
                if result.as_ref().is_err_and(|e| e.code == "REDIS_CONNECTION") {
                    drop(managed::Object::take(obj));
                }
                result
            }
        };
        Ok(Outcome::from(result))
    }};
}

/// Multi-threaded pooled async Redis client (`redis://` & TLS `rediss://`) backed by a
/// `deadpool` pool of multiplexed `tokio` connections, with native pipelining and atomic Lua rate
/// limiting. Add `?protocol=resp3` to the URL for RESP3 replies (maps, sets, doubles, booleans).
///
/// Failed calls reject with an `Error` whose `.code` is the Redis error code (`WRONGTYPE`,
/// `NOAUTH`, `BUSY`, ...) or a `REDIS_*` code (`REDIS_TIMEOUT`, `REDIS_POOL_TIMEOUT`,
/// `REDIS_CONNECTION`, `REDIS_BLOCKED_COMMAND`, `REDIS_BINARY`, ...).
#[napi]
pub struct RedisClient {
    pool: Pool,
    client: Client,
}

impl RedisClient {
    async fn conn(&self) -> RedisResult<managed::Object<Manager>> {
        self.pool.get().await.map_err(pool_error)
    }
}

#[napi]
impl RedisClient {
    /// Create a pooled Redis client from a `redis://` or `rediss://` URL.
    #[napi(factory, catch_unwind)]
    pub fn connect(url: String, options: Option<RedisPoolOptions>) -> Result<Self> {
        let opts = options.as_ref();
        let max_size = opts
            .and_then(|o| o.max_size)
            .map_or(DEFAULT_MAX_SIZE, |v| v as usize);
        if max_size == 0 {
            return Err(Error::from_reason("maxSize must be > 0"));
        }
        let connect_timeout = ms(
            opts.and_then(|o| o.connect_timeout_ms),
            DEFAULT_CONNECT_TIMEOUT_MS,
        );
        let client = build_client(
            &url,
            opts.and_then(|o| o.ca.as_deref()),
            opts.and_then(|o| o.use_system_certs).unwrap_or(false),
        )?;
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(connect_timeout)
            .set_response_timeout(ms(
                opts.and_then(|o| o.response_timeout_ms),
                DEFAULT_RESPONSE_TIMEOUT_MS,
            ));

        let mut pool_cfg = PoolConfig::new(max_size);
        pool_cfg.timeouts = Timeouts {
            wait: ms(
                opts.and_then(|o| o.pool_timeout_ms),
                DEFAULT_POOL_TIMEOUT_MS,
            ),
            create: connect_timeout,
            recycle: connect_timeout,
        };
        let pool = Pool::builder(Manager {
            client: client.clone(),
            config,
        })
        .config(pool_cfg)
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to create Redis pool: {e}")))?;

        Ok(Self { pool, client })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<string>")]
    pub async fn ping(&self) -> Result<Outcome<String>> {
        run!(self, c => redis::cmd("PING").query_async::<String>(c).await.map_err(|e| redis_error("Redis PING failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<string | null>")]
    pub async fn get(&self, key: String) -> Result<Outcome<Option<String>>> {
        run!(self, c => c.get::<_, Option<String>>(key).await.map_err(|e| redis_error("Redis GET failed", &e)))
    }

    /// Like `get`, but returns the raw bytes (for binary or non-UTF-8 values).
    #[napi(catch_unwind, ts_return_type = "Promise<Buffer | null>")]
    pub async fn get_buffer(&self, key: String) -> Result<Outcome<Option<Buffer>>> {
        run!(self, c => c
            .get::<_, Option<Vec<u8>>>(key)
            .await
            .map(|v| v.map(Buffer::from))
            .map_err(|e| redis_error("Redis GET failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn set(
        &self,
        key: String,
        value: String,
        ttl_seconds: Option<u32>,
    ) -> Result<Outcome<()>> {
        run!(self, c => match ttl_seconds {
            Some(ttl) => c.set_ex::<_, _, ()>(key, value, u64::from(ttl)).await,
            None => c.set::<_, _, ()>(key, value).await,
        }
        .map_err(|e| redis_error("Redis SET failed", &e)))
    }

    /// Like `set`, but stores raw bytes.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn set_buffer(
        &self,
        key: String,
        value: Buffer,
        ttl_seconds: Option<u32>,
    ) -> Result<Outcome<()>> {
        let value = value.to_vec();
        run!(self, c => match ttl_seconds {
            Some(ttl) => c.set_ex::<_, _, ()>(key, value, u64::from(ttl)).await,
            None => c.set::<_, _, ()>(key, value).await,
        }
        .map_err(|e| redis_error("Redis SET failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn del(&self, keys: Vec<String>) -> Result<Outcome<i64>> {
        if keys.is_empty() {
            return Ok(Outcome::Ok(0));
        }
        run!(self, c => c.del::<_, i64>(keys).await.map_err(|e| redis_error("Redis DEL failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn exists(&self, key: String) -> Result<Outcome<bool>> {
        run!(self, c => c.exists::<_, bool>(key).await.map_err(|e| redis_error("Redis EXISTS failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn expire(&self, key: String, seconds: i64) -> Result<Outcome<bool>> {
        run!(self, c => c.expire::<_, bool>(key, seconds).await.map_err(|e| redis_error("Redis EXPIRE failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn ttl(&self, key: String) -> Result<Outcome<i64>> {
        run!(self, c => c.ttl::<_, i64>(key).await.map_err(|e| redis_error("Redis TTL failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<Array<string | null>>")]
    pub async fn mget(&self, keys: Vec<String>) -> Result<Outcome<Vec<Option<String>>>> {
        if keys.is_empty() {
            return Ok(Outcome::Ok(Vec::new()));
        }
        run!(self, c => c.mget::<_, Vec<Option<String>>>(keys).await.map_err(|e| redis_error("Redis MGET failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn incr_by(&self, key: String, delta: i64) -> Result<Outcome<i64>> {
        run!(self, c => c.incr::<_, _, i64>(key, delta).await.map_err(|e| redis_error("Redis INCRBY failed", &e)))
    }

    #[napi(catch_unwind, ts_return_type = "Promise<Record<string, string>>")]
    pub async fn hgetall(&self, key: String) -> Result<Outcome<HashMap<String, String>>> {
        run!(self, c => c.hgetall::<_, HashMap<String, String>>(key).await.map_err(|e| redis_error("Redis HGETALL failed", &e)))
    }

    /// Atomic single-round-trip fixed-window rate limiter implemented via Lua in Redis (cached
    /// on the server with `EVALSHA`).
    #[napi(catch_unwind, ts_return_type = "Promise<RateLimitResult>")]
    pub async fn rate_limit(
        &self,
        key: String,
        limit: u32,
        window_seconds: u32,
    ) -> Result<Outcome<RateLimitResult>> {
        if limit == 0 || window_seconds == 0 {
            return Ok(Outcome::Err(client_error(
                "REDIS_PARAM",
                "limit and windowSeconds must both be > 0",
            )));
        }
        static SCRIPT: OnceLock<Script> = OnceLock::new();
        let script = SCRIPT.get_or_init(|| Script::new(RATE_LIMIT_LUA));
        run!(self, c => {
            let (count, ttl): (i64, i64) = script
                .key(&key)
                .arg(window_seconds)
                .invoke_async(c)
                .await
                .map_err(|e| redis_error("Redis rateLimit failed", &e))?;
            let limit = i64::from(limit);
            Ok(RateLimitResult {
                allowed: count <= limit,
                count,
                remaining: (limit - count).max(0),
                reset_in_seconds: ttl.max(0),
            })
        })
    }

    /// Execute any raw Redis command (e.g. `["HSET", "user:1", "name", "Alice"]`). Commands that
    /// change per-connection state (`SELECT`, `MULTI`, `WATCH`, `SUBSCRIBE`, `MONITOR`, `AUTH`,
    /// `CLIENT SETNAME`, ...) are rejected with `REDIS_BLOCKED_COMMAND`. Values that are not valid
    /// UTF-8 reject with `REDIS_BINARY`; use `commandBuffer` for those.
    #[napi(catch_unwind, ts_return_type = "Promise<any>")]
    pub async fn command(&self, args: Vec<String>) -> Result<Outcome<Reply>> {
        self.run_command(args.into_iter().map(String::into_bytes).collect(), false)
            .await
    }

    /// Like `command`, but arguments may be Buffers and string replies come back as Buffers.
    #[napi(catch_unwind, ts_return_type = "Promise<any>")]
    pub async fn command_buffer(
        &self,
        #[napi(ts_arg_type = "Array<string | Buffer>")] args: Vec<Either<String, Buffer>>,
    ) -> Result<Outcome<Reply>> {
        self.run_command(to_bytes(args), true).await
    }

    /// Execute a batch of commands in a single network round trip. By default the first failing
    /// command rejects the call (`commandIndex` tells which); with `ignoreErrors` failures appear
    /// as `Error` objects in the result array. With `atomic` the batch runs in `MULTI`/`EXEC`.
    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn pipeline(
        &self,
        commands: Vec<Vec<String>>,
        options: Option<RedisPipelineOptions>,
    ) -> Result<Outcome<Reply>> {
        let atomic = options.as_ref().and_then(|o| o.atomic).unwrap_or(false);
        let ignore_errors = options
            .as_ref()
            .and_then(|o| o.ignore_errors)
            .unwrap_or(false);
        if commands.is_empty() {
            return Ok(Outcome::from(Reply::new(
                RedisValue::Array(Vec::new()),
                false,
            )));
        }
        let mut pipe = redis::pipe();
        pipe.ignore_errors();
        if atomic {
            pipe.atomic();
        }
        for (idx, args) in commands.iter().enumerate() {
            let bytes: Vec<Vec<u8>> = args.iter().map(|a| a.as_bytes().to_vec()).collect();
            if bytes.is_empty() {
                return Ok(Outcome::Err(
                    client_error("REDIS_PARAM", format!("Pipeline command {idx} is empty"))
                        .with_prop("commandIndex", idx.to_string()),
                ));
            }
            if let Some(err) = blocked_error(&bytes) {
                return Ok(Outcome::Err(err.with_prop("commandIndex", idx.to_string())));
            }
            pipe.add_command(build_cmd(&bytes));
        }
        run!(self, c => {
            let results: Vec<RedisValue> = pipe
                .query_async(c)
                .await
                .map_err(|e| redis_error("Redis pipeline failed", &e))?;
            if !ignore_errors {
                if let Some((idx, e)) = results.iter().enumerate().find_map(|(i, v)| match v {
                    RedisValue::ServerError(e) => Some((i, e)),
                    _ => None,
                }) {
                    return Err(
                        server_error(&format!("Pipeline command {idx} ({}) failed", commands[idx][0]), e)
                            .with_prop("commandIndex", idx.to_string()),
                    );
                }
            }
            Reply::new(RedisValue::Array(results), false)
        })
    }

    /// Iterate keys with `SCAN` without loading them all at once: call `next()` until it resolves
    /// to `null`. Batches may be empty and may repeat a key (SCAN guarantees).
    #[napi(catch_unwind)]
    pub fn scan(&self, options: Option<RedisScanOptions>) -> RedisScanner {
        RedisScanner {
            pool: self.pool.clone(),
            cursor: Mutex::new(Some(0)),
            pattern: options.as_ref().and_then(|o| o.pattern.clone()),
            count: options
                .as_ref()
                .and_then(|o| o.count)
                .unwrap_or(DEFAULT_SCAN_COUNT),
            key_type: options.and_then(|o| o.key_type),
        }
    }

    /// Subscribe to channels (and optionally glob `patterns`) on a dedicated connection. The
    /// callback gets `(err, message)`; an `err` means the subscription connection was lost and no
    /// more messages will arrive. `await subscription.ready()` to know SUBSCRIBE was confirmed, and
    /// call `subscription.close()` to stop (the process stays alive while a subscription is open).
    #[napi(catch_unwind)]
    pub fn subscribe(
        &self,
        channels: Vec<String>,
        #[napi(ts_arg_type = "(err: Error | null, message: RedisMessage) => void")]
        callback: ThreadsafeFunction<RedisMessage, ErrorStrategy::CalleeHandled>,
        patterns: Option<Vec<String>>,
    ) -> Result<RedisSubscription> {
        let patterns = patterns.unwrap_or_default();
        if channels.is_empty() && patterns.is_empty() {
            return Err(Error::from_reason(
                "subscribe needs at least one channel or pattern",
            ));
        }
        let client = self.client.clone();
        let (ready_tx, ready_rx) = oneshot::channel::<RedisResult<()>>();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        spawn(subscription_task(
            client, channels, patterns, callback, ready_tx, stop_rx,
        ));
        Ok(RedisSubscription {
            ready: Mutex::new(Some(ready_rx)),
            stop: std::sync::Mutex::new(Some(stop_tx)),
        })
    }

    /// Close the connection pool and release idle connections.
    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}

impl RedisClient {
    async fn run_command(&self, args: Vec<Vec<u8>>, binary: bool) -> Result<Outcome<Reply>> {
        if args.is_empty() {
            return Ok(Outcome::Err(client_error(
                "REDIS_PARAM",
                "Redis command args cannot be empty",
            )));
        }
        if let Some(err) = blocked_error(&args) {
            return Ok(Outcome::Err(err));
        }
        let name = String::from_utf8_lossy(&args[0]).into_owned();
        let cmd = build_cmd(&args);
        run!(self, c => {
            let value: RedisValue = cmd
                .query_async(c)
                .await
                .map_err(|e| redis_error(&format!("Redis command '{name}' failed"), &e))?;
            Reply::new(value, binary)
        })
    }
}

async fn subscription_task(
    client: Client,
    channels: Vec<String>,
    patterns: Vec<String>,
    callback: ThreadsafeFunction<RedisMessage, ErrorStrategy::CalleeHandled>,
    ready: oneshot::Sender<RedisResult<()>>,
    mut stop: oneshot::Receiver<()>,
) {
    let setup = async {
        let mut pubsub = client
            .get_async_pubsub()
            .await
            .map_err(|e| redis_error("Redis subscribe failed", &e))?;
        for channel in &channels {
            pubsub
                .subscribe(channel)
                .await
                .map_err(|e| redis_error("Redis SUBSCRIBE failed", &e))?;
        }
        for pattern in &patterns {
            pubsub
                .psubscribe(pattern)
                .await
                .map_err(|e| redis_error("Redis PSUBSCRIBE failed", &e))?;
        }
        Ok::<_, CodedError>(pubsub)
    };
    let mut pubsub = match setup.await {
        Ok(p) => p,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));

    let mut stream = pubsub.on_message();
    loop {
        let next = stream.next();
        futures::pin_mut!(next);
        match future::select(&mut stop, next).await {
            future::Either::Left(_) => break,
            future::Either::Right((Some(msg), _)) => {
                let delivered = match msg.get_payload::<String>() {
                    Ok(payload) => Ok(RedisMessage {
                        channel: msg.get_channel_name().to_owned(),
                        pattern: msg.get_pattern::<String>().ok(),
                        payload,
                    }),
                    Err(_) => Err(Error::from_reason(format!(
                        "Message on '{}' is not valid UTF-8 and was dropped",
                        msg.get_channel_name()
                    ))),
                };
                callback.call(delivered, ThreadsafeFunctionCallMode::NonBlocking);
            }
            future::Either::Right((None, _)) => {
                callback.call(
                    Err(Error::from_reason("Redis subscription connection closed")),
                    ThreadsafeFunctionCallMode::NonBlocking,
                );
                break;
            }
        }
    }
}

/// An active pub/sub subscription (see `RedisClient.subscribe`).
#[napi]
pub struct RedisSubscription {
    ready: Mutex<Option<oneshot::Receiver<RedisResult<()>>>>,
    stop: std::sync::Mutex<Option<oneshot::Sender<()>>>,
}

#[napi]
impl RedisSubscription {
    /// Resolves once the server confirmed every SUBSCRIBE / PSUBSCRIBE; rejects if it failed.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn ready(&self) -> Result<Outcome<()>> {
        let rx = self.ready.lock().await.take();
        let result = match rx {
            Some(rx) => rx.await.unwrap_or_else(|_| {
                Err(client_error(
                    "REDIS_CONNECTION",
                    "Subscription task ended before it was ready",
                ))
            }),
            None => Ok(()),
        };
        Ok(result.into())
    }

    /// Stop the subscription and release its connection.
    #[napi(catch_unwind)]
    pub fn close(&self) {
        if let Ok(mut guard) = self.stop.lock() {
            guard.take();
        }
    }
}

/// Cursor over `SCAN` results (see `RedisClient.scan`).
#[napi]
pub struct RedisScanner {
    pool: Pool,
    /// `None` once the server returned cursor 0 and the last batch was handed out.
    cursor: Mutex<Option<u64>>,
    pattern: Option<String>,
    count: u32,
    key_type: Option<String>,
}

#[napi]
impl RedisScanner {
    /// The next batch of keys, or `null` when the scan is complete.
    #[napi(catch_unwind, ts_return_type = "Promise<string[] | null>")]
    pub async fn next(&self) -> Result<Outcome<Option<Vec<String>>>> {
        let mut cursor = self.cursor.lock().await;
        let Some(current) = *cursor else {
            return Ok(Outcome::Ok(None));
        };
        let result: RedisResult<(u64, Vec<String>)> = async {
            let mut conn = self.pool.get().await.map_err(pool_error)?;
            let mut cmd = redis::cmd("SCAN");
            cmd.arg(current);
            if let Some(pattern) = &self.pattern {
                cmd.arg("MATCH").arg(pattern);
            }
            cmd.arg("COUNT").arg(self.count);
            if let Some(key_type) = &self.key_type {
                cmd.arg("TYPE").arg(key_type);
            }
            cmd.query_async(&mut *conn)
                .await
                .map_err(|e| redis_error("Redis SCAN failed", &e))
        }
        .await;
        Ok(match result {
            Ok((next, keys)) => {
                *cursor = (next != 0).then_some(next);
                Outcome::Ok(Some(keys))
            }
            Err(e) => Outcome::Err(e),
        })
    }
}
