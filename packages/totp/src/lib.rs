use std::time::{SystemTime, UNIX_EPOCH};

use napi::bindgen_prelude::*;
use napi_derive::napi;
use totp_rs::{Algorithm, Builder, Secret, Totp};

#[napi(object)]
pub struct TotpOptions {
    /// Hash algorithm: `"SHA1"` (default), `"SHA256"`, or `"SHA512"`.
    pub algorithm: Option<String>,
    /// Number of digits: 6 (default) or 8.
    pub digits: Option<u32>,
    /// Allowed time-step skew on each side during verification (default: 1).
    pub skew: Option<u32>,
    /// Time step duration in seconds (default: 30).
    pub step: Option<u32>,
    /// Optional Unix timestamp in seconds (defaults to current system time).
    pub timestamp: Option<i64>,
}

#[napi(object)]
pub struct OtpAuthOptions {
    pub secret: String,
    pub issuer: String,
    pub account_name: String,
    pub algorithm: Option<String>,
    pub digits: Option<u32>,
    pub step: Option<u32>,
}

fn parse_algorithm(name: Option<&str>) -> Result<Algorithm> {
    match name {
        None | Some("SHA1") | Some("sha1") => Ok(Algorithm::SHA1),
        Some("SHA256") | Some("sha256") => Ok(Algorithm::SHA256),
        Some("SHA512") | Some("sha512") => Ok(Algorithm::SHA512),
        Some(other) => Err(Error::from_reason(format!(
            "Invalid TOTP algorithm '{other}' (expected 'SHA1', 'SHA256', or 'SHA512')"
        ))),
    }
}

fn build_totp(
    secret_base32: &str,
    algorithm: Option<&str>,
    digits: Option<u32>,
    skew: Option<u32>,
    step: Option<u32>,
    issuer: Option<String>,
    account_name: String,
) -> Result<Totp> {
    let algo = parse_algorithm(algorithm)?;
    let digits = digits.unwrap_or(6);
    if digits > u8::MAX as u32 {
        return Err(Error::from_reason("digits must be <= 255"));
    }
    let skew = skew.unwrap_or(1);
    if skew > u16::MAX as u32 {
        return Err(Error::from_reason("skew must be <= 65535"));
    }
    let step = u64::from(step.unwrap_or(30));
    if step == 0 {
        return Err(Error::from_reason("step must be > 0"));
    }

    let secret = Secret::try_from_base32(secret_base32.trim().to_ascii_uppercase())
        .map_err(|e| Error::from_reason(format!("Invalid Base32 TOTP secret: {e}")))?;

    Builder::new()
        .with_algorithm(algo)
        .with_digits(digits as u8)
        .with_skew(skew as u16)
        .with_step_duration(step)
        .with_secret(secret)
        .with_issuer(issuer)
        .with_account_name(account_name)
        .build()
        .map_err(|e| Error::from_reason(format!("Invalid TOTP configuration: {e}")))
}

fn current_unix_secs(override_ts: Option<i64>) -> Result<u64> {
    match override_ts {
        Some(ts) if ts >= 0 => Ok(ts as u64),
        Some(_) => Err(Error::from_reason("timestamp must be a non-negative Unix timestamp")),
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .map_err(|e| Error::from_reason(format!("System clock error: {e}"))),
    }
}

/// Generate a cryptographically random Base32-encoded TOTP secret (160-bit RFC 4226 standard).
#[napi]
pub fn generate_secret() -> String {
    Secret::generate().to_base32()
}

/// Generate the current (or timestamp-specified) TOTP code for a Base32 secret.
#[napi]
pub fn generate_totp(secret_base32: String, options: Option<TotpOptions>) -> Result<String> {
    let totp = build_totp(
        &secret_base32,
        options.as_ref().and_then(|o| o.algorithm.as_deref()),
        options.as_ref().and_then(|o| o.digits),
        options.as_ref().and_then(|o| o.skew),
        options.as_ref().and_then(|o| o.step),
        None,
        "account".to_owned(),
    )?;
    let ts = current_unix_secs(options.as_ref().and_then(|o| o.timestamp))?;
    Ok(totp.generate(ts).to_string())
}

/// Verify a user-supplied TOTP code against a Base32 secret (respecting `skew` window).
#[napi]
pub fn verify_totp(
    secret_base32: String,
    token: String,
    options: Option<TotpOptions>,
) -> Result<bool> {
    let totp = build_totp(
        &secret_base32,
        options.as_ref().and_then(|o| o.algorithm.as_deref()),
        options.as_ref().and_then(|o| o.digits),
        options.as_ref().and_then(|o| o.skew),
        options.as_ref().and_then(|o| o.step),
        None,
        "account".to_owned(),
    )?;
    let ts = current_unix_secs(options.as_ref().and_then(|o| o.timestamp))?;
    Ok(totp.check(&token, ts).is_some())
}

/// Build an `otpauth://totp/...` URI suitable for QR code enrollment in authenticator apps.
#[napi]
pub fn build_otp_auth_url(options: OtpAuthOptions) -> Result<String> {
    let totp = build_totp(
        &options.secret,
        options.algorithm.as_deref(),
        options.digits,
        Some(1),
        options.step,
        Some(options.issuer),
        options.account_name,
    )?;
    totp.to_url()
        .map_err(|e| Error::from_reason(format!("Failed to build otpauth URL: {e}")))
}
