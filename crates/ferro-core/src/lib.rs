//! Internal helpers shared by the ferro-js native packages (not published).
//!
//! `js_to_json` replaces napi's built-in `serde_json::Value` conversion, which
//! panics on `BigInt` (napi 2.16 `todo!()`), recurses without a cycle check
//! (stack overflow on self-referencing objects), turns `Date` into `{}` and
//! represents integers above 2^32 as floats.

use napi::bindgen_prelude::{FromNapiValue, ToNapiValue, TypeName, ValidateNapiValue};
use napi::{
    sys, Env, Error, JsBigInt, JsBuffer, JsDate, JsObject, JsString, JsUnknown, KeyCollectionMode,
    KeyConversion, KeyFilter, NapiRaw, NapiValue, Result, Task, ValueType,
};
use serde_json::{Map, Number, Value};

/// Largest integer a JS number represents exactly (2^53 - 1).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Default nesting limit; deep enough for real documents, shallow enough to
/// keep the native stack safe.
pub const DEFAULT_MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug)]
pub struct JsonOptions {
    /// Maximum object/array nesting depth before conversion fails.
    pub max_depth: usize,
    /// Emit MongoDB Extended JSON for `Date` (`$date`), `BigInt`
    /// (`$numberLong`) and `Buffer` (`$binary`) instead of plain JSON
    /// (ISO string, number-or-string, array of bytes).
    pub extended_json: bool,
}

impl Default for JsonOptions {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_DEPTH,
            extended_json: false,
        }
    }
}

/// Convert an arbitrary JS value into `serde_json::Value` without panicking.
///
/// Follows `JSON.stringify` semantics for values JSON cannot hold:
/// `undefined`, functions and symbols are dropped from objects and become
/// `null` in arrays (and at the top level); `NaN`/`Infinity` become `null`.
/// Cyclic references and nesting deeper than `max_depth` return an error.
pub fn js_to_json(env: &Env, value: JsUnknown, opts: &JsonOptions) -> Result<Value> {
    let mut walker = Walker {
        env,
        opts,
        ancestors: Vec::new(),
        path: Vec::new(),
    };
    Ok(walker.convert(value)?.unwrap_or(Value::Null))
}

/// A JSON value received from JS through [`js_to_json`] (default options).
///
/// Use it instead of `serde_json::Value` for napi inputs, as a function argument
/// or a `#[napi(object)]` field. Annotate it with `#[napi(ts_arg_type = "any")]`
/// / `#[napi(ts_type = "any")]` so the generated `.d.ts` keeps `any`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Json(pub Value);

impl FromNapiValue for Json {
    unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
        let env = Env::from_raw(env);
        let value = JsUnknown::from_raw_unchecked(env.raw(), napi_val);
        js_to_json(&env, value, &JsonOptions::default()).map(Json)
    }
}

impl ToNapiValue for Json {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        Value::to_napi_value(env, val.0)
    }
}

impl TypeName for Json {
    fn type_name() -> &'static str {
        "any"
    }

    fn value_type() -> ValueType {
        ValueType::Unknown
    }
}

// `value_type() == Unknown` makes the default `validate` accept any JS value.
impl ValidateNapiValue for Json {}

/// Like [`Json`], but read with `extended_json: true`: `Date` becomes `{"$date": {"$numberLong": ms}}`,
/// `BigInt` `{"$numberLong": ..}` and `Buffer` `{"$binary": ..}`, so consumers can tell them
/// apart from strings and plain numbers. Output (`ToNapiValue`) is the plain value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtendedJson(pub Value);

impl FromNapiValue for ExtendedJson {
    unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
        let env = Env::from_raw(env);
        let value = JsUnknown::from_raw_unchecked(env.raw(), napi_val);
        let opts = JsonOptions {
            extended_json: true,
            ..JsonOptions::default()
        };
        js_to_json(&env, value, &opts).map(ExtendedJson)
    }
}

impl ToNapiValue for ExtendedJson {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        Value::to_napi_value(env, val.0)
    }
}

impl TypeName for ExtendedJson {
    fn type_name() -> &'static str {
        "any"
    }

    fn value_type() -> ValueType {
        ValueType::Unknown
    }
}

impl ValidateNapiValue for ExtendedJson {}

