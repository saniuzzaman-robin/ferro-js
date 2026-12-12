//! JS value -> Postgres parameter coercion, driven by the exact parameter types the server
//! reported when preparing the statement (so `"5"` binds to `int4`, ISO strings to timestamps,
//! `"12.50"` to `numeric`, and so on).

use std::net::IpAddr;
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use ferro_core::Json;
use rust_decimal::Decimal;
use serde_json::Value;
use tokio_postgres::types::private::BytesMut;
use tokio_postgres::types::{to_sql_checked, FromSql, IsNull, Kind, ToSql, Type};
use uuid::Uuid;

use crate::error::{bad_param, bad_value, PgResult};

type BoxErr = Box<dyn std::error::Error + Sync + Send>;

/// Largest integer a JS number represents exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A SQL `NULL` that binds to any parameter type.
#[derive(Debug)]
pub struct NullParam;

impl ToSql for NullParam {
    fn to_sql(&self, _ty: &Type, _out: &mut BytesMut) -> Result<IsNull, BoxErr> {
        Ok(IsNull::Yes)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// Text sent as-is: `text`/`varchar`/... and user-defined enums (whose binary form is the label).
#[derive(Debug)]
pub struct RawText(pub String);

impl ToSql for RawText {
    fn to_sql(&self, _ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxErr> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        <String as ToSql>::accepts(ty) || matches!(ty.kind(), Kind::Enum(_))
    }

    to_sql_checked!();
}

impl FromSql<'_> for RawText {
    fn from_sql(_ty: &Type, raw: &[u8]) -> Result<Self, BoxErr> {
        Ok(Self(std::str::from_utf8(raw)?.to_owned()))
    }

    fn accepts(ty: &Type) -> bool {
        <String as FromSql>::accepts(ty) || matches!(ty.kind(), Kind::Enum(_))
    }
}

/// `inet` / `cidr` value (`"10.0.0.1"`, `"10.0.0.0/8"`, `"::1"`).
#[derive(Debug)]
pub struct RawInet {
    addr: IpAddr,
    bits: u8,
}

impl RawInet {
    fn max_bits(addr: &IpAddr) -> u8 {
        if addr.is_ipv4() {
            32
        } else {
            128
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let (addr, bits) = match s.trim().split_once('/') {
            Some((a, b)) => (a, Some(b.parse::<u8>().ok()?)),
            None => (s.trim(), None),
        };
        let addr = IpAddr::from_str(addr).ok()?;
        let max = Self::max_bits(&addr);
        let bits = bits.unwrap_or(max);
        (bits <= max).then_some(Self { addr, bits })
    }

    pub fn render(&self, is_cidr: bool) -> String {
        if is_cidr || self.bits != Self::max_bits(&self.addr) {
            format!("{}/{}", self.addr, self.bits)
        } else {
            self.addr.to_string()
        }
    }
}

impl ToSql for RawInet {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxErr> {
        let (family, octets): (u8, Vec<u8>) = match self.addr {
            IpAddr::V4(a) => (2, a.octets().to_vec()),
            IpAddr::V6(a) => (3, a.octets().to_vec()),
        };
        out.extend_from_slice(&[
            family,
            self.bits,
            u8::from(*ty == Type::CIDR),
            octets.len() as u8,
        ]);
        out.extend_from_slice(&octets);
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::INET || *ty == Type::CIDR
    }

    to_sql_checked!();
}

impl FromSql<'_> for RawInet {
    fn from_sql(_ty: &Type, raw: &[u8]) -> Result<Self, BoxErr> {
        if raw.len() < 4 {
            return Err("invalid inet value".into());
        }
        let (family, bits, len) = (raw[0], raw[1], usize::from(raw[3]));
        let octets = raw.get(4..4 + len).ok_or("truncated inet value")?;
        let addr = match (family, len) {
            (2, 4) => IpAddr::from(<[u8; 4]>::try_from(octets)?),
            (3, 16) => IpAddr::from(<[u8; 16]>::try_from(octets)?),
            _ => return Err("unsupported inet address family".into()),
        };
        Ok(Self { addr, bits })
    }

