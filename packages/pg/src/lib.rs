use std::sync::Arc;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use deadpool_postgres::{Config, Pool, PoolConfig, Runtime};
use futures::stream::{self, StreamExt};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rustls::{ClientConfig, RootCertStore};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{NoTls, Row};
use tokio_postgres_rustls::MakeRustlsConnect;
use uuid::Uuid;

const DEFAULT_BATCH_CONCURRENCY: usize = 16;

#[napi(object)]
pub struct PgPoolOptions {
    /// Maximum number of pooled PostgreSQL connections (default: 16).
    pub max_size: Option<u32>,
    /// Enable rustls TLS (auto-detected if URL contains `sslmode=require|verify-ca|verify-full`).
    pub tls: Option<bool>,
}

#[napi(object)]
pub struct PgQueryResult {
    pub rows: Vec<serde_json::Value>,
    pub row_count: u32,
}

#[napi(object)]
pub struct PgBatchQuery {
    pub sql: String,
    pub params: Option<Vec<serde_json::Value>>,
}

#[napi(object)]
pub struct PgBatchOptions {
    /// Max concurrent queries across pooled connections (default: 16).
    pub concurrency: Option<u32>,
}

/// Strongly-typed parameter value coerced to match the exact Postgres parameter OID from `stmt.params()`.
enum TypedParam {
    Null,
    Bool(bool),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    String(String),
    Uuid(Uuid),
    TimestampTz(DateTime<Utc>),
    Timestamp(NaiveDateTime),
    Date(NaiveDate),
    Json(serde_json::Value),
    TextArray(Vec<String>),
    I32Array(Vec<i32>),
    I64Array(Vec<i64>),
    Bytes(Vec<u8>),
}

