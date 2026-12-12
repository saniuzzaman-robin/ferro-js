mod error;
mod params;
mod values;

use std::sync::Arc;
use std::time::Duration;

use deadpool_postgres::{
    Client, Config, GenericClient, ManagerConfig, Object, Pool, PoolConfig, RecyclingMethod,
    Runtime, SslMode, Timeouts,
};
use ferro_core::{CodedError, Json, Outcome};
use futures::lock::Mutex;
use futures::stream::{self, StreamExt, TryStreamExt};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use tokio_postgres::{NoTls, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::error::{db_error, pool_error, PgResult};
use crate::params::{convert_params, param_refs};
use crate::values::{row_to_js, BigIntMode, PgRow, PgValue};

const DEFAULT_MAX_SIZE: usize = 16;
const DEFAULT_BATCH_CONCURRENCY: usize = 16;
const MAX_BATCH_CONCURRENCY: usize = 256;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_POOL_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_RECYCLE_TIMEOUT_MS: u64 = 5_000;
const DEFAULT_STATEMENT_CACHE_SIZE: usize = 512;

#[napi(object)]
pub struct PgPoolOptions {
    /// Maximum number of pooled PostgreSQL connections (default: 16).
    pub max_size: Option<u32>,
    /// Use TLS (rustls) and refuse to connect without it. Also enabled by `sslmode=require`,
    /// `verify-ca` or `verify-full` in the URL; the certificate chain and host name are always verified.
    pub tls: Option<bool>,
    /// PEM-encoded CA certificate(s) to trust in addition to the bundled Mozilla roots.
    pub ca: Option<String>,
    /// Also trust the operating system's certificate store (default: false).
    pub use_system_certs: Option<bool>,
    /// Give up opening a new connection after this many ms (default: 10000; 0 disables).
    pub connect_timeout_ms: Option<u32>,
    /// Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables).
    pub pool_timeout_ms: Option<u32>,
    /// Give up health-checking a recycled connection after this many ms (default: 5000; 0 disables).
    pub recycle_timeout_ms: Option<u32>,
    /// Server-side `statement_timeout` for every connection, in ms (default: server setting).
    pub statement_timeout_ms: Option<u32>,
    /// Prepared statements cached per connection; the cache is cleared when it grows past this
    /// (default: 512).
    pub statement_cache_size: Option<u32>,
    /// How `int8` / `bigint` columns are returned: `"number"` (default; throws for values outside
    /// +-(2^53 - 1)), `"string"` or `"bigint"`.
    #[napi(ts_type = "'number' | 'string' | 'bigint'")]
    pub bigint_mode: Option<String>,
}

#[napi(object)]
pub struct PgQueryResult {
    #[napi(ts_type = "Array<Record<string, any>>")]
    pub rows: Vec<PgRow>,
    /// Rows returned, or rows affected for `INSERT` / `UPDATE` / `DELETE` without `RETURNING`.
    pub row_count: u32,
}

#[napi(object)]
pub struct PgBatchQuery {
    pub sql: String,
    #[napi(ts_type = "any[]")]
    pub params: Option<Vec<Json>>,
}

#[napi(object)]
pub struct PgBatchOptions {
    /// Max concurrent queries across pooled connections (default: 16, maximum: 256).
    pub concurrency: Option<u32>,
}

fn ms(value: Option<u32>, default: u64) -> Option<Duration> {
    match value {
        Some(0) => None,
        Some(v) => Some(Duration::from_millis(u64::from(v))),
        None => Some(Duration::from_millis(default)),
    }
}

fn to_row_count(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Run one statement on `client` and return its rows plus the server-reported row count.
/// `decode` skips building JS rows (used by `execute`).
async fn run_query<C: GenericClient>(
    client: &C,
    sql: &str,
    params: Option<Vec<Json>>,
    mode: BigIntMode,
    decode: bool,
) -> PgResult<(Vec<PgRow>, u64)> {
    let stmt = client
        .prepare_cached(sql)
        .await
        .map_err(|e| db_error("Postgres prepare error", &e))?;
    let owned = convert_params(params, stmt.params())?;
    let refs = param_refs(&owned);
    let stream = client
        .query_raw(&stmt, refs.iter().copied())
        .await
        .map_err(|e| db_error("Postgres query error", &e))?;
    futures::pin_mut!(stream);

    let mut rows = Vec::new();
    let mut seen: u64 = 0;
    while let Some(row) = stream
        .try_next()
        .await
        .map_err(|e| db_error("Postgres query error", &e))?
    {
        seen += 1;
        if decode {
            rows.push(row_to_js(&row, mode)?);
        }
    }
    Ok((rows, stream.rows_affected().unwrap_or(seen)))
}

async fn run_for_result<C: GenericClient>(
    client: &C,
    sql: &str,
    params: Option<Vec<Json>>,
    mode: BigIntMode,
) -> PgResult<PgQueryResult> {
    let (rows, affected) = run_query(client, sql, params, mode, true).await?;
    Ok(PgQueryResult {
        rows,
        row_count: to_row_count(affected),
    })
}

fn build_rustls_connector(ca: Option<&str>, system_certs: bool) -> Result<MakeRustlsConnect> {
    // rustls 0.23.48 deprecated the ring provider (no post-quantum key exchange). The replacement,
    // aws-lc-rs, needs cmake/NASM on every build target, so this stays on ring for now.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    if let Some(pem) = ca {
        let mut added = 0;
        for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let cert = cert.map_err(|e| Error::from_reason(format!("Invalid `ca` PEM: {e}")))?;
            roots
                .add(cert)
                .map_err(|e| Error::from_reason(format!("Invalid `ca` certificate: {e}")))?;
            added += 1;
        }
        if added == 0 {
            return Err(Error::from_reason(
                "`ca` contains no PEM certificates (expected -----BEGIN CERTIFICATE-----)",
            ));
        }
    }
    if system_certs {
        let loaded = rustls_native_certs::load_native_certs();
        if loaded.certs.is_empty() && !loaded.errors.is_empty() {
            return Err(Error::from_reason(format!(
                "Failed to load system certificates: {}",
                loaded.errors[0]
            )));
        }
        // Individual unparsable system certs are skipped, like every other TLS client does.
        roots.add_parsable_certificates(loaded.certs);
    }

    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::from_reason(format!("Failed to configure rustls TLS: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(config))
}

/// `tokio-postgres` only knows `sslmode=disable|prefer|require`. Rewrite `verify-ca` /
/// `verify-full` to `require` (the rustls connector always verifies chain and host name) and report
/// whether the URL asks for TLS.
fn normalize_url(url: &str) -> (String, bool) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), false);
    };
    let mut wants_tls = false;
    let params: Vec<String> = query
        .split('&')
        .map(|param| match param.split_once('=') {
            Some((key, value)) if key.eq_ignore_ascii_case("sslmode") => {
                let value = value.to_ascii_lowercase();
                if matches!(value.as_str(), "require" | "verify-ca" | "verify-full") {
                    wants_tls = true;
                    format!("{key}=require")
                } else {
                    param.to_owned()
                }
            }
            _ => param.to_owned(),
        })
        .collect();
    (format!("{base}?{}", params.join("&")), wants_tls)
}

