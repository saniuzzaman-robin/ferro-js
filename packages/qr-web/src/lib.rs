use fast_qr::convert::image::ImageBuilder;
use fast_qr::convert::svg::SvgBuilder;
use fast_qr::convert::Builder;
use fast_qr::qr::QRBuilder;
use fast_qr::ECL;
use wasm_bindgen::prelude::*;

fn parse_ecl(level: Option<String>) -> Result<ECL, JsError> {
    match level
        .as_deref()
        .unwrap_or("M")
        .to_ascii_uppercase()
        .as_str()
    {
        "L" => Ok(ECL::L),
        "M" => Ok(ECL::M),
        "Q" => Ok(ECL::Q),
        "H" => Ok(ECL::H),
        other => Err(JsError::new(&format!(
            "Invalid error correction level '{other}' (expected L, M, Q, or H)"
        ))),
    }
}

/// Generate a QR code as an SVG string.
#[wasm_bindgen(js_name = generateQrSvg)]
pub fn generate_qr_svg(
    data: &str,
    ecl: Option<String>,
    margin: Option<usize>,
) -> Result<String, JsError> {
    let level = parse_ecl(ecl)?;
    let qr = QRBuilder::new(data)
        .ecl(level)
        .build()
        .map_err(|e| JsError::new(&format!("Failed to build QR code: {e:?}")))?;
    let mut builder = SvgBuilder::default();
    if let Some(m) = margin {
        builder.margin(m);
    }
    Ok(builder.to_str(&qr))
}

/// Generate a QR code as PNG bytes (`Uint8Array`).
#[wasm_bindgen(js_name = generateQrPng)]
pub fn generate_qr_png(
    data: &str,
    size: Option<u32>,
    ecl: Option<String>,
    margin: Option<usize>,
) -> Result<Vec<u8>, JsError> {
    let level = parse_ecl(ecl)?;
    let qr = QRBuilder::new(data)
        .ecl(level)
        .build()
        .map_err(|e| JsError::new(&format!("Failed to build QR code: {e:?}")))?;
    let mut builder = ImageBuilder::default();
    builder.fit_width(size.unwrap_or(256).clamp(32, 4096));
    if let Some(m) = margin {
        builder.margin(m);
    }
    builder
        .to_bytes(&qr)
        .map_err(|e| JsError::new(&format!("Failed to encode QR PNG: {e:?}")))
}

/// Decode all QR codes found inside a PNG, JPEG, or WebP image (`Uint8Array`).
#[wasm_bindgen(js_name = decodeQrImage)]
pub fn decode_qr_image(bytes: &[u8]) -> Result<Vec<String>, JsError> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| JsError::new(&format!("Failed to decode image: {e}")))?
        .to_luma8();
    let mut grid = rqrr::PreparedImage::prepare(img);
    let mut out = Vec::new();
    for g in grid.detect_grids() {
        if let Ok((_meta, content)) = g.decode() {
            out.push(content);
        }
    }
    Ok(out)
}
