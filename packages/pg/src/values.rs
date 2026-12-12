//! Postgres row -> JS object conversion.
//!
//! Every supported column type maps to one JS type; anything else is an error telling the caller
//! to cast it in SQL, instead of silently turning into `null`.

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use napi::bindgen_prelude::*;
use napi::NapiRaw;
use rust_decimal::Decimal;
use serde_json::Value;
use tokio_postgres::types::{FromSql, Kind, Type};
use tokio_postgres::Row;
use uuid::Uuid;

use crate::error::{bad_value, PgResult};
use crate::params::{decode_error, RawInet, RawInterval, RawText};

/// Largest integer a JS number represents exactly.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// How `int8` values are returned to JS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BigIntMode {
    /// A JS number; values beyond +-(2^53 - 1) fail instead of losing precision (default).
    #[default]
    Number,
    /// A decimal string, always.
    String,
    /// A JS `BigInt`, always.
    BigInt,
}

impl BigIntMode {
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("number") => Ok(Self::Number),
            Some("string") => Ok(Self::String),
            Some("bigint") => Ok(Self::BigInt),
            Some(other) => Err(Error::from_reason(format!(
                "Invalid bigintMode '{other}' (expected 'number', 'string' or 'bigint')"
            ))),
        }
    }
}

pub enum PgValue {
    Json(Value),
    Bytes(Vec<u8>),
    BigInt(i64),
    BigIntArray(Vec<Option<i64>>),
}

/// One result row; becomes a plain JS object (`bytea` -> `Buffer`, `int8` per `bigintMode`).
pub struct PgRow(pub Vec<(String, PgValue)>);

impl ToNapiValue for PgRow {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        // SAFETY: `env` is the live env passed to `to_napi_value` on the JS thread.
        let env = unsafe { Env::from_raw(env) };
        let mut obj = env.create_object()?;
        for (name, value) in val.0 {
            match value {
                PgValue::Json(v) => obj.set_named_property(&name, v)?,
                PgValue::Bytes(b) => obj.set_named_property(&name, Buffer::from(b))?,
                PgValue::BigInt(i) => {
                    obj.set_named_property(&name, env.create_bigint_from_i64(i)?)?
                }
                PgValue::BigIntArray(items) => {
                    let mut arr = env.create_array_with_length(items.len())?;
                    for (i, item) in items.into_iter().enumerate() {
                        match item {
                            Some(v) => arr.set_element(i as u32, env.create_bigint_from_i64(v)?)?,
                            None => arr.set_element(i as u32, env.get_null()?)?,
                        }
                    }
                    obj.set_named_property(&name, arr)?;
                }
            }
        }
        Ok(unsafe { obj.raw() })
    }
}

// `#[napi(object)]` structs need both directions; rows are only ever produced by this crate.
impl FromNapiValue for PgRow {
    unsafe fn from_napi_value(_env: sys::napi_env, _val: sys::napi_value) -> Result<Self> {
        Err(Error::from_reason("PgRow is output-only"))
    }
}

impl TypeName for PgRow {
    fn type_name() -> &'static str {
        "PgRow"
    }

    fn value_type() -> ValueType {
        ValueType::Object
    }
}

impl ValidateNapiValue for PgRow {}

fn get<'a, T: FromSql<'a>>(row: &'a Row, idx: usize) -> PgResult<Option<T>> {
    let col = &row.columns()[idx];
    row.try_get::<_, Option<T>>(idx)
        .map_err(|e| decode_error(col.name(), col.type_(), &e))
}

fn json<T: Into<Value>>(v: Option<T>) -> PgValue {
    PgValue::Json(v.map_or(Value::Null, Into::into))
}

fn text<T: ToString>(v: Option<T>) -> PgValue {
    PgValue::Json(v.map_or(Value::Null, |v| Value::String(v.to_string())))
}

/// JSON has no NaN/Infinity, so non-finite floats come back as the strings Postgres prints.
fn float(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or_else(
        || {
            Value::String(
                if v.is_nan() {
                    "NaN"
                } else if v > 0.0 {
                    "Infinity"
                } else {
                    "-Infinity"
                }
                .to_owned(),
            )
        },
        Value::Number,
    )
}

fn int8(v: i64, mode: BigIntMode, column: &str) -> PgResult<PgValue> {
    match mode {
        BigIntMode::Number if v.unsigned_abs() > MAX_SAFE_INTEGER => Err(bad_value(format!(
            "int8 value {v} in column '{column}' is outside JavaScript's safe integer range; \
             set bigintMode to 'string' or 'bigint' (or cast it to text in SQL)"
        ))),
        BigIntMode::Number => Ok(PgValue::Json(Value::from(v))),
        BigIntMode::String => Ok(PgValue::Json(Value::String(v.to_string()))),
        BigIntMode::BigInt => Ok(PgValue::BigInt(v)),
    }
}

fn array<T: Into<Value>>(v: Option<Vec<Option<T>>>) -> PgValue {
    PgValue::Json(v.map_or(Value::Null, |items| {
        Value::Array(
            items
                .into_iter()
                .map(|i| i.map_or(Value::Null, Into::into))
                .collect(),
        )
    }))
}

