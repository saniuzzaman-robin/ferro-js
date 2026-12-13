use std::io::Cursor;

use fast_qr::convert::svg::SvgBuilder;
use fast_qr::convert::Builder;
use fast_qr::qr::QRBuilder;
use fast_qr::ECL;
use image::{GrayImage, ImageFormat, Luma};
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

/// Generate a QR code as PNG bytes (`Uint8Array`) via direct rasterization (zero SVG/font engine overhead).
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

    let modules = qr.size as u32;
    let quiet = margin.unwrap_or(4).min(32) as u32;
    let total_modules = modules + quiet * 2;
    let target_px = size.unwrap_or(256).clamp(32, 4096);
    let scale = (target_px / total_modules).max(1);
    let img_px = total_modules * scale;

    let mut img = GrayImage::from_pixel(img_px, img_px, Luma([255u8]));
    let black = Luma([0u8]);

    for y in 0..modules {
        for x in 0..modules {
            let cell = qr.data[(y * modules + x) as usize];
            if cell.value() {
                let px_x = (x + quiet) * scale;
                let px_y = (y + quiet) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        img.put_pixel(px_x + dx, px_y + dy, black);
                    }
                }
            }
        }
    }

    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .map_err(|e| JsError::new(&format!("Failed to encode QR PNG: {e}")))?;
    Ok(out.into_inner())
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
