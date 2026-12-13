//! Redis reply -> JS conversion (RESP2 and RESP3).
//!
//! | Redis | JS |
//! |---|---|
//! | nil | `null` |
//! | integer | `number` (`BigInt` outside +-(2^53 - 1)) |
//! | bulk / simple / verbatim string | `string` (or `Buffer` for the `*Buffer` methods) |
//! | double | `number` (`"inf"`/`"-inf"`/`"nan"` as strings) |
//! | boolean | `boolean` |
//! | big number | decimal `string` |
//! | array / set / push | `Array` |
//! | map | plain object (keys stringified) |
//! | per-command server error (pipelines) | `Error` with `.code` |

use deadpool_redis::redis::Value;
use ferro_core::CodedError;
use napi::bindgen_prelude::*;
use napi::{JsUnknown, NapiRaw};

use crate::error::{client_error, server_error, RedisResult};

/// Largest integer a JS number represents exactly.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub struct Reply {
    value: Value,
    binary: bool,
}

impl Reply {
    /// Wrap a reply. In string mode, rejects non-UTF-8 bulk strings up front (instead of
    /// corrupting them) so conversion to JS cannot fail later.
    pub fn new(value: Value, binary: bool) -> RedisResult<Self> {
        if !binary {
            check_utf8(&value)?;
        }
        Ok(Self { value, binary })
    }
}

fn check_utf8(value: &Value) -> RedisResult<()> {
    match value {
        Value::BulkString(bytes) if std::str::from_utf8(bytes).is_err() => Err(client_error(
            "REDIS_BINARY",
            "Redis returned a value that is not valid UTF-8; use commandBuffer() / getBuffer() to read it as a Buffer",
        )),
        Value::Array(items) | Value::Set(items) => items.iter().try_for_each(check_utf8),
        Value::Push { data, .. } => data.iter().try_for_each(check_utf8),
        Value::Map(pairs) => pairs
            .iter()
            .try_for_each(|(k, v)| check_utf8(k).and_then(|()| check_utf8(v))),
        Value::Attribute { data, .. } => check_utf8(data),
        _ => Ok(()),
    }
}

fn key_string(key: &Value) -> String {
    match key {
        Value::BulkString(b) => String::from_utf8_lossy(b).into_owned(),
        Value::SimpleString(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Okay => "OK".to_owned(),
        other => format!("{other:?}"),
    }
}

fn convert(env: &Env, value: Value, binary: bool) -> Result<JsUnknown> {
    Ok(match value {
        Value::Nil => env.get_null()?.into_unknown(),
        Value::Int(i) if i.unsigned_abs() <= MAX_SAFE_INTEGER as u64 => {
            env.create_double(i as f64)?.into_unknown()
        }
        Value::Int(i) => env.create_bigint_from_i64(i)?.into_unknown()?,
        Value::BulkString(bytes) if binary => env
            .create_buffer_with_data(bytes)?
            .into_raw()
            .into_unknown(),
        Value::BulkString(bytes) => env
            .create_string(&String::from_utf8_lossy(&bytes))?
            .into_unknown(),
        Value::SimpleString(s) => env.create_string(&s)?.into_unknown(),
        Value::Okay => env.create_string("OK")?.into_unknown(),
        Value::Boolean(b) => env.get_boolean(b)?.into_unknown(),
        Value::Double(f) if f.is_finite() => env.create_double(f)?.into_unknown(),
        Value::Double(f) => env
            .create_string(if f.is_nan() {
                "nan"
            } else if f > 0.0 {
                "inf"
            } else {
                "-inf"
            })?
            .into_unknown(),
        Value::VerbatimString { text, .. } => env.create_string(&text)?.into_unknown(),
        Value::BigNumber(n) => env
            .create_string(&String::from_utf8_lossy(&n))?
            .into_unknown(),
        Value::Array(items) | Value::Set(items) => array(env, items, binary)?,
        Value::Push { data, .. } => array(env, data, binary)?,
        Value::Map(pairs) => {
            let mut obj = env.create_object()?;
            for (k, v) in pairs {
                obj.set_named_property(&key_string(&k), convert(env, v, binary)?)?;
            }
            obj.into_unknown()
        }
        Value::Attribute { data, .. } => convert(env, *data, binary)?,
        Value::ServerError(e) => {
            let err: CodedError = server_error("Redis command failed", &e);
            err.to_js_object(env)?.into_unknown()
        }
        other => env.create_string(&format!("{other:?}"))?.into_unknown(),
    })
}

fn array(env: &Env, items: Vec<Value>, binary: bool) -> Result<JsUnknown> {
    let mut arr = env.create_array_with_length(items.len())?;
    for (i, item) in items.into_iter().enumerate() {
        arr.set_element(i as u32, convert(env, item, binary)?)?;
    }
    Ok(arr.into_unknown())
}

impl ToNapiValue for Reply {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        // SAFETY: `env` is the live env passed to `to_napi_value` on the JS thread.
        let env = unsafe { Env::from_raw(env) };
        let js = convert(&env, val.value, val.binary)?;
        Ok(unsafe { js.raw() })
    }
}

impl TypeName for Reply {
    fn type_name() -> &'static str {
        "any"
    }

    fn value_type() -> ValueType {
        ValueType::Unknown
    }
}