fn coerce_param(
    value: serde_json::Value,
    expected: Option<&Type>,
    idx: usize,
) -> Result<TypedParam> {
    if value.is_null() {
        return Ok(TypedParam::Null);
    }

    match expected {
        Some(&Type::BOOL) => match value {
            serde_json::Value::Bool(b) => Ok(TypedParam::Bool(b)),
            other => Err(Error::from_reason(format!(
                "Parameter ${} expects boolean, got {other}",
                idx + 1
            ))),
        },
        Some(&Type::INT2) => value
            .as_i64()
            .and_then(|v| i16::try_from(v).ok())
            .map(TypedParam::I16)
            .ok_or_else(|| Error::from_reason(format!("Parameter ${} expects int2", idx + 1))),
        Some(&Type::INT4) => value
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .map(TypedParam::I32)
            .ok_or_else(|| Error::from_reason(format!("Parameter ${} expects int4", idx + 1))),
        Some(&Type::INT8) => value
            .as_i64()
            .map(TypedParam::I64)
            .ok_or_else(|| Error::from_reason(format!("Parameter ${} expects int8", idx + 1))),
        Some(&Type::FLOAT4) => value
            .as_f64()
            .map(|v| TypedParam::F32(v as f32))
            .ok_or_else(|| Error::from_reason(format!("Parameter ${} expects float4", idx + 1))),
        Some(&Type::FLOAT8) => value
            .as_f64()
            .map(TypedParam::F64)
            .ok_or_else(|| Error::from_reason(format!("Parameter ${} expects float8", idx + 1))),
        Some(&Type::UUID) => {
            let s = value.as_str().ok_or_else(|| {
                Error::from_reason(format!("Parameter ${} expects UUID string", idx + 1))
            })?;
            let u = Uuid::parse_str(s).map_err(|e| {
                Error::from_reason(format!("Parameter ${} invalid UUID '{s}': {e}", idx + 1))
            })?;
            Ok(TypedParam::Uuid(u))
        }
        Some(&Type::TIMESTAMPTZ) => {
            let s = value.as_str().ok_or_else(|| {
                Error::from_reason(format!(
                    "Parameter ${} expects ISO-8601 timestamptz string",
                    idx + 1
                ))
            })?;
            let dt = DateTime::parse_from_rfc3339(s)
                .map(|d| d.with_timezone(&Utc))
                .map_err(|e| {
                    Error::from_reason(format!(
                        "Parameter ${} invalid timestamptz '{s}': {e}",
                        idx + 1
                    ))
                })?;
            Ok(TypedParam::TimestampTz(dt))
        }
        Some(&Type::TIMESTAMP) => {
            let s = value.as_str().ok_or_else(|| {
                Error::from_reason(format!(
                    "Parameter ${} expects ISO timestamp string",
                    idx + 1
                ))
            })?;
            let dt = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
                .or_else(|_| DateTime::parse_from_rfc3339(s).map(|d| d.naive_utc()))
                .map_err(|e| {
                    Error::from_reason(format!(
                        "Parameter ${} invalid timestamp '{s}': {e}",
                        idx + 1
                    ))
                })?;
            Ok(TypedParam::Timestamp(dt))
        }
        Some(&Type::DATE) => {
            let s = value.as_str().ok_or_else(|| {
                Error::from_reason(format!(
                    "Parameter ${} expects YYYY-MM-DD date string",
                    idx + 1
                ))
            })?;
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|e| {
                Error::from_reason(format!("Parameter ${} invalid date '{s}': {e}", idx + 1))
            })?;
            Ok(TypedParam::Date(d))
        }
        Some(&Type::JSON) | Some(&Type::JSONB) => Ok(TypedParam::Json(value)),
        Some(&Type::TEXT_ARRAY) | Some(&Type::VARCHAR_ARRAY) => {
            let arr = value.as_array().ok_or_else(|| {
                Error::from_reason(format!("Parameter ${} expects string array", idx + 1))
            })?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(
                    item.as_str()
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| item.to_string()),
                );
            }
            Ok(TypedParam::TextArray(out))
        }
        Some(&Type::INT4_ARRAY) => {
            let arr = value.as_array().ok_or_else(|| {
                Error::from_reason(format!("Parameter ${} expects int4 array", idx + 1))
            })?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let n = item
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or_else(|| {
                        Error::from_reason(format!(
                            "Parameter ${} array element must be int4",
                            idx + 1
                        ))
                    })?;
                out.push(n);
            }
            Ok(TypedParam::I32Array(out))
        }
        Some(&Type::INT8_ARRAY) => {
            let arr = value.as_array().ok_or_else(|| {
                Error::from_reason(format!("Parameter ${} expects int8 array", idx + 1))
            })?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let n = item.as_i64().ok_or_else(|| {
                    Error::from_reason(format!("Parameter ${} array element must be int8", idx + 1))
                })?;
                out.push(n);
            }
            Ok(TypedParam::I64Array(out))
        }
        Some(&Type::BYTEA) => {
            if let Some(arr) = value.as_array() {
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    let b = item
                        .as_u64()
                        .and_then(|v| u8::try_from(v).ok())
                        .ok_or_else(|| {
                            Error::from_reason(format!(
                                "Parameter ${} bytea expects byte array",
                                idx + 1
                            ))
                        })?;
                    out.push(b);
                }
                Ok(TypedParam::Bytes(out))
            } else if let Some(s) = value.as_str() {
                Ok(TypedParam::Bytes(s.as_bytes().to_vec()))
            } else {
                Err(Error::from_reason(format!(
                    "Parameter ${} expects bytea array or string",
                    idx + 1
                )))
            }
        }
        _ => match value {
            serde_json::Value::Bool(b) => Ok(TypedParam::Bool(b)),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Ok(TypedParam::I64(i))
                } else if let Some(f) = n.as_f64() {
                    Ok(TypedParam::F64(f))
                } else {
                    Ok(TypedParam::String(n.to_string()))
                }
            }
            serde_json::Value::String(s) => Ok(TypedParam::String(s)),
            other => Ok(TypedParam::Json(other)),
        },
    }
}

fn convert_params(
    params: Option<Vec<serde_json::Value>>,
    expected_types: &[Type],
) -> Result<Vec<TypedParam>> {
    let Some(list) = params else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for (idx, v) in list.into_iter().enumerate() {
        out.push(coerce_param(v, expected_types.get(idx), idx)?);
    }
    Ok(out)
}

