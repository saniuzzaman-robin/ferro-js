use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use deadpool_postgres::{Config, Pool, PoolConfig, Runtime};
use futures::stream::{self, StreamExt};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{NoTls, Row};
use uuid::Uuid;

const DEFAULT_BATCH_CONCURRENCY: usize = 16;

#[napi(object)]
pub struct PgPoolOptions {
    /// Maximum number of pooled PostgreSQL connections (default: 16).
    pub max_size: Option<u32>,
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

enum OwnedParam {
    Null,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Json(serde_json::Value),
}

fn convert_params(params: Option<Vec<serde_json::Value>>) -> Vec<OwnedParam> {
    let Some(list) = params else {
        return Vec::new();
    };
    list.into_iter()
        .map(|v| match v {
            serde_json::Value::Null => OwnedParam::Null,
            serde_json::Value::Bool(b) => OwnedParam::Bool(b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    OwnedParam::I64(i)
                } else if let Some(f) = n.as_f64() {
                    OwnedParam::F64(f)
                } else {
                    OwnedParam::String(n.to_string())
                }
            }
            serde_json::Value::String(s) => OwnedParam::String(s),
            other => OwnedParam::Json(other),
        })
        .collect()
}

fn param_refs(owned: &[OwnedParam]) -> Vec<&(dyn ToSql + Sync)> {
    const NULL_OPT: Option<String> = None;
    owned
        .iter()
        .map(|p| match p {
            OwnedParam::Null => &NULL_OPT as &(dyn ToSql + Sync),
            OwnedParam::Bool(b) => b as &(dyn ToSql + Sync),
            OwnedParam::I64(i) => i as &(dyn ToSql + Sync),
            OwnedParam::F64(f) => f as &(dyn ToSql + Sync),
            OwnedParam::String(s) => s as &(dyn ToSql + Sync),
            OwnedParam::Json(j) => j as &(dyn ToSql + Sync),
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
            .map(|v| serde_json::Value::Array(v.into_iter().map(serde_json::Value::String).collect()))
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

    let owned = convert_params(params);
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
/// with automatic prepared-statement caching and parallel batch execution.
#[napi]
pub struct PgPool {
    pool: Pool,
}

#[napi]
impl PgPool {
    /// Create a PostgreSQL connection pool from a connection URL (`postgres://...`).
    #[napi(factory)]
    pub fn connect(url: String, options: Option<PgPoolOptions>) -> Result<Self> {
        let mut cfg = Config::new();
        cfg.url = Some(url);
        if let Some(max_size) = options.and_then(|o| o.max_size) {
            if max_size == 0 {
                return Err(Error::from_reason("maxSize must be > 0"));
            }
            cfg.pool = Some(PoolConfig::new(max_size as usize));
        }

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1), NoTls)
            .map_err(|e| Error::from_reason(format!("Failed to create Postgres pool: {e}")))?;

        Ok(Self { pool })
    }

    #[napi]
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

    /// Execute a parameterized query with prepared-statement caching and return JSON rows.
    #[napi]
    pub async fn query(
        &self,
        sql: String,
        params: Option<Vec<serde_json::Value>>,
    ) -> Result<PgQueryResult> {
        run_query(&self.pool, &sql, params).await
    }

    /// Execute a parameterized statement (INSERT/UPDATE/DELETE) and return affected row count.
    #[napi]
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

        let owned = convert_params(params);
        let refs = param_refs(&owned);

        let affected = client
            .execute(&stmt, &refs)
            .await
            .map_err(|e| Error::from_reason(format!("Postgres execute error: {e}")))?;

        Ok(affected as i64)
    }

    /// Execute multiple queries concurrently across pooled connections on Tokio, preserving order.
    #[napi]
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
}