    fn accepts(ty: &Type) -> bool {
        <Self as ToSql>::accepts(ty)
    }
}

/// `interval`, exchanged as an ISO-8601 duration (`"P1Y2M3DT4H5M6.5S"`).
#[derive(Debug, PartialEq)]
pub struct RawInterval {
    months: i32,
    days: i32,
    micros: i64,
}

impl RawInterval {
    /// Parse `[-]P[nY][nM][nW][nD][T[nH][nM][nS]]` (seconds may be fractional).
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        let (negate, s) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let s = s.strip_prefix('P')?;
        let (date, time) = match s.split_once('T') {
            Some((d, t)) => (d, t),
            None => (s, ""),
        };
        if date.is_empty() && time.is_empty() {
            return None;
        }
        let (mut months, mut days, mut micros) = (0i64, 0i64, 0i64);
        for (number, unit) in components(date)? {
            let n: i64 = number.parse().ok()?;
            match unit {
                'Y' => months = months.checked_add(n.checked_mul(12)?)?,
                'M' => months = months.checked_add(n)?,
                'W' => days = days.checked_add(n.checked_mul(7)?)?,
                'D' => days = days.checked_add(n)?,
                _ => return None,
            }
        }
        for (number, unit) in components(time)? {
            let micros_part = match unit {
                'H' => number.parse::<i64>().ok()?.checked_mul(3_600_000_000)?,
                'M' => number.parse::<i64>().ok()?.checked_mul(60_000_000)?,
                'S' => (number.parse::<f64>().ok()? * 1_000_000.0).round() as i64,
                _ => return None,
            };
            micros = micros.checked_add(micros_part)?;
        }
        let sign = if negate { -1 } else { 1 };
        Some(Self {
            months: i32::try_from(months.checked_mul(sign)?).ok()?,
            days: i32::try_from(days.checked_mul(sign)?).ok()?,
            micros: micros.checked_mul(sign)?,
        })
    }

    pub fn render(&self) -> String {
        let (years, months) = (self.months / 12, self.months % 12);
        let mut date = String::new();
        for (value, unit) in [(years, 'Y'), (months, 'M'), (self.days, 'D')] {
            if value != 0 {
                date.push_str(&format!("{value}{unit}"));
            }
        }
        let mut time = String::new();
        if self.micros != 0 {
            let sign = if self.micros < 0 { "-" } else { "" };
            let abs = self.micros.unsigned_abs();
            let (hours, minutes, rest) = (
                abs / 3_600_000_000,
                (abs / 60_000_000) % 60,
                abs % 60_000_000,
            );
            if hours > 0 {
                time.push_str(&format!("{sign}{hours}H"));
            }
            if minutes > 0 {
                time.push_str(&format!("{sign}{minutes}M"));
            }
            if rest > 0 {
                let (secs, frac) = (rest / 1_000_000, rest % 1_000_000);
                if frac == 0 {
                    time.push_str(&format!("{sign}{secs}S"));
                } else {
                    let frac = format!("{frac:06}");
                    time.push_str(&format!("{sign}{secs}.{}S", frac.trim_end_matches('0')));
                }
            }
        }
        match (date.is_empty(), time.is_empty()) {
            (true, true) => "PT0S".to_owned(),
            (_, true) => format!("P{date}"),
            _ => format!("P{date}T{time}"),
        }
    }
}

/// Split `"1Y2M"` into `[("1", 'Y'), ("2", 'M')]`; `None` on stray characters.
fn components(part: &str) -> Option<Vec<(&str, char)>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in part.char_indices() {
        if c.is_ascii_alphabetic() {
            let number = &part[start..i];
            if number.is_empty() {
                return None;
            }
            out.push((number, c));
            start = i + c.len_utf8();
        } else if !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')) {
            return None;
        }
    }
    (start == part.len()).then_some(out)
}

impl ToSql for RawInterval {
    fn to_sql(&self, _ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxErr> {
        out.extend_from_slice(&self.micros.to_be_bytes());
        out.extend_from_slice(&self.days.to_be_bytes());
        out.extend_from_slice(&self.months.to_be_bytes());
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::INTERVAL
    }

    to_sql_checked!();
}

impl FromSql<'_> for RawInterval {
    fn from_sql(_ty: &Type, raw: &[u8]) -> Result<Self, BoxErr> {
        if raw.len() != 16 {
            return Err("invalid interval value".into());
        }
        Ok(Self {
            micros: i64::from_be_bytes(raw[0..8].try_into()?),
            days: i32::from_be_bytes(raw[8..12].try_into()?),
            months: i32::from_be_bytes(raw[12..16].try_into()?),
        })
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::INTERVAL
    }
}