/// Multi-threaded pooled PostgreSQL client backed by `tokio-postgres` + `deadpool-postgres`
/// with rustls TLS, automatic prepared-statement caching, exact binary-type parameter coercion,
/// atomic transactions, and parallel batch execution.
///
/// Failed calls reject with an `Error` whose `.code` is the SQLSTATE (e.g. `"23505"`) for database
/// errors, or a `PG_*` code (`PG_POOL_TIMEOUT`, `PG_CLIENT`, `PG_PARAM`, `PG_DECODE`, ...), plus
/// `detail` / `constraint` / `table` / ... when the server provides them.
#[napi]
pub struct PgPool {
    pool: Pool,
    bigint_mode: BigIntMode,
    statement_cache_size: usize,
}

impl PgPool {
    async fn checkout(&self) -> PgResult<Client> {
        let client = self.pool.get().await.map_err(pool_error)?;
        if client.statement_cache.size() > self.statement_cache_size {
            client.statement_cache.clear();
        }
        Ok(client)
    }
}

#[napi]
impl PgPool {
    /// Create a PostgreSQL connection pool from a `postgres://` URL.
    #[napi(factory, catch_unwind)]
    pub fn connect(url: String, options: Option<PgPoolOptions>) -> Result<Self> {
        let opts = options.as_ref();
        let max_size = opts
            .and_then(|o| o.max_size)
            .map_or(DEFAULT_MAX_SIZE, |v| v as usize);
        if max_size == 0 {
            return Err(Error::from_reason("maxSize must be > 0"));
        }
        let bigint_mode = BigIntMode::parse(opts.and_then(|o| o.bigint_mode.as_deref()))?;
        let statement_cache_size = opts
            .and_then(|o| o.statement_cache_size)
            .map_or(DEFAULT_STATEMENT_CACHE_SIZE, |v| v as usize);

        let (url, url_tls) = normalize_url(&url);
        let tls_option = opts.and_then(|o| o.tls);
        let use_tls = tls_option.unwrap_or(url_tls);
        let connect_timeout = ms(
            opts.and_then(|o| o.connect_timeout_ms),
            DEFAULT_CONNECT_TIMEOUT_MS,
        );

        let mut cfg = Config::new();
        cfg.url = Some(url);
        cfg.connect_timeout = connect_timeout;
        if tls_option == Some(true) {
            cfg.ssl_mode = Some(SslMode::Require);
        }
        if let Some(timeout) = opts.and_then(|o| o.statement_timeout_ms) {
            cfg.options = Some(format!("-c statement_timeout={timeout}"));
        }
        cfg.manager = Some(ManagerConfig {
            recycling_method: RecyclingMethod::Verified,
        });
        let mut pool_cfg = PoolConfig::new(max_size);
        pool_cfg.timeouts = Timeouts {
            wait: ms(
                opts.and_then(|o| o.pool_timeout_ms),
                DEFAULT_POOL_TIMEOUT_MS,
            ),
            create: connect_timeout,
            recycle: ms(
                opts.and_then(|o| o.recycle_timeout_ms),
                DEFAULT_RECYCLE_TIMEOUT_MS,
            ),
        };
        cfg.pool = Some(pool_cfg);

        let pool = if use_tls {
            let connector = build_rustls_connector(
                opts.and_then(|o| o.ca.as_deref()),
                opts.and_then(|o| o.use_system_certs).unwrap_or(false),
            )?;
            cfg.create_pool(Some(Runtime::Tokio1), connector)
        } else {
            cfg.create_pool(Some(Runtime::Tokio1), NoTls)
        }
        .map_err(|e| Error::from_reason(format!("Failed to create Postgres pool: {e}")))?;

        Ok(Self {
            pool,
            bigint_mode,
            statement_cache_size,
        })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn ping(&self) -> Result<Outcome<bool>> {
        let result = async {
            let client = self.checkout().await?;
            client
                .simple_query("SELECT 1")
                .await
                .map_err(|e| db_error("Postgres ping failed", &e))?;
            Ok(true)
        }
        .await;
        Ok(result.into())
    }

    #[napi(catch_unwind, ts_return_type = "Promise<PgQueryResult>")]
    pub async fn query(
        &self,
        sql: String,
        #[napi(ts_arg_type = "any[] | undefined | null")] params: Option<Vec<Json>>,
    ) -> Result<Outcome<PgQueryResult>> {
        let result = async {
            let client = self.checkout().await?;
            run_for_result(&client, &sql, params, self.bigint_mode).await
        }
        .await;
        Ok(result.into())
    }

    /// Run a statement and return the number of affected rows.
    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn execute(
        &self,
        sql: String,
        #[napi(ts_arg_type = "any[] | undefined | null")] params: Option<Vec<Json>>,
    ) -> Result<Outcome<i64>> {
        let result = async {
            let client = self.checkout().await?;
            let (_, affected) = run_query(&client, &sql, params, self.bigint_mode, false).await?;
            Ok(i64::try_from(affected).unwrap_or(i64::MAX))
        }
        .await;
        Ok(result.into())
    }

    /// Execute a list of SQL statements atomically inside a single database transaction
    /// (`BEGIN` ... `COMMIT`, with automatic `ROLLBACK` on any error). The error names the
    /// failing statement (`queryIndex`).
    #[napi(catch_unwind, ts_return_type = "Promise<Array<PgQueryResult>>")]
    pub async fn transaction(
        &self,
        queries: Vec<PgBatchQuery>,
    ) -> Result<Outcome<Vec<PgQueryResult>>> {
        let result = async {
            let mut client = self.checkout().await?;
            let tx = client
                .transaction()
                .await
                .map_err(|e| db_error("Postgres BEGIN failed", &e))?;
            let mut results = Vec::with_capacity(queries.len());
            for (idx, q) in queries.into_iter().enumerate() {
                let res = run_for_result(&tx, &q.sql, q.params, self.bigint_mode)
                    .await
                    .map_err(|e| in_query(e, idx))?;
                results.push(res);
            }
            tx.commit()
                .await
                .map_err(|e| db_error("Postgres COMMIT failed", &e))?;
            Ok(results)
        }
        .await;
        Ok(result.into())
    }

    /// Execute multiple read/independent queries concurrently across pooled connections on Tokio.
    /// The error names the first failing query (`queryIndex`).
    #[napi(catch_unwind, ts_return_type = "Promise<Array<PgQueryResult>>")]
    pub async fn query_batch(
        &self,
        queries: Vec<PgBatchQuery>,
        options: Option<PgBatchOptions>,
    ) -> Result<Outcome<Vec<PgQueryResult>>> {
        let concurrency = options
            .and_then(|o| o.concurrency)
            .map_or(DEFAULT_BATCH_CONCURRENCY, |c| c as usize)
            .clamp(1, MAX_BATCH_CONCURRENCY);

        let outcomes: Vec<(usize, PgResult<PgQueryResult>)> =
            stream::iter(queries.into_iter().enumerate())
                .map(|(idx, q)| async move {
                    let res = async {
                        let client = self.checkout().await?;
                        run_for_result(&client, &q.sql, q.params, self.bigint_mode).await
                    }
                    .await;
                    (idx, res.map_err(|e| in_query(e, idx)))
                })
                .buffer_unordered(concurrency)
                .collect()
                .await;

        let mut ordered = Vec::with_capacity(outcomes.len());
        let mut first_error: Option<(usize, CodedError)> = None;
        for (idx, res) in outcomes {
            match res {
                Ok(r) => ordered.push((idx, r)),
                Err(e) if first_error.as_ref().is_none_or(|(i, _)| idx < *i) => {
                    first_error = Some((idx, e));
                }
                Err(_) => {}
            }
        }
        if let Some((_, e)) = first_error {
            return Ok(Outcome::Err(e));
        }
        ordered.sort_unstable_by_key(|(idx, _)| *idx);
        Ok(Outcome::Ok(ordered.into_iter().map(|(_, r)| r).collect()))
    }

    /// Run SQL through the simple query protocol: no parameters, multiple `;`-separated statements
    /// allowed, and every value comes back as a string (or `null`). Returns one result per statement.
    #[napi(catch_unwind, ts_return_type = "Promise<Array<PgQueryResult>>")]
    pub async fn simple_query(&self, sql: String) -> Result<Outcome<Vec<PgQueryResult>>> {
        let result = async {
            let client = self.checkout().await?;
            let messages = client
                .simple_query(&sql)
                .await
                .map_err(|e| db_error("Postgres simple query error", &e))?;
            let mut results = Vec::new();
            let mut rows = Vec::new();
            for message in messages {
                match message {
                    SimpleQueryMessage::Row(row) => {
                        let cells = row
                            .columns()
                            .iter()
                            .enumerate()
                            .map(|(i, col)| {
                                let value = row.get(i).map_or(serde_json::Value::Null, |s| {
                                    serde_json::Value::String(s.to_owned())
                                });
                                (col.name().to_owned(), PgValue::Json(value))
                            })
                            .collect();
                        rows.push(PgRow(cells));
                    }
                    SimpleQueryMessage::CommandComplete(n) => results.push(PgQueryResult {
                        rows: std::mem::take(&mut rows),
                        row_count: to_row_count(n),
                    }),
                    _ => {}
                }
            }
            Ok(results)
        }
        .await;
        Ok(result.into())
    }

    /// Run one or more `;`-separated statements (migrations, DDL) without parameters or results.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn batch_execute(&self, sql: String) -> Result<Outcome<()>> {
        let result = async {
            let client = self.checkout().await?;
            client
                .batch_execute(&sql)
                .await
                .map_err(|e| db_error("Postgres batch execute error", &e))
        }
        .await;
        Ok(result.into())
    }

