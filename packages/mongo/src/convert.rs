//! JS <-> BSON conversion.
//!
//! Inputs arrive as Extended JSON built by `ferro_core::ExtendedJson` (`Date` -> `$date`,
//! `BigInt` -> `$numberLong`, `Buffer` -> `$binary`), and users can also pass explicit Extended JSON
//! such as `{ "$oid": "..." }`. Results are returned in one of three `resultFormat`s.

use ferro_core::ExtendedJson;
use mongodb::bson::{Bson, Document};
use napi::bindgen_prelude::*;
use napi::{JsUnknown, NapiRaw};

use crate::error::{invalid, MongoResult};

/// Largest integer a JS number represents exactly.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// How BSON values are returned to JS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ResultFormat {
    /// MongoDB Extended JSON as the driver serializes it: `{ "$oid": ... }`, `{ "$date": { "$numberLong": ... } }`;
    /// int32/int64/double are plain numbers (default).
    #[default]
    Extended,
    /// Relaxed Extended JSON: like `extended`, but dates are ISO-8601 strings (`{ "$date": "2026-..." }`).
    Relaxed,
    /// Plain JS values: `ObjectId` -> hex string, `DateTime` -> `Date`, `Binary` -> `Buffer`,
    /// `Decimal128` -> string, int64 outside the safe range -> `BigInt`.
    Native,
}

impl ResultFormat {
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("extended") => Ok(Self::Extended),
            Some("relaxed") => Ok(Self::Relaxed),
            Some("native") => Ok(Self::Native),
            Some(other) => Err(Error::from_reason(format!(
                "Invalid resultFormat '{other}' (expected 'extended', 'relaxed' or 'native')"
            ))),
        }
    }
}

pub fn to_bson(value: ExtendedJson, label: &str) -> MongoResult<Bson> {
    Bson::try_from(value.0).map_err(|e| invalid(format!("Invalid MongoDB {label}: {e}")))
}

pub fn to_doc(value: ExtendedJson, label: &str) -> MongoResult<Document> {
    match to_bson(value, label)? {
        Bson::Document(d) => Ok(d),
        other => Err(invalid(format!(
            "MongoDB {label} must be an object, got {:?}",
            other.element_type()
        ))),
    }
}

/// `undefined` / `null` -> empty document.
pub fn opt_doc(value: Option<ExtendedJson>, label: &str) -> MongoResult<Document> {
    match value {
        None | Some(ExtendedJson(serde_json::Value::Null)) => Ok(Document::new()),
        Some(v) => to_doc(v, label),
    }
}

pub fn docs(values: Vec<ExtendedJson>, label: &str) -> MongoResult<Vec<Document>> {
    values.into_iter().map(|v| to_doc(v, label)).collect()
}

/// A BSON value on its way to JS.
pub struct MongoValue {
    pub value: Bson,
    pub format: ResultFormat,
}

impl MongoValue {
    pub fn new(value: Bson, format: ResultFormat) -> Self {
        Self { value, format }
    }

    pub fn docs(docs: Vec<Document>, format: ResultFormat) -> Self {
        Self::new(
            Bson::Array(docs.into_iter().map(Bson::Document).collect()),
            format,
        )
    }
}

fn native(env: &Env, value: Bson) -> Result<JsUnknown> {
    Ok(match value {
        Bson::Double(f) => env.create_double(f)?.into_unknown(),
        Bson::String(s) | Bson::Symbol(s) | Bson::JavaScriptCode(s) => {
            env.create_string(&s)?.into_unknown()
        }
        Bson::Boolean(b) => env.get_boolean(b)?.into_unknown(),
        Bson::Null | Bson::Undefined => env.get_null()?.into_unknown(),
        Bson::Int32(i) => env.create_int32(i)?.into_unknown(),
        Bson::Int64(i) if i.unsigned_abs() <= MAX_SAFE_INTEGER as u64 => {
            env.create_double(i as f64)?.into_unknown()
        }
        Bson::Int64(i) => env.create_bigint_from_i64(i)?.into_unknown()?,
        Bson::ObjectId(o) => env.create_string(&o.to_hex())?.into_unknown(),
        Bson::DateTime(dt) => env
            .create_date(dt.timestamp_millis() as f64)?
            .into_unknown(),
        Bson::Decimal128(d) => env.create_string(&d.to_string())?.into_unknown(),
        Bson::Binary(b) => env
            .create_buffer_with_data(b.bytes)?
            .into_raw()
            .into_unknown(),
        Bson::Array(items) => {
            let mut arr = env.create_array_with_length(items.len())?;
            for (i, item) in items.into_iter().enumerate() {
                arr.set_element(i as u32, native(env, item)?)?;
            }
            arr.into_unknown()
        }
        Bson::Document(doc) => {
            let mut obj = env.create_object()?;
            for (key, item) in doc {
                obj.set_named_property(&key, native(env, item)?)?;
            }
            obj.into_unknown()
        }
        Bson::Timestamp(t) => {
            let mut obj = env.create_object()?;
            obj.set_named_property("t", t.time)?;
            obj.set_named_property("i", t.increment)?;
            obj.into_unknown()
        }
        Bson::RegularExpression(r) => {
            let mut obj = env.create_object()?;
            obj.set_named_property("pattern", r.pattern)?;
            obj.set_named_property("options", r.options)?;
            obj.into_unknown()
        }
        // JavaScriptCodeWithScope, DbPointer, MinKey, MaxKey: no JS equivalent, use Extended JSON.
        other => env.to_js_value(&other.into_relaxed_extjson())?,
    })
}

impl ToNapiValue for MongoValue {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        // SAFETY: `env` is the live env passed to `to_napi_value` on the JS thread.
        let env = unsafe { Env::from_raw(env) };
        let js = match val.format {
            ResultFormat::Extended => {
                let json = serde_json::to_value(&val.value).map_err(|e| {
                    Error::from_reason(format!("Failed to convert BSON to JSON: {e}"))
                })?;
                env.to_js_value(&json)?
            }
            ResultFormat::Relaxed => env.to_js_value(&val.value.into_relaxed_extjson())?,
            ResultFormat::Native => native(&env, val.value)?,
        };
        Ok(unsafe { js.raw() })
    }
}

// `#[napi(object)]` structs need both directions; results are only ever produced by this crate.
impl FromNapiValue for MongoValue {
    unsafe fn from_napi_value(_env: sys::napi_env, _val: sys::napi_value) -> Result<Self> {
        Err(Error::from_reason("MongoValue is output-only"))
    }
}

impl TypeName for MongoValue {
    fn type_name() -> &'static str {
        "any"
    }

    fn value_type() -> ValueType {
        ValueType::Unknown
    }
}

impl ValidateNapiValue for MongoValue {}
