use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const DEFAULT_MAX_FILES: usize = 10_000;
const DEFAULT_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

#[derive(Deserialize)]
struct ZipInputEntry {
    name: String,
    data: Vec<u8>,
}

#[derive(Serialize)]
struct ZipOutputEntry {
    name: String,
    data: Vec<u8>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnzipOptions {
    max_files: Option<usize>,
    max_total_bytes: Option<u64>,
}

fn validate_entry_path(name: &str) -> Result<(), JsError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\0')
        || name.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(JsError::new(&format!("Unsafe zip entry path: '{name}'")));
    }
    if name.len() >= 2 && name.as_bytes()[1] == b':' {
        return Err(JsError::new(&format!(
            "Unsafe drive-prefixed zip entry path: '{name}'"
        )));
    }
    Ok(())
}

/// Create a Deflate-compressed `.zip` archive (`Uint8Array`) from `{ name, data }[]`.
#[wasm_bindgen(js_name = zipFiles)]
pub fn zip_files(entries: JsValue, compression_level: Option<i32>) -> Result<Vec<u8>, JsError> {
    let items: Vec<ZipInputEntry> = serde_wasm_bindgen::from_value(entries)
        .map_err(|e| JsError::new(&format!("entries must be {{ name, data }}[]: {e}")))?;

    let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if let Some(level) = compression_level {
        opts = opts.compression_level(Some(i64::from(level.clamp(0, 9))));
    }

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for item in items {
            validate_entry_path(&item.name)?;
            writer
                .start_file(&item.name, opts)
                .map_err(|e| JsError::new(&format!("Zip start_file error: {e}")))?;
            writer
                .write_all(&item.data)
                .map_err(|e| JsError::new(&format!("Zip write error: {e}")))?;
        }
        writer
            .finish()
            .map_err(|e| JsError::new(&format!("Zip finish error: {e}")))?;
    }
    Ok(cursor.into_inner())
}

/// Extract files from a `.zip` archive (`Uint8Array`) with built-in Zip-Slip and Zip-Bomb guards.
#[wasm_bindgen(js_name = unzipFiles)]
pub fn unzip_files(archive_bytes: &[u8], options: JsValue) -> Result<JsValue, JsError> {
    let opts: UnzipOptions = if options.is_undefined() || options.is_null() {
        UnzipOptions::default()
    } else {
        serde_wasm_bindgen::from_value(options)
            .map_err(|e| JsError::new(&format!("Invalid unzipFiles options: {e}")))?
    };
    let max_files = opts.max_files.unwrap_or(DEFAULT_MAX_FILES);
    let max_total = opts.max_total_bytes.unwrap_or(DEFAULT_MAX_TOTAL_BYTES);

    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|e| JsError::new(&format!("Invalid ZIP archive: {e}")))?;
    if archive.len() > max_files {
        return Err(JsError::new(&format!(
            "ZIP archive exceeds maxFiles limit ({} > {max_files})",
            archive.len()
        )));
    }

    let mut total_read = 0u64;
    let mut out = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| JsError::new(&format!("ZIP entry error: {e}")))?;
        if file.is_dir() {
            continue;
        }
        let name = file
            .name()
            .map_err(|e| JsError::new(&format!("ZIP entry name error: {e}")))?
            .into_owned();
        validate_entry_path(&name)?;

        let remaining = max_total.saturating_sub(total_read);
        let mut buf = Vec::new();
        let mut limited = (&mut file).take(remaining.saturating_add(1));
        limited
            .read_to_end(&mut buf)
            .map_err(|e| JsError::new(&format!("ZIP read error on '{name}': {e}")))?;
        total_read = total_read.saturating_add(buf.len() as u64);
        if total_read > max_total {
            return Err(JsError::new(&format!(
                "ZIP archive exceeds maxTotalBytes limit ({max_total} bytes)"
            )));
        }
        out.push(ZipOutputEntry { name, data: buf });
    }

    serde_wasm_bindgen::to_value(&out)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}