/// An error whose JS `code` is chosen by the caller (a SQLSTATE, `"ECONNREFUSED"`, ...) instead of
/// napi's fixed `Status` names, plus optional string properties (`detail`, `constraint`, ...).
///
/// napi 2 async exports can only fail with a `Status`-coded `Error`, so return
/// `Result<Outcome<T>>` and put this in `Outcome::Err`: the JS `Error` is built on the JS thread
/// when the promise settles.
#[derive(Clone, Debug)]
pub struct CodedError {
    pub code: String,
    pub message: String,
    pub props: Vec<(&'static str, String)>,
    /// When set, the JS `code` property is this number instead of the `code` string (Mongo's
    /// `11000`); the string stays available for logging and matching in Rust.
    pub numeric_code: Option<i64>,
}

impl CodedError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            props: Vec::new(),
            numeric_code: None,
        }
    }

    /// Expose `code` to JS as a number (the string form is the decimal rendering).
    pub fn numeric(code: i64, message: impl Into<String>) -> Self {
        let mut err = Self::new(code.to_string(), message);
        err.numeric_code = Some(code);
        err
    }

    #[must_use]
    pub fn with_prop(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.props.push((name, value.into()));
        self
    }

    /// Build the JS `Error` object (with `code` and the extra props) without throwing it, e.g. to
    /// place it inside a result array.
    pub fn to_js_object(&self, env: &Env) -> Result<JsObject> {
        let mut obj = env.create_error(Error::from_reason(self.message.clone()))?;
        match self.numeric_code {
            Some(n) => obj.set_named_property("code", env.create_int64(n)?)?,
            None => obj.set_named_property("code", env.create_string(&self.code)?)?,
        }
        for (name, value) in &self.props {
            obj.set_named_property(name, env.create_string(value)?)?;
        }
        Ok(obj)
    }

    fn into_js_error(self, env: sys::napi_env) -> Result<Error> {
        // SAFETY: `env` is the live env handed to `ToNapiValue::to_napi_value` on the JS thread.
        let env = unsafe { Env::from_raw(env) };
        Ok(Error::from(self.to_js_object(&env)?.into_unknown()))
    }
}

impl std::fmt::Display for CodedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

/// Success value or [`CodedError`]; converts to the value, or rejects with a JS `Error` that
/// carries `code` (and any props) when it is turned into a JS value.
pub enum Outcome<T> {
    Ok(T),
    Err(CodedError),
}

impl<T> From<std::result::Result<T, CodedError>> for Outcome<T> {
    fn from(r: std::result::Result<T, CodedError>) -> Self {
        match r {
            Ok(v) => Self::Ok(v),
            Err(e) => Self::Err(e),
        }
    }
}

impl<T: ToNapiValue> ToNapiValue for Outcome<T> {
    unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
        match val {
            Outcome::Ok(v) => T::to_napi_value(env, v),
            Outcome::Err(e) => Err(e.into_js_error(env)?),
        }
    }
}

impl<T: TypeName> TypeName for Outcome<T> {
    fn type_name() -> &'static str {
        T::type_name()
    }

    fn value_type() -> ValueType {
        T::value_type()
    }
}

type BlockingFn<T> = Box<dyn FnOnce() -> Result<T> + Send>;

/// Runs a closure on libuv's thread pool and resolves a JS promise with its result.
///
/// Used for the `*Async` twins of CPU-heavy exports: the argument conversion happens on the JS
/// thread when the function is called, `f` runs off-thread, and the result is converted back on
/// the JS thread. A panic inside `f` becomes a rejection instead of aborting the process.
pub struct BlockingTask<T> {
    f: Option<BlockingFn<T>>,
}

impl<T> BlockingTask<T> {
    pub fn new(f: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        Self {
            f: Some(Box::new(f)),
        }
    }
}

impl<T: Send + ToNapiValue + TypeName + 'static> Task for BlockingTask<T> {
    type Output = T;
    type JsValue = T;

    fn compute(&mut self) -> Result<T> {
        let f = self
            .f
            .take()
            .ok_or_else(|| Error::from_reason("Task already ran"))?;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|payload| {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            Err(Error::from_reason(format!("Native panic: {msg}")))
        })
    }

    fn resolve(&mut self, _env: Env, output: T) -> Result<T> {
        Ok(output)
    }
}