fn param_refs(owned: &[TypedParam]) -> Vec<&(dyn ToSql + Sync)> {
    const NULL_OPT: Option<String> = None;
    owned
        .iter()
        .map(|p| match p {
            TypedParam::Null => &NULL_OPT as &(dyn ToSql + Sync),
            TypedParam::Bool(b) => b as &(dyn ToSql + Sync),
            TypedParam::I16(i) => i as &(dyn ToSql + Sync),
            TypedParam::I32(i) => i as &(dyn ToSql + Sync),
            TypedParam::I64(i) => i as &(dyn ToSql + Sync),
            TypedParam::F32(f) => f as &(dyn ToSql + Sync),
            TypedParam::F64(f) => f as &(dyn ToSql + Sync),
            TypedParam::String(s) => s as &(dyn ToSql + Sync),
            TypedParam::Uuid(u) => u as &(dyn ToSql + Sync),
            TypedParam::TimestampTz(dt) => dt as &(dyn ToSql + Sync),
            TypedParam::Timestamp(dt) => dt as &(dyn ToSql + Sync),
            TypedParam::Date(d) => d as &(dyn ToSql + Sync),
            TypedParam::Json(j) => j as &(dyn ToSql + Sync),
            TypedParam::TextArray(v) => v as &(dyn ToSql + Sync),
            TypedParam::I32Array(v) => v as &(dyn ToSql + Sync),
            TypedParam::I64Array(v) => v as &(dyn ToSql + Sync),
            TypedParam::Bytes(b) => b as &(dyn ToSql + Sync),
        })
        .collect()
}

fn cell_to_json(row: &Row, idx: usize) -> serde_json::Value {
    let col_type = row.columns()[idx].type_();
    match *col_type {
        Type::BOOL => row
            .try_get::<_, Option<bool>>(idx)
            .ok()
            .flatten()
            .map(serde_json::Value::Bool)
            .unwrap_or(serde_json::Value::Null),
        Type::INT2 => row
            .try_get::<_, Option<i16>>(idx)
            .ok()
            .flatten()
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Null),
        Type::INT4 => row
            .try_get::<_, Option<i32>>(idx)
            .ok()
            .flatten()
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Null),
        Type::INT8 => row
            .try_get::<_, Option<i64>>(idx)
            .ok()
            .flatten()
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Null),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(idx)
            .ok()
            .flatten()
            .and_then(|f| serde_json::Number::from_f64(f64::from(f)))
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(idx)
            .ok()
            .flatten()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Type::JSON | Type::JSONB => row
            .try_get::<_, Option<serde_json::Value>>(idx)
            .ok()
            .flatten()
            .unwrap_or(serde_json::Value::Null),
        Type::UUID => row
            .try_get::<_, Option<Uuid>>(idx)
            .ok()
            .flatten()
            .map(|u| serde_json::Value::String(u.to_string()))
            .unwrap_or(serde_json::Value::Null),
        Type::TIMESTAMPTZ => row
            .try_get::<_, Option<DateTime<Utc>>>(idx)
            .ok()
            .flatten()
            .map(|dt| serde_json::Value::String(dt.to_rfc3339()))
            .unwrap_or(serde_json::Value::Null),
        Type::TIMESTAMP => row
            .try_get::<_, Option<NaiveDateTime>>(idx)
            .ok()
            .flatten()
            .map(|dt| serde_json::Value::String(dt.to_string()))
            .unwrap_or(serde_json::Value::Null),
        Type::DATE => row
            .try_get::<_, Option<NaiveDate>>(idx)
            .ok()
            .flatten()
            .map(|d| serde_json::Value::String(d.to_string()))
            .unwrap_or(serde_json::Value::Null),
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY => row
            .try_get::<_, Option<Vec<String>>>(idx)
            .ok()
            .flatten()
            .map(|v| {
                serde_json::Value::Array(v.into_iter().map(serde_json::Value::String).collect())
            })
            .unwrap_or(serde_json::Value::Null),
        Type::INT4_ARRAY => row
            .try_get::<_, Option<Vec<i32>>>(idx)
            .ok()
            .flatten()
            .map(|v| serde_json::Value::Array(v.into_iter().map(serde_json::Value::from).collect()))
            .unwrap_or(serde_json::Value::Null),
        Type::INT8_ARRAY => row
            .try_get::<_, Option<Vec<i64>>>(idx)
            .ok()
            .flatten()
            .map(|v| serde_json::Value::Array(v.into_iter().map(serde_json::Value::from).collect()))
            .unwrap_or(serde_json::Value::Null),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(idx)
            .ok()
            .flatten()
            .map(|bytes| {
                serde_json::Value::Array(bytes.into_iter().map(serde_json::Value::from).collect())
            })
            .unwrap_or(serde_json::Value::Null),
        _ => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(serde_json::Value::String)
            .unwrap_or(serde_json::Value::Null),
    }
}

