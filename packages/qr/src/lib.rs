use fast_qr::convert::image::ImageBuilder;
use fast_qr::convert::svg::SvgBuilder;
use fast_qr::convert::Builder;
use fast_qr::qr::QRBuilder;
use fast_qr::ECL;
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct QrOptions {
    /// Error correction level: `"L"`, `"M"` (default), `"Q"`, or `"H"`.
    pub ecl: Option<String>,
    /// Output PNG width/height in pixels (default: 256, max: 4096). Used by `generateQrPng`.
    pub size: Option<u32>,
    /// Quiet-zone margin in modules (default: 4).
    pub margin: Option<u32>,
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

/// Generate a QR code as an SVG string.
#[napi]
pub fn generate_qr_svg(content: String, options: Option<QrOptions>) -> Result<String> {
    let ecl = parse_ecl(options.as_ref().and_then(|o| o.ecl.as_deref()))?;
    let margin = options.as_ref().and_then(|o| o.margin).unwrap_or(4) as usize;

    let qr = QRBuilder::new(content)
        .ecl(ecl)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to build QR code: {e:?}")))?;

    Ok(SvgBuilder::default().margin(margin).to_str(&qr))
}

/// Generate a QR code as a PNG buffer.
#[napi]
pub fn generate_qr_png(content: String, options: Option<QrOptions>) -> Result<Buffer> {
    let ecl = parse_ecl(options.as_ref().and_then(|o| o.ecl.as_deref()))?;
    let size = options.as_ref().and_then(|o| o.size).unwrap_or(256);
    if size == 0 || size > 4096 {
        return Err(Error::from_reason("QR PNG size must be between 1 and 4096"));
    }
    let margin = options.as_ref().and_then(|o| o.margin).unwrap_or(4) as usize;

    let qr = QRBuilder::new(content)
        .ecl(ecl)
        .build()
        .map_err(|e| Error::from_reason(format!("Failed to build QR code: {e:?}")))?;

    let bytes = ImageBuilder::default()
        .margin(margin)
        .fit_width(size)
        .to_bytes(&qr)
        .map_err(|e| Error::from_reason(format!("Failed to render QR PNG: {e:?}")))?;

    Ok(Buffer::from(bytes))
}

/// Decode all QR codes found inside a PNG, JPEG, or WebP image buffer.
#[napi]
pub fn decode_qr(buffer: Buffer) -> Result<Vec<String>> {
    let img = image::load_from_memory(buffer.as_ref())
        .map_err(|e| Error::from_reason(format!("Failed to decode image buffer: {e}")))?
        .to_luma8();

    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();

    let mut decoded = Vec::with_capacity(grids.len());
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            decoded.push(content);
        }
    }

    Ok(decoded)
}
