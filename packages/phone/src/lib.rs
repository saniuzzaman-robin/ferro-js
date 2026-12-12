use napi::bindgen_prelude::*;
use napi_derive::napi;
use phonenumber::{country, Mode};

#[napi(object)]
pub struct ParsedPhone {
    pub valid: bool,
    /// Detected ISO-3166 alpha-2 country code (e.g. `"BD"`, `"US"`), if resolvable.
    pub country: Option<String>,
    pub country_code: u32,
    pub national_number: String,
    pub e164: String,
    pub international: String,
    pub national: String,
    pub rfc3966: String,
}

fn parse_country(code: Option<&str>) -> Result<Option<country::Id>> {
    match code {
        None => Ok(None),
        Some(c) => {
            let upper = c.trim().to_ascii_uppercase();
            upper
                .parse::<country::Id>()
                .map(Some)
                .map_err(|_| Error::from_reason(format!("Invalid ISO-3166 country code '{c}'")))
        }
    }
}

/// Parse a phone number and return its validity, detected country, and formatted representations.
#[napi(catch_unwind)]
pub fn parse_phone(input: String, default_country: Option<String>) -> Result<ParsedPhone> {
    let region = parse_country(default_country.as_deref())?;
    let number = phonenumber::parse(region, &input)
        .map_err(|e| Error::from_reason(format!("Failed to parse phone number: {e}")))?;

    Ok(ParsedPhone {
        valid: phonenumber::is_valid(&number),
        country: number.country().id().map(|id| id.as_ref().to_owned()),
        country_code: u32::from(number.code().value()),
        national_number: number.national().value().to_string(),
        e164: number.format().mode(Mode::E164).to_string(),
        international: number.format().mode(Mode::International).to_string(),
        national: number.format().mode(Mode::National).to_string(),
        rfc3966: number.format().mode(Mode::Rfc3966).to_string(),
    })
}

/// Check whether a string is a valid phone number (returns `false` instead of throwing on unparseable input).
#[napi(catch_unwind)]
pub fn is_valid_phone(input: String, default_country: Option<String>) -> Result<bool> {
    let region = parse_country(default_country.as_deref())?;
    match phonenumber::parse(region, &input) {
        Ok(number) => Ok(phonenumber::is_valid(&number)),
        Err(_) => Ok(false),
    }
}

/// Format a phone number as `"e164"`, `"international"`, `"national"`, or `"rfc3966"`.
#[napi(catch_unwind)]
pub fn format_phone(
    input: String,
    format: String,
    default_country: Option<String>,
) -> Result<String> {
    let mode = match format.to_ascii_lowercase().as_str() {
        "e164" => Mode::E164,
        "international" => Mode::International,
        "national" => Mode::National,
        "rfc3966" => Mode::Rfc3966,
        _ => {
            return Err(Error::from_reason(format!(
                "Invalid phone format '{format}' (expected 'e164', 'international', 'national', or 'rfc3966')"
            )))
        }
    };

    let region = parse_country(default_country.as_deref())?;
    let number = phonenumber::parse(region, &input)
        .map_err(|e| Error::from_reason(format!("Failed to parse phone number: {e}")))?;

    Ok(number.format().mode(mode).to_string())
}