enum Segment {
    Key(String),
    Index(u32),
}

struct Walker<'a> {
    env: &'a Env,
    opts: &'a JsonOptions,
    ancestors: Vec<sys::napi_value>,
    path: Vec<Segment>,
}

impl Walker<'_> {
    fn error(&self, msg: &str) -> Error {
        let mut path = String::from("$");
        for seg in &self.path {
            match seg {
                Segment::Key(k) => {
                    path.push('.');
                    path.push_str(k);
                }
                Segment::Index(i) => path.push_str(&format!("[{i}]")),
            }
        }
        Error::from_reason(format!("{msg} at {path}"))
    }

    /// `Ok(None)` means "no JSON representation" (undefined/function/symbol).
    fn convert(&mut self, value: JsUnknown) -> Result<Option<Value>> {
        let json = match value.get_type()? {
            ValueType::Undefined
            | ValueType::Function
            | ValueType::Symbol
            | ValueType::External
            | ValueType::Unknown => return Ok(None),
            ValueType::Null => Value::Null,
            ValueType::Boolean => Value::Bool(value.coerce_to_bool()?.get_value()?),
            ValueType::Number => number_to_json(value.coerce_to_number()?.get_double()?),
            ValueType::String => {
                Value::String(value.coerce_to_string()?.into_utf8()?.into_owned()?)
            }
            ValueType::BigInt => self.bigint(value)?,
            ValueType::Object => self.object(value)?,
        };
        Ok(Some(json))
    }

    fn bigint(&self, value: JsUnknown) -> Result<Value> {
        // SAFETY: the value's type was checked to be BigInt.
        let big = unsafe { value.cast::<JsBigInt>() };
        let (n, lossless) = big.get_i64()?;
        if self.opts.extended_json {
            if !lossless {
                return Err(self.error("BigInt does not fit in a 64-bit integer"));
            }
            let mut m = Map::new();
            m.insert("$numberLong".into(), Value::String(n.to_string()));
            return Ok(Value::Object(m));
        }
        if lossless {
            Ok(Value::Number(Number::from(n)))
        } else {
            // Out of i64 range: keep every digit as a decimal string.
            Ok(Value::String(
                value.coerce_to_string()?.into_utf8()?.into_owned()?,
            ))
        }
    }

    fn object(&mut self, value: JsUnknown) -> Result<Value> {
        if value.is_date()? {
            // SAFETY: checked with is_date.
            let ms = unsafe { value.cast::<JsDate>() }.value_of()?;
            return Ok(self.date(ms));
        }
        if value.is_buffer()? {
            // SAFETY: checked with is_buffer.
            let buf = unsafe { value.cast::<JsBuffer>() }.into_value()?;
            return Ok(self.bytes(&buf));
        }

        let raw = unsafe { value.raw() };
        if self.ancestors.len() >= self.opts.max_depth {
            return Err(self.error(&format!(
                "Value nested deeper than {} levels",
                self.opts.max_depth
            )));
        }
        for &ancestor in &self.ancestors {
            if strict_equals(self.env, ancestor, raw)? {
                return Err(self.error("Cyclic reference cannot be converted to JSON"));
            }
        }

        self.ancestors.push(raw);
        let result = if value.is_array()? {
            self.array(value)
        } else {
            self.plain_object(value)
        };
        self.ancestors.pop();
        result
    }

    fn array(&mut self, value: JsUnknown) -> Result<Value> {
        // SAFETY: checked with is_array.
        let arr = unsafe { value.cast::<JsObject>() };
        let len = arr.get_array_length()?;
        let mut out = Vec::with_capacity(len as usize);
        for i in 0..len {
            self.path.push(Segment::Index(i));
            let item = self.convert(arr.get_element::<JsUnknown>(i)?)?;
            self.path.pop();
            out.push(item.unwrap_or(Value::Null));
        }
        Ok(Value::Array(out))
    }

    fn plain_object(&mut self, value: JsUnknown) -> Result<Value> {
        // SAFETY: value type is Object.
        let obj = unsafe { value.cast::<JsObject>() };
        let keys = obj.get_all_property_names(
            KeyCollectionMode::OwnOnly,
            KeyFilter::Enumerable,
            KeyConversion::NumbersToStrings,
        )?;
        let len = keys.get_array_length()?;
        let mut out = Map::new();
        for i in 0..len {
            let key = keys.get_element::<JsUnknown>(i)?;
            if key.get_type()? != ValueType::String {
                continue; // symbol keys have no JSON form
            }
            let name = key.coerce_to_string()?.into_utf8()?.into_owned()?;
            let prop = obj.get_property::<JsString, JsUnknown>(self.env.create_string(&name)?)?;
            self.path.push(Segment::Key(name));
            let converted = self.convert(prop)?;
            let Some(Segment::Key(name)) = self.path.pop() else {
                unreachable!("path stack out of sync");
            };
            if let Some(v) = converted {
                out.insert(name, v);
            }
        }
        Ok(Value::Object(out))
    }

    fn date(&self, ms: f64) -> Value {
        if self.opts.extended_json && ms.is_finite() {
            let mut inner = Map::new();
            inner.insert("$numberLong".into(), Value::String((ms as i64).to_string()));
            let mut m = Map::new();
            m.insert("$date".into(), Value::Object(inner));
            return Value::Object(m);
        }
        iso_from_ms(ms).map_or(Value::Null, Value::String)
    }

    fn bytes(&self, bytes: &[u8]) -> Value {
        if self.opts.extended_json {
            let mut inner = Map::new();
            inner.insert("base64".into(), Value::String(base64_encode(bytes)));
            inner.insert("subType".into(), Value::String("00".into()));
            let mut m = Map::new();
            m.insert("$binary".into(), Value::Object(inner));
            return Value::Object(m);
        }
        Value::Array(bytes.iter().map(|&b| Value::from(b)).collect())
    }
}

