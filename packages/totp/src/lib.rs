use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use subtle::ConstantTimeEq;

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

#[napi(object)]
pub struct TotpOptions {
    /// Hash algorithm: `"SHA1"` (default), `"SHA256"`, or `"SHA512"`.
    pub algorithm: Option<String>,
    /// Number of digits: 6 (default) to 8.
    pub digits: Option<u32>,
    /// Allowed time-step skew on each side during verification (default: 1).
    pub skew: Option<u32>,
    /// Time step duration in seconds (default: 30).
    pub step: Option<u32>,
    /// Optional Unix timestamp in seconds (defaults to current system time).
    pub timestamp: Option<i64>,
}

#[napi(object)]
pub struct HotpOptions {
    /// Hash algorithm: `"SHA1"` (default), `"SHA256"`, or `"SHA512"`.
    pub algorithm: Option<String>,
    /// Number of digits: 6 (default) to 8.
    pub digits: Option<u32>,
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

#[derive(Clone, Copy)]
enum HashAlgo {
    Sha1,
    Sha256,
    Sha512,
}

impl HashAlgo {
    fn parse(name: Option<&str>) -> Result<Self> {
        match name {
            None | Some("SHA1") | Some("sha1") => Ok(Self::Sha1),
            Some("SHA256") | Some("sha256") => Ok(Self::Sha256),
            Some("SHA512") | Some("sha512") => Ok(Self::Sha512),
            Some(other) => Err(Error::from_reason(format!(
                "Invalid TOTP algorithm '{other}' (expected 'SHA1', 'SHA256', or 'SHA512')"
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha512 => "SHA512",
        }
    }
}

/// RFC 4648 unpadded Base32 encoder.
fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;

    for &b in bytes {
        buffer = (buffer << 8) | u32::from(b);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            let idx = ((buffer >> bits_left) & 0x1F) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits_left > 0 {
        let idx = ((buffer << (5 - bits_left)) & 0x1F) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

/// RFC 4648 Base32 decoder (case-insensitive, ignores spaces/hyphens and optional `=` padding).
fn base32_decode(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;

    for b in input.bytes() {
        if b == b'=' || b == b' ' || b == b'-' {
            continue;
        }
        let val: u32 = match b {
            b'A'..=b'Z' => u32::from(b - b'A'),
            b'a'..=b'z' => u32::from(b - b'a'),
            b'2'..=b'7' => u32::from(b - b'2' + 26),
            _ => {
                return Err(Error::from_reason(format!(
                    "Invalid Base32 character '{}' in TOTP secret",
                    b as char
                )))
            }
        };
        buffer = (buffer << 5) | val;
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xFF) as u8);
        }
    }

    if out.is_empty() {
        return Err(Error::from_reason("Invalid Base32 TOTP secret: empty"));
    }
    Ok(out)
}

fn hotp_code(secret: &[u8], counter: u64, algo: HashAlgo, digits: u32) -> Result<String> {
    if !(6..=8).contains(&digits) {
        return Err(Error::from_reason("digits must be between 6 and 8"));
    }
    let msg = counter.to_be_bytes();
    let digest: Vec<u8> = match algo {
        HashAlgo::Sha1 => {
            let mut mac = Hmac::<Sha1>::new_from_slice(secret)
                .map_err(|e| Error::from_reason(format!("HMAC key error: {e}")))?;
            mac.update(&msg);
            mac.finalize().into_bytes().to_vec()
        }
        HashAlgo::Sha256 => {
            let mut mac = Hmac::<Sha256>::new_from_slice(secret)
                .map_err(|e| Error::from_reason(format!("HMAC key error: {e}")))?;
            mac.update(&msg);
            mac.finalize().into_bytes().to_vec()
        }
        HashAlgo::Sha512 => {
            let mut mac = Hmac::<Sha512>::new_from_slice(secret)
                .map_err(|e| Error::from_reason(format!("HMAC key error: {e}")))?;
            mac.update(&msg);
            mac.finalize().into_bytes().to_vec()
        }
    };

    let offset = (digest[digest.len() - 1] & 0x0F) as usize;
    let binary = ((u32::from(digest[offset]) & 0x7F) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);

    let modulo = 10u32.pow(digits);
    let code = binary % modulo;
    Ok(format!("{code:0width$}", width = digits as usize))
}

fn current_unix_secs(override_ts: Option<i64>) -> Result<u64> {
    match override_ts {
        Some(ts) if ts >= 0 => Ok(ts as u64),
        Some(_) => Err(Error::from_reason(
            "timestamp must be a non-negative Unix timestamp",
        )),
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .map_err(|e| Error::from_reason(format!("System clock error: {e}"))),
    }
}

/// RFC 3986 percent-encoding for `otpauth://` URI labels and query parameters.
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Generate a cryptographically random Base32-encoded secret (default: 20 bytes / 160-bit, range 16..=64).
#[napi(catch_unwind)]
pub fn generate_secret(num_bytes: Option<u32>) -> Result<String> {
    let len = num_bytes.unwrap_or(20) as usize;
    if !(16..=64).contains(&len) {
        return Err(Error::from_reason(
            "numBytes must be between 16 and 64 bytes",
        ));
    }
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| Error::from_reason(format!("OS CSPRNG error: {e}")))?;
    Ok(base32_encode(&bytes))
}

/// Generate an RFC 4226 HOTP code for a Base32 secret and counter.
#[napi(catch_unwind)]
pub fn generate_hotp(
    secret_base32: String,
    counter: i64,
    options: Option<HotpOptions>,
) -> Result<String> {
    if counter < 0 {
        return Err(Error::from_reason("counter must be >= 0"));
    }
    let secret = base32_decode(&secret_base32)?;
    let algo = HashAlgo::parse(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let digits = options.as_ref().and_then(|o| o.digits).unwrap_or(6);
    hotp_code(&secret, counter as u64, algo, digits)
}

/// Generate an RFC 6238 TOTP code for a Base32 secret.
#[napi(catch_unwind)]
pub fn generate_totp(secret_base32: String, options: Option<TotpOptions>) -> Result<String> {
    let secret = base32_decode(&secret_base32)?;
    let algo = HashAlgo::parse(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let digits = options.as_ref().and_then(|o| o.digits).unwrap_or(6);
    let step = u64::from(options.as_ref().and_then(|o| o.step).unwrap_or(30));
    if step == 0 {
        return Err(Error::from_reason("step must be > 0"));
    }
    let ts = current_unix_secs(options.as_ref().and_then(|o| o.timestamp))?;
    hotp_code(&secret, ts / step, algo, digits)
}

/// Verify a TOTP code in constant time and return the matched time-step delta (e.g. `-1`, `0`, `+1`),
/// or `null` if invalid. Useful for preventing code replay attacks.
#[napi(catch_unwind)]
pub fn verify_totp_delta(
    secret_base32: String,
    token: String,
    options: Option<TotpOptions>,
) -> Result<Option<i32>> {
    let secret = base32_decode(&secret_base32)?;
    let algo = HashAlgo::parse(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let digits = options.as_ref().and_then(|o| o.digits).unwrap_or(6);
    let skew = i64::from(options.as_ref().and_then(|o| o.skew).unwrap_or(1));
    if skew > 100 {
        return Err(Error::from_reason("skew must be <= 100"));
    }
    let step = u64::from(options.as_ref().and_then(|o| o.step).unwrap_or(30));
    if step == 0 {
        return Err(Error::from_reason("step must be > 0"));
    }
    let ts = current_unix_secs(options.as_ref().and_then(|o| o.timestamp))?;
    let base_counter = (ts / step) as i64;
    let token_bytes = token.trim().as_bytes();

    let mut matched_delta: Option<i32> = None;
    for delta in -skew..=skew {
        let c = base_counter + delta;
        if c < 0 {
            continue;
        }
        let expected = hotp_code(&secret, c as u64, algo, digits)?;
        if expected.len() == token_bytes.len()
            && bool::from(expected.as_bytes().ct_eq(token_bytes))
            && matched_delta.is_none()
        {
            matched_delta = Some(delta as i32);
        }
    }

    Ok(matched_delta)
}

/// Verify a user-supplied TOTP code in constant time against a Base32 secret.
#[napi(catch_unwind)]
pub fn verify_totp(
    secret_base32: String,
    token: String,
    options: Option<TotpOptions>,
) -> Result<bool> {
    Ok(verify_totp_delta(secret_base32, token, options)?.is_some())
}

/// Build an RFC-compliant `otpauth://totp/...` URI for QR enrollment in authenticator apps.
#[napi(catch_unwind)]
pub fn build_otp_auth_url(options: OtpAuthOptions) -> Result<String> {
    // Validate the secret is valid Base32 before emitting a URI.
    let _ = base32_decode(&options.secret)?;
    let algo = HashAlgo::parse(options.algorithm.as_deref())?;
    let digits = options.digits.unwrap_or(6);
    if !(6..=8).contains(&digits) {
        return Err(Error::from_reason("digits must be between 6 and 8"));
    }
    let step = options.step.unwrap_or(30);
    if step == 0 {
        return Err(Error::from_reason("step must be > 0"));
    }

    let clean_secret: String = options
        .secret
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '='))
        .map(|c| c.to_ascii_uppercase())
        .collect();

    let issuer_enc = percent_encode(&options.issuer);
    let account_enc = percent_encode(&options.account_name);

    Ok(format!(
        "otpauth://totp/{issuer_enc}:{account_enc}?secret={clean_secret}&issuer={issuer_enc}&algorithm={}&digits={digits}&period={step}",
        algo.as_str()
    ))
}
