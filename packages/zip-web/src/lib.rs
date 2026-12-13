use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export interface ZipEntry {
  name: string;
  data: Uint8Array;
}

export interface UnzipOptions {
  maxFiles?: number;
  maxTotalBytes?: number;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "UnzipOptions")]
    pub type IUnzipOptions;
}

const DEFAULT_MAX_FILES: usize = 10_000;
const DEFAULT_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

#[derive(Deserialize)]
struct ZipInputEntry {
    name: String,
    #[serde(with = "serde_bytes")]
    data: Vec<u8>,
}

#[derive(Serialize)]
struct ZipOutputEntry {
    name: String,
    #[serde(with = "serde_bytes")]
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

/// Create a Deflate-compressed `.zip` archive (`Uint8Array`) from `{ name, data: Uint8Array }[]`.
#[wasm_bindgen(js_name = zipFiles)]
pub fn zip_files(
    #[wasm_bindgen(unchecked_param_type = "Array<ZipEntry>")] entries: JsValue,
    compression_level: Option<i32>,
) -> Result<Vec<u8>, JsError> {
    let items: Vec<ZipInputEntry> = serde_wasm_bindgen::from_value(entries).map_err(|e| {
        JsError::new(&format!(
            "entries must be {{ name, data: Uint8Array }}[]: {e}"
        ))
    })?;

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
#[wasm_bindgen(js_name = unzipFiles, unchecked_return_type = "Array<ZipEntry>")]
pub fn unzip_files(
    archive_bytes: &[u8],
    options: Option<IUnzipOptions>,
) -> Result<JsValue, JsError> {
    let opts: UnzipOptions = match options.map(JsValue::from) {
        Some(v) if !v.is_undefined() && !v.is_null() => serde_wasm_bindgen::from_value(v)
            .map_err(|e| JsError::new(&format!("Invalid unzipFiles options: {e}")))?,
        _ => UnzipOptions::default(),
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