fn strict_equals(env: &Env, a: sys::napi_value, b: sys::napi_value) -> Result<bool> {
    let mut eq = false;
    // SAFETY: both handles are live values in the current handle scope.
    let status = unsafe { sys::napi_strict_equals(env.raw(), a, b, &mut eq) };
    if status == sys::Status::napi_ok {
        Ok(eq)
    } else {
        Err(Error::from_reason("napi_strict_equals failed"))
    }
}

/// Integral values within ±(2^53-1) become JSON integers (so `as_i64()`
/// works for e.g. 5_000_000_000); NaN/Infinity become `null`.
pub fn number_to_json(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER {
        return Value::Number(Number::from(n as i64));
    }
    Number::from_f64(n).map_or(Value::Null, Value::Number)
}

/// Format epoch milliseconds like JS `Date.prototype.toISOString`.
pub fn iso_from_ms(ms: f64) -> Option<String> {
    // JS Date range is ±8.64e15 ms.
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return None;
    }
    let ms = ms.trunc() as i64;
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{y:+07}")
    };
    Some(format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    ))
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Standard (RFC 4648) base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_matches_js() {
        assert_eq!(iso_from_ms(0.0).unwrap(), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_ms(1_766_656_800_123.0).unwrap(),
            "2025-12-25T10:00:00.123Z"
        );
        assert_eq!(iso_from_ms(-1.0).unwrap(), "1969-12-31T23:59:59.999Z");
        assert_eq!(
            iso_from_ms(951_782_400_000.0).unwrap(),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(
            iso_from_ms(-62_198_755_200_000.0).unwrap(),
            "-000001-01-01T00:00:00.000Z"
        );
        assert_eq!(iso_from_ms(8.64e15).unwrap(), "+275760-09-13T00:00:00.000Z");
        assert!(iso_from_ms(f64::NAN).is_none());
        assert!(iso_from_ms(8.64e15 + 1.0).is_none());
    }

    #[test]
    fn numbers_keep_integer_form() {
        assert_eq!(
            number_to_json(5_000_000_000.0).as_i64(),
            Some(5_000_000_000)
        );
        assert_eq!(number_to_json(-0.0).as_i64(), Some(0));
        assert_eq!(number_to_json(1.5).as_f64(), Some(1.5));
        assert!(number_to_json(9_007_199_254_740_992.0).as_i64().is_none());
        assert_eq!(number_to_json(f64::NAN), Value::Null);
        assert_eq!(number_to_json(f64::INFINITY), Value::Null);
    }

    #[test]
    fn base64_rfc4648_vectors() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (input, want) in cases {
            assert_eq!(base64_encode(input.as_bytes()), want);
        }
    }
}