/// A parameter converted to the Rust type that matches what the server expects.
pub enum TypedParam {
    Null,
    Bool(bool),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Text(RawText),
    Uuid(Uuid),
    TimestampTz(DateTime<Utc>),
    Timestamp(NaiveDateTime),
    Date(NaiveDate),
    Time(NaiveTime),
    Decimal(Decimal),
    Oid(u32),
    Json(Value),
    Interval(RawInterval),
    Inet(RawInet),
    Bytes(Vec<u8>),
    BoolArray(Vec<Option<bool>>),
    I16Array(Vec<Option<i16>>),
    I32Array(Vec<Option<i32>>),
    I64Array(Vec<Option<i64>>),
    F32Array(Vec<Option<f32>>),
    F64Array(Vec<Option<f64>>),
    UuidArray(Vec<Option<Uuid>>),
    TextArray(Vec<Option<String>>),
}

fn whole_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| {
            n.as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER)
                .map(|f| f as i64)
        }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn uuid(v: &Value) -> Option<Uuid> {
    Uuid::parse_str(v.as_str()?).ok()
}

/// Convert every element of a JS array; `null` elements stay SQL `NULL`.
fn array_of<T>(
    value: &Value,
    idx: usize,
    what: &str,
    convert: impl Fn(&Value) -> Option<T>,
) -> PgResult<Vec<Option<T>>> {
    let items = value
        .as_array()
        .ok_or_else(|| bad_param(format!("Parameter ${} expects {what} array", idx + 1)))?;
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            if item.is_null() {
                return Ok(None);
            }
            convert(item).map(Some).ok_or_else(|| {
                bad_param(format!(
                    "Parameter ${} array element {i} must be {what}",
                    idx + 1
                ))
            })
        })
        .collect()
}

fn string_param<'a>(value: &'a Value, idx: usize, what: &str) -> PgResult<&'a str> {
    value
        .as_str()
        .ok_or_else(|| bad_param(format!("Parameter ${} expects {what}", idx + 1)))
}

fn parse_timestamp(s: &str, idx: usize) -> PgResult<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
        .or_else(|_| DateTime::parse_from_rfc3339(s).map(|d| d.naive_utc()))
        .map_err(|e| {
            bad_param(format!(
                "Parameter ${} invalid timestamp '{s}': {e}",
                idx + 1
            ))
        })
}

fn parse_decimal(value: &Value, idx: usize) -> PgResult<Decimal> {
    let raw = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => {
            return Err(bad_param(format!(
                "Parameter ${} expects numeric (string or number)",
                idx + 1
            )))
        }
    };
    Decimal::from_str(&raw)
        .or_else(|_| Decimal::from_scientific(&raw))
        .map_err(|e| {
            bad_param(format!(
                "Parameter ${} invalid numeric '{raw}': {e}",
                idx + 1
            ))
        })
}