    /// Start an interactive transaction on a dedicated connection. Call `commit()` or `rollback()`
    /// when done; a transaction that is garbage-collected unfinished discards its connection (the
    /// server rolls it back) instead of returning it to the pool.
    #[napi(catch_unwind, ts_return_type = "Promise<PgTransaction>")]
    pub async fn begin(&self) -> Result<Outcome<PgTransaction>> {
        let result = async {
            let client = self.checkout().await?;
            client
                .batch_execute("BEGIN")
                .await
                .map_err(|e| db_error("Postgres BEGIN failed", &e))?;
            Ok(PgTransaction {
                inner: Arc::new(Mutex::new(TxState {
                    client: Some(client),
                    finished: false,
                })),
                bigint_mode: self.bigint_mode,
            })
        }
        .await;
        Ok(result.into())
    }

    /// Close the connection pool and release idle connections.
    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}

fn in_query(e: CodedError, idx: usize) -> CodedError {
    CodedError {
        message: format!("Query {idx} failed: {}", e.message),
        ..e
    }
    .with_prop("queryIndex", idx.to_string())
}

struct TxState {
    client: Option<Client>,
    finished: bool,
}

impl Drop for TxState {
    fn drop(&mut self) {
        // An unfinished transaction must not go back to the pool still open: detach the
        // connection so it is closed and the server rolls the transaction back.
        if let (Some(client), false) = (self.client.take(), self.finished) {
            drop(Object::take(client));
        }
    }
}

