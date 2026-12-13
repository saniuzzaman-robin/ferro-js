use std::io::Cursor;

use fast_qr::convert::image::ImageBuilder;
use fast_qr::convert::svg::SvgBuilder;
use fast_qr::convert::{Builder, Color};
use fast_qr::qr::QRBuilder;
use fast_qr::ECL;
use ferro_core::BlockingTask;
use image::{ImageReader, Limits};
use napi::bindgen_prelude::*;
use napi_derive::napi;

const MAX_MARGIN: u32 = 64;
const MAX_DECODE_DIMENSION: u32 = 8192;
const MAX_DECODE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;

#[napi(object)]
pub struct QrOptions {
    /// Error correction level: `"L"`, `"M"` (default), `"Q"`, or `"H"`.
    pub ecl: Option<String>,
    /// Output PNG width/height in pixels (default: 256, max: 4096). Used by `generateQrPng`.
    pub size: Option<u32>,
    /// Quiet-zone margin in modules (default: 4, values above 64 are clamped to 64).
    pub margin: Option<u32>,
    /// Foreground module color as hex (e.g. `"#000000"`).
    pub dark_color: Option<String>,
    /// Background color as hex (e.g. `"#ffffff"` or `"#ffffff00"` for transparent).
    pub light_color: Option<String>,
}

fn parse_ecl(value: Option<&str>) -> Result<ECL> {
    match value {
        None | Some("M") | Some("m") => Ok(ECL::M),
        Some("L") | Some("l") => Ok(ECL::L),
        Some("Q") | Some("q") => Ok(ECL::Q),
        Some("H") | Some("h") => Ok(ECL::H),
        Some(other) => Err(Error::from_reason(format!(
            "Invalid error correction level '{other}' (expected 'L', 'M', 'Q', or 'H')"
        ))),
    }
}

fn parse_hex_color(hex: &str, name: &str) -> Result<Color> {
    let trimmed = hex.trim().trim_start_matches('#');
    let valid_len = trimmed.len() == 6 || trimmed.len() == 8;
    if !valid_len || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::from_reason(format!(
            "Invalid {name} '{hex}' (expected #RRGGBB or #RRGGBBAA)"
        )));
    }
    Ok(Color::from(format!("#{trimmed}")))
}

/// Generate a QR code as an SVG string.
#[napi(catch_unwind)]
pub fn generate_qr_svg(content: String, options: Option<QrOptions>) -> Result<String> {
    let ecl = parse_ecl(options.as_ref().and_then(|o| o.ecl.as_deref()))?;
    let margin = options
        .as_ref()
        .and_then(|o| o.margin)
        .unwrap_or(4)
        .min(MAX_MARGIN) as usize;

    let qr = QRBuilder::new(content)
        .ecl(ecl)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to build QR code: {e:?}")))?;

    let mut builder = SvgBuilder::default();
    builder.margin(margin);
    if let Some(dark) = options.as_ref().and_then(|o| o.dark_color.as_deref()) {
        builder.module_color(parse_hex_color(dark, "darkColor")?);
    }
    if let Some(light) = options.as_ref().and_then(|o| o.light_color.as_deref()) {
        builder.background_color(parse_hex_color(light, "lightColor")?);
    }

    Ok(builder.to_str(&qr))
}

/// Generate a QR code as a PNG buffer.
#[napi(catch_unwind)]
pub fn generate_qr_png(content: String, options: Option<QrOptions>) -> Result<Buffer> {
    let ecl = parse_ecl(options.as_ref().and_then(|o| o.ecl.as_deref()))?;
    let size = options.as_ref().and_then(|o| o.size).unwrap_or(256);
    if size == 0 || size > 4096 {
        return Err(Error::from_reason("QR PNG size must be between 1 and 4096"));
    }
    let margin = options
        .as_ref()
        .and_then(|o| o.margin)
        .unwrap_or(4)
        .min(MAX_MARGIN) as usize;

    let qr = QRBuilder::new(content)
        .ecl(ecl)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to build QR code: {e:?}")))?;

    let mut builder = ImageBuilder::default();
    builder.margin(margin).fit_width(size);
    if let Some(dark) = options.as_ref().and_then(|o| o.dark_color.as_deref()) {
        builder.module_color(parse_hex_color(dark, "darkColor")?);
    }
    if let Some(light) = options.as_ref().and_then(|o| o.light_color.as_deref()) {
        builder.background_color(parse_hex_color(light, "lightColor")?);
    }

    let bytes = builder
        .to_bytes(&qr)
        .map_err(|e| Error::from_reason(format!("Failed to render QR PNG: {e:?}")))?;

    Ok(Buffer::from(bytes))
}

/// Decode all QR codes found inside a PNG, JPEG, or WebP image buffer (codes that are detected
/// but unreadable are skipped when others decode; if none decode, an error is thrown),
/// with strict dimension & memory limits to guard against decompression bombs.
#[napi(catch_unwind)]
pub fn decode_qr(buffer: Buffer) -> Result<Vec<String>> {
    let mut reader = ImageReader::new(Cursor::new(buffer.as_ref()))
        .with_guessed_format()
        .map_err(|e| Error::from_reason(format!("Failed to identify image format: {e}")))?;

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let img = reader
        .decode()
        .map_err(|e| Error::from_reason(format!("Failed to decode image buffer: {e}")))?
        .to_luma8();

    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();

    let mut decoded = Vec::with_capacity(grids.len());
    let mut first_error = None;
    for grid in grids {
        match grid.decode() {
            Ok((_meta, content)) => decoded.push(content),
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }

    match first_error {
        Some(e) if decoded.is_empty() => Err(Error::from_reason(format!(
            "Detected a QR code but failed to decode it: {e}"
        ))),
        _ => Ok(decoded),
    }
}

/// Async twin of `decodeQr`: decodes the image on the libuv thread pool.
#[napi(ts_return_type = "Promise<Array<string>>")]
pub fn decode_qr_async(buffer: Buffer) -> AsyncTask<BlockingTask<Vec<String>>> {
    AsyncTask::new(BlockingTask::new(move || decode_qr(buffer)))
}