fn coerce_param(value: Value, expected: Option<&Type>, idx: usize) -> PgResult<TypedParam> {
    if value.is_null() {
        return Ok(TypedParam::Null);
    }
    let n = idx + 1;
    let wrong = |what: &str| bad_param(format!("Parameter ${n} expects {what}, got {value}"));

    let Some(ty) = expected else {
        return Ok(infer_param(value));
    };

    match *ty {
        Type::BOOL => match value {
            Value::Bool(b) => Ok(TypedParam::Bool(b)),
            _ => Err(wrong("boolean")),
        },
        Type::INT2 => whole_i64(&value)
            .and_then(|v| i16::try_from(v).ok())
            .map(TypedParam::I16)
            .ok_or_else(|| wrong("int2")),
        Type::INT4 => whole_i64(&value)
            .and_then(|v| i32::try_from(v).ok())
            .map(TypedParam::I32)
            .ok_or_else(|| wrong("int4")),
        Type::INT8 => whole_i64(&value)
            .map(TypedParam::I64)
            .ok_or_else(|| wrong("int8")),
        Type::OID => whole_i64(&value)
            .and_then(|v| u32::try_from(v).ok())
            .map(TypedParam::Oid)
            .ok_or_else(|| wrong("oid")),
        Type::FLOAT4 => float(&value)
            .map(|v| TypedParam::F32(v as f32))
            .ok_or_else(|| wrong("float4")),
        Type::FLOAT8 => float(&value)
            .map(TypedParam::F64)
            .ok_or_else(|| wrong("float8")),
        Type::NUMERIC => parse_decimal(&value, idx).map(TypedParam::Decimal),
        Type::UUID => {
            let s = string_param(&value, idx, "UUID string")?;
            Uuid::parse_str(s)
                .map(TypedParam::Uuid)
                .map_err(|e| bad_param(format!("Parameter ${n} invalid UUID '{s}': {e}")))
        }
        Type::TIMESTAMPTZ => {
            let s = string_param(&value, idx, "ISO-8601 timestamptz string")?;
            DateTime::parse_from_rfc3339(s)
                .map(|d| TypedParam::TimestampTz(d.with_timezone(&Utc)))
                .map_err(|e| bad_param(format!("Parameter ${n} invalid timestamptz '{s}': {e}")))
        }
        Type::TIMESTAMP => {
            let s = string_param(&value, idx, "ISO timestamp string")?;
            parse_timestamp(s, idx).map(TypedParam::Timestamp)
        }
        Type::DATE => {
            let s = string_param(&value, idx, "YYYY-MM-DD date string")?;
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(TypedParam::Date)
                .map_err(|e| bad_param(format!("Parameter ${n} invalid date '{s}': {e}")))
        }
        Type::TIME => {
            let s = string_param(&value, idx, "HH:MM:SS time string")?;
            NaiveTime::parse_from_str(s, "%H:%M:%S%.f")
                .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
                .map(TypedParam::Time)
                .map_err(|e| bad_param(format!("Parameter ${n} invalid time '{s}': {e}")))
        }
        Type::INTERVAL => {
            let s = string_param(&value, idx, "ISO-8601 duration string (e.g. \"P1DT2H\")")?;
            RawInterval::parse(s)
                .map(TypedParam::Interval)
                .ok_or_else(|| {
                    bad_param(format!(
                        "Parameter ${n} invalid interval '{s}' (expected ISO-8601 duration)"
                    ))
                })
        }
        Type::INET | Type::CIDR => {
            let s = string_param(&value, idx, "IP address string")?;
            RawInet::parse(s)
                .map(TypedParam::Inet)
                .ok_or_else(|| bad_param(format!("Parameter ${n} invalid inet/cidr '{s}'")))
        }
        Type::JSON | Type::JSONB => Ok(TypedParam::Json(value)),
        Type::BYTEA => match &value {
            Value::Array(items) => items
                .iter()
                .map(|b| b.as_u64().and_then(|v| u8::try_from(v).ok()))
                .collect::<Option<Vec<u8>>>()
                .map(TypedParam::Bytes)
                .ok_or_else(|| wrong("a Buffer, byte array or string")),
            Value::String(s) => Ok(TypedParam::Bytes(s.as_bytes().to_vec())),
            _ => Err(wrong("a Buffer, byte array or string")),
        },
        Type::BOOL_ARRAY => {
            array_of(&value, idx, "boolean", Value::as_bool).map(TypedParam::BoolArray)
        }
        Type::INT2_ARRAY => array_of(&value, idx, "int2", |v| {
            whole_i64(v).and_then(|v| i16::try_from(v).ok())
        })
        .map(TypedParam::I16Array),
        Type::INT4_ARRAY => array_of(&value, idx, "int4", |v| {
            whole_i64(v).and_then(|v| i32::try_from(v).ok())
        })
        .map(TypedParam::I32Array),
        Type::INT8_ARRAY => array_of(&value, idx, "int8", whole_i64).map(TypedParam::I64Array),
        Type::FLOAT4_ARRAY => array_of(&value, idx, "float4", |v| float(v).map(|f| f as f32))
            .map(TypedParam::F32Array),
        Type::FLOAT8_ARRAY => array_of(&value, idx, "float8", float).map(TypedParam::F64Array),
        Type::UUID_ARRAY => array_of(&value, idx, "UUID string", uuid).map(TypedParam::UuidArray),
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY | Type::BPCHAR_ARRAY => {
            array_of(&value, idx, "string", text).map(TypedParam::TextArray)
        }
        _ if matches!(ty.kind(), Kind::Enum(_)) => match value {
            Value::String(s) => Ok(TypedParam::Text(RawText(s))),
            _ => Err(wrong("an enum label string")),
        },
        _ => Ok(infer_param(value)),
    }
}