/// An open transaction pinned to one pooled connection (see `PgPool.begin()`).
#[napi]
pub struct PgTransaction {
    inner: Arc<Mutex<TxState>>,
    bigint_mode: BigIntMode,
}

fn finished_error() -> CodedError {
    CodedError::new(
        "PG_TX_FINISHED",
        "Transaction already committed or rolled back",
    )
}

#[napi]
impl PgTransaction {
    #[napi(catch_unwind, ts_return_type = "Promise<PgQueryResult>")]
    pub async fn query(
        &self,
        sql: String,
        #[napi(ts_arg_type = "any[] | undefined | null")] params: Option<Vec<Json>>,
    ) -> Result<Outcome<PgQueryResult>> {
        let inner = self.inner.clone();
        let mode = self.bigint_mode;
        let result = async {
            let state = inner.lock().await;
            let client = state.client.as_ref().ok_or_else(finished_error)?;
            run_for_result(client, &sql, params, mode).await
        }
        .await;
        Ok(result.into())
    }

    /// Run a statement inside the transaction and return the number of affected rows.
    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn execute(
        &self,
        sql: String,
        #[napi(ts_arg_type = "any[] | undefined | null")] params: Option<Vec<Json>>,
    ) -> Result<Outcome<i64>> {
        let inner = self.inner.clone();
        let mode = self.bigint_mode;
        let result = async {
            let state = inner.lock().await;
            let client = state.client.as_ref().ok_or_else(finished_error)?;
            let (_, affected) = run_query(client, &sql, params, mode, false).await?;
            Ok(i64::try_from(affected).unwrap_or(i64::MAX))
        }
        .await;
        Ok(result.into())
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn commit(&self) -> Result<Outcome<()>> {
        Ok(self.finish("COMMIT").await.into())
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn rollback(&self) -> Result<Outcome<()>> {
        Ok(self.finish("ROLLBACK").await.into())
    }
}

impl PgTransaction {
    async fn finish(&self, statement: &str) -> PgResult<()> {
        let inner = self.inner.clone();
        let mut state = inner.lock().await;
        let client = state.client.take().ok_or_else(finished_error)?;
        match client.batch_execute(statement).await {
            Ok(()) => {
                state.finished = true;
                // `client` goes back to the pool here, outside any transaction.
                Ok(())
            }
            Err(e) => {
                // COMMIT can fail (deferred constraints, serialization); the connection is then in
                // an unknown state, so discard it rather than pooling it.
                drop(Object::take(client));
                state.finished = true;
                Err(db_error(&format!("Postgres {statement} failed"), &e))
            }
        }
    }
}