fn row_to_json(row: &Row) -> serde_json::Value {
    let cols = row.columns();
    let mut map = serde_json::Map::with_capacity(cols.len());
    for (idx, col) in cols.iter().enumerate() {
        map.insert(col.name().to_owned(), cell_to_json(row, idx));
    }
    serde_json::Value::Object(map)
}

fn build_rustls_connector() -> Result<MakeRustlsConnect> {
    // rustls 0.23.48 deprecated the ring provider (no post-quantum key exchange); the
    // replacement is aws-lc-rs, which needs cmake/NASM in every build target. Revisit in the pg phase.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::from_reason(format!("Failed to configure rustls TLS: {e}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(config))
}

fn url_wants_tls(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("sslmode=require")
        || lower.contains("sslmode=verify-ca")
        || lower.contains("sslmode=verify-full")
}

async fn run_query(
    pool: &Pool,
    sql: &str,
    params: Option<Vec<serde_json::Value>>,
) -> Result<PgQueryResult> {
    let client = pool
        .get()
        .await
        .map_err(|e| Error::from_reason(format!("Postgres pool error: {e}")))?;

    let stmt = client
        .prepare_cached(sql)
        .await
        .map_err(|e| Error::from_reason(format!("Postgres prepare error: {e}")))?;

    let owned = convert_params(params, stmt.params())?;
    let refs = param_refs(&owned);

    let rows = client
        .query(&stmt, &refs)
        .await
        .map_err(|e| Error::from_reason(format!("Postgres query error: {e}")))?;

    let json_rows: Vec<serde_json::Value> = rows.iter().map(row_to_json).collect();
    let row_count = json_rows.len() as u32;
    Ok(PgQueryResult {
        rows: json_rows,
        row_count,
    })
}

/// Multi-threaded pooled PostgreSQL client backed by `tokio-postgres` + `deadpool-postgres`
/// with rustls TLS, automatic prepared-statement caching, exact binary-type parameter coercion,
/// atomic transactions, and parallel batch execution.
#[napi]
pub struct PgPool {
    pool: Pool,
}

#[napi]
impl PgPool {
    /// Create a PostgreSQL connection pool from a `postgres://` URL.
    #[napi(factory, catch_unwind)]
    pub fn connect(url: String, options: Option<PgPoolOptions>) -> Result<Self> {
        let use_tls = options
            .as_ref()
            .and_then(|o| o.tls)
            .unwrap_or_else(|| url_wants_tls(&url));

        let mut cfg = Config::new();
        cfg.url = Some(url);
        if let Some(max_size) = options.and_then(|o| o.max_size) {
            if max_size == 0 {
                return Err(Error::from_reason("maxSize must be > 0"));
            }
            cfg.pool = Some(PoolConfig::new(max_size as usize));
        }

        let pool = if use_tls {
            cfg.create_pool(Some(Runtime::Tokio1), build_rustls_connector()?)
        } else {
            cfg.create_pool(Some(Runtime::Tokio1), NoTls)
        }
        .map_err(|e| Error::from_reason(format!("Failed to create Postgres pool: {e}")))?;

        Ok(Self { pool })
    }