/// Fallback when the server's type is not one of the special cases above.
fn infer_param(value: Value) -> TypedParam {
    match value {
        Value::Bool(b) => TypedParam::Bool(b),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => TypedParam::I64(i),
            (None, Some(f)) => TypedParam::F64(f),
            _ => TypedParam::Text(RawText(n.to_string())),
        },
        Value::String(s) => TypedParam::Text(RawText(s)),
        other => TypedParam::Json(other),
    }
}

pub fn convert_params(params: Option<Vec<Json>>, expected: &[Type]) -> PgResult<Vec<TypedParam>> {
    let Some(list) = params else {
        return Ok(Vec::new());
    };
    list.into_iter()
        .enumerate()
        .map(|(idx, Json(v))| coerce_param(v, expected.get(idx), idx))
        .collect()
}

pub fn param_refs(owned: &[TypedParam]) -> Vec<&(dyn ToSql + Sync)> {
    const NULL: NullParam = NullParam;
    owned
        .iter()
        .map(|p| match p {
            TypedParam::Null => &NULL as &(dyn ToSql + Sync),
            TypedParam::Bool(v) => v,
            TypedParam::I16(v) => v,
            TypedParam::I32(v) => v,
            TypedParam::I64(v) => v,
            TypedParam::F32(v) => v,
            TypedParam::F64(v) => v,
            TypedParam::Text(v) => v,
            TypedParam::Uuid(v) => v,
            TypedParam::TimestampTz(v) => v,
            TypedParam::Timestamp(v) => v,
            TypedParam::Date(v) => v,
            TypedParam::Time(v) => v,
            TypedParam::Decimal(v) => v,
            TypedParam::Oid(v) => v,
            TypedParam::Json(v) => v,
            TypedParam::Interval(v) => v,
            TypedParam::Inet(v) => v,
            TypedParam::Bytes(v) => v,
            TypedParam::BoolArray(v) => v,
            TypedParam::I16Array(v) => v,
            TypedParam::I32Array(v) => v,
            TypedParam::I64Array(v) => v,
            TypedParam::F32Array(v) => v,
            TypedParam::F64Array(v) => v,
            TypedParam::UuidArray(v) => v,
            TypedParam::TextArray(v) => v,
        })
        .collect()
}

/// Shared by result decoding: wraps `try_get` failures with the column name and type.
pub fn decode_error(column: &str, ty: &Type, e: &tokio_postgres::Error) -> ferro_core::CodedError {
    bad_value(format!(
        "Failed to decode column '{column}' ({}): {e}",
        ty.name()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_roundtrips_through_iso() {
        for s in ["P1Y2M3DT4H5M6.5S", "PT0S", "P2W", "PT36H", "-P1D"] {
            let parsed = RawInterval::parse(s).unwrap_or_else(|| panic!("parse {s}"));
            let again = RawInterval::parse(&parsed.render()).unwrap();
            assert_eq!(parsed, again, "{s}");
        }
        assert_eq!(
            RawInterval::parse("P1Y2M3DT4H5M6.5S").unwrap().render(),
            "P1Y2M3DT4H5M6.5S"
        );
        assert_eq!(RawInterval::parse("P2W").unwrap().render(), "P14D");
        assert!(RawInterval::parse("1 day").is_none());
        assert!(RawInterval::parse("P").is_none());
        assert!(RawInterval::parse("P1X").is_none());
    }

    #[test]
    fn inet_parses_and_renders() {
        assert_eq!(
            RawInet::parse("10.0.0.1").unwrap().render(false),
            "10.0.0.1"
        );
        assert_eq!(
            RawInet::parse("10.0.0.0/8").unwrap().render(false),
            "10.0.0.0/8"
        );
        assert_eq!(
            RawInet::parse("10.0.0.0/8").unwrap().render(true),
            "10.0.0.0/8"
        );
        assert_eq!(RawInet::parse("::1").unwrap().render(false), "::1");
        assert!(RawInet::parse("10.0.0.0/33").is_none());
        assert!(RawInet::parse("nope").is_none());
    }

    #[test]
    fn whole_floats_and_numeric_strings_bind_to_integers() {
        let v = serde_json::json!(5.0);
        assert_eq!(whole_i64(&v), Some(5));
        assert_eq!(
            whole_i64(&serde_json::json!("9007199254740993")),
            Some(9_007_199_254_740_993)
        );
        assert_eq!(whole_i64(&serde_json::json!(1.5)), None);
    }
}