fn cell(row: &Row, idx: usize, mode: BigIntMode) -> PgResult<PgValue> {
    let col = &row.columns()[idx];
    let ty = col.type_();
    Ok(match *ty {
        Type::BOOL => json(get::<bool>(row, idx)?),
        Type::INT2 => json(get::<i16>(row, idx)?),
        Type::INT4 => json(get::<i32>(row, idx)?),
        Type::OID => json(get::<u32>(row, idx)?),
        Type::INT8 => match get::<i64>(row, idx)? {
            Some(v) => int8(v, mode, col.name())?,
            None => PgValue::Json(Value::Null),
        },
        Type::FLOAT4 => {
            PgValue::Json(get::<f32>(row, idx)?.map_or(Value::Null, |v| float(f64::from(v))))
        }
        Type::FLOAT8 => PgValue::Json(get::<f64>(row, idx)?.map_or(Value::Null, float)),
        Type::NUMERIC => text(get::<Decimal>(row, idx)?),
        Type::JSON | Type::JSONB => PgValue::Json(get::<Value>(row, idx)?.unwrap_or(Value::Null)),
        Type::UUID => text(get::<Uuid>(row, idx)?),
        Type::TIMESTAMPTZ => text(get::<DateTime<Utc>>(row, idx)?.map(|d| d.to_rfc3339())),
        Type::TIMESTAMP => text(
            get::<NaiveDateTime>(row, idx)?.map(|d| d.format("%Y-%m-%dT%H:%M:%S%.f").to_string()),
        ),
        Type::DATE => text(get::<NaiveDate>(row, idx)?),
        Type::TIME => text(get::<NaiveTime>(row, idx)?),
        Type::INTERVAL => text(get::<RawInterval>(row, idx)?.map(|i| i.render())),
        Type::INET => text(get::<RawInet>(row, idx)?.map(|i| i.render(false))),
        Type::CIDR => text(get::<RawInet>(row, idx)?.map(|i| i.render(true))),
        Type::BYTEA => get::<Vec<u8>>(row, idx)?.map_or(PgValue::Json(Value::Null), PgValue::Bytes),
        Type::BOOL_ARRAY => array(get::<Vec<Option<bool>>>(row, idx)?),
        Type::INT2_ARRAY => array(get::<Vec<Option<i16>>>(row, idx)?),
        Type::INT4_ARRAY => array(get::<Vec<Option<i32>>>(row, idx)?),
        Type::INT8_ARRAY => match (get::<Vec<Option<i64>>>(row, idx)?, mode) {
            (None, _) => PgValue::Json(Value::Null),
            (Some(items), BigIntMode::BigInt) => PgValue::BigIntArray(items),
            (Some(items), _) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(match item {
                        Some(v) => match int8(v, mode, col.name())? {
                            PgValue::Json(v) => v,
                            _ => Value::Null,
                        },
                        None => Value::Null,
                    });
                }
                PgValue::Json(Value::Array(out))
            }
        },
        Type::FLOAT4_ARRAY => PgValue::Json(get::<Vec<Option<f32>>>(row, idx)?.map_or(
            Value::Null,
            |items| {
                Value::Array(
                    items
                        .into_iter()
                        .map(|i| i.map_or(Value::Null, |f| float(f64::from(f))))
                        .collect(),
                )
            },
        )),
        Type::FLOAT8_ARRAY => PgValue::Json(get::<Vec<Option<f64>>>(row, idx)?.map_or(
            Value::Null,
            |items| {
                Value::Array(
                    items
                        .into_iter()
                        .map(|i| i.map_or(Value::Null, float))
                        .collect(),
                )
            },
        )),
        Type::NUMERIC_ARRAY => array(
            get::<Vec<Option<Decimal>>>(row, idx)?
                .map(|v| v.into_iter().map(|d| d.map(|d| d.to_string())).collect()),
        ),
        Type::UUID_ARRAY => array(
            get::<Vec<Option<Uuid>>>(row, idx)?
                .map(|v| v.into_iter().map(|d| d.map(|d| d.to_string())).collect()),
        ),
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY | Type::BPCHAR_ARRAY => {
            array(get::<Vec<Option<String>>>(row, idx)?)
        }
        _ if <String as FromSql>::accepts(ty) || matches!(ty.kind(), Kind::Enum(_)) => {
            json(get::<RawText>(row, idx)?.map(|t| t.0))
        }
        _ => {
            return Err(bad_value(format!(
                "Unsupported Postgres type '{}' for column '{}'; cast it in SQL (e.g. `{}::text`)",
                ty.name(),
                col.name(),
                col.name()
            )))
        }
    })
}

pub fn row_to_js(row: &Row, mode: BigIntMode) -> PgResult<PgRow> {
    let cols = row.columns();
    let mut out = Vec::with_capacity(cols.len());
    for (idx, col) in cols.iter().enumerate() {
        out.push((col.name().to_owned(), cell(row, idx, mode)?));
    }
    Ok(PgRow(out))
}