    #[napi(catch_unwind)]
    pub async fn ping(&self) -> Result<bool> {
        let client = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Postgres pool error: {e}")))?;
        client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| Error::from_reason(format!("Postgres ping failed: {e}")))?;
        Ok(true)
    }

    #[napi(catch_unwind)]
    pub async fn query(
        &self,
        sql: String,
        params: Option<Vec<serde_json::Value>>,
    ) -> Result<PgQueryResult> {
        run_query(&self.pool, &sql, params).await
    }

    #[napi(catch_unwind)]
    pub async fn execute(
        &self,
        sql: String,
        params: Option<Vec<serde_json::Value>>,
    ) -> Result<i64> {
        let client = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Postgres pool error: {e}")))?;
        let stmt = client
            .prepare_cached(&sql)
            .await
            .map_err(|e| Error::from_reason(format!("Postgres prepare error: {e}")))?;

        let owned = convert_params(params, stmt.params())?;
        let refs = param_refs(&owned);

        let affected = client
            .execute(&stmt, &refs)
            .await
            .map_err(|e| Error::from_reason(format!("Postgres execute error: {e}")))?;

        Ok(affected as i64)
    }

    /// Execute a list of SQL statements atomically inside a single database transaction
    /// (`BEGIN` ... `COMMIT`, with automatic `ROLLBACK` on any error).
    #[napi(catch_unwind)]
    pub async fn transaction(&self, queries: Vec<PgBatchQuery>) -> Result<Vec<PgQueryResult>> {
        let mut client = self
            .pool
            .get()
            .await
            .map_err(|e| Error::from_reason(format!("Postgres pool error: {e}")))?;
        let tx = client
            .transaction()
            .await
            .map_err(|e| Error::from_reason(format!("Postgres BEGIN failed: {e}")))?;

        let mut results = Vec::with_capacity(queries.len());
        for q in queries {
            let stmt = tx
                .prepare_cached(&q.sql)
                .await
                .map_err(|e| Error::from_reason(format!("Postgres prepare error: {e}")))?;
            let owned = convert_params(q.params, stmt.params())?;
            let refs = param_refs(&owned);
            let rows = tx.query(&stmt, &refs).await.map_err(|e| {
                Error::from_reason(format!("Postgres transaction query error: {e}"))
            })?;
            let json_rows: Vec<serde_json::Value> = rows.iter().map(row_to_json).collect();
            let row_count = json_rows.len() as u32;
            results.push(PgQueryResult {
                rows: json_rows,
                row_count,
            });
        }

        tx.commit()
            .await
            .map_err(|e| Error::from_reason(format!("Postgres COMMIT failed: {e}")))?;

        Ok(results)
    }

    /// Execute multiple read/independent queries concurrently across pooled connections on Tokio.
    #[napi(catch_unwind)]
    pub async fn query_batch(
        &self,
        queries: Vec<PgBatchQuery>,
        options: Option<PgBatchOptions>,
    ) -> Result<Vec<PgQueryResult>> {
        let concurrency = options
            .and_then(|o| o.concurrency)
            .map(|c| c as usize)
            .unwrap_or(DEFAULT_BATCH_CONCURRENCY)
            .clamp(1, 256);

        let pool = self.pool.clone();
        let indexed: Vec<Result<(usize, PgQueryResult)>> =
            stream::iter(queries.into_iter().enumerate())
                .map(|(idx, q)| {
                    let pool = pool.clone();
                    async move {
                        let res = run_query(&pool, &q.sql, q.params).await?;
                        Ok((idx, res))
                    }
                })
                .buffer_unordered(concurrency)
                .collect()
                .await;

        let mut pairs = Vec::with_capacity(indexed.len());
        for item in indexed {
            pairs.push(item?);
        }
        pairs.sort_unstable_by_key(|(idx, _)| *idx);
        Ok(pairs.into_iter().map(|(_, res)| res).collect())
    }

    /// Close the connection pool and release idle connections.
    #[napi(catch_unwind)]
    pub fn close(&self) {
        self.pool.close();
    }
}
