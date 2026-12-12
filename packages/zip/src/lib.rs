use std::io::{Cursor, Read, Write};
use std::path::{Component, Path};

use napi::bindgen_prelude::*;
use napi_derive::napi;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Default safety limit: 100 MB total uncompressed output to protect against Zip Bombs.
const DEFAULT_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
const DEFAULT_MAX_FILES: usize = 10_000;

#[napi(object)]
pub struct ZipEntry {
    pub name: String,
    pub data: Buffer,
}

#[napi(object)]
pub struct ZipFileInfo {
    pub name: String,
    pub compressed_size: i64,
    pub uncompressed_size: i64,
    pub is_dir: bool,
}

#[napi(object)]
pub struct ZipOptions {
    /// Deflate compression level 0..=9 (0 = stored/no compression, default: 6).
    pub level: Option<u32>,
}

#[napi(object)]
pub struct UnzipOptions {
    /// Maximum total uncompressed bytes allowed (default: 100 MB). Protects against Zip Bombs.
    pub max_total_bytes: Option<i64>,
    /// Maximum number of files allowed in the archive (default: 10,000).
    pub max_files: Option<u32>,
}

fn validate_safe_entry_path(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('\0') || name.contains('\\') {
        return Err(Error::from_reason(format!(
            "Unsafe archive entry path (Zip Slip blocked): '{name}'"
        )));
    }
    if name.starts_with('/') {
        return Err(Error::from_reason(format!(
            "Unsafe archive entry path (Zip Slip blocked): '{name}'"
        )));
    }
    for segment in name.split('/') {
        if segment == ".." || (segment.len() >= 2 && segment.as_bytes()[1] == b':') {
            return Err(Error::from_reason(format!(
                "Unsafe archive entry path (Zip Slip blocked): '{name}'"
            )));
        }
    }
    let path = Path::new(name);
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::from_reason(format!(
                    "Unsafe archive entry path (Zip Slip blocked): '{name}'"
                )));
            }
        }
    }
    Ok(())
}

/// Create a ZIP archive buffer from an array of `{ name, data }` entries.
#[napi(catch_unwind)]
pub fn zip_files(entries: Vec<ZipEntry>, options: Option<ZipOptions>) -> Result<Buffer> {
    let level = options.and_then(|o| o.level).unwrap_or(6);
    if level > 9 {
        return Err(Error::from_reason(
            "Compression level must be between 0 and 9",
        ));
    }

    let file_opts = if level == 0 {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    } else {
        SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(level as i64))
    };

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for entry in entries {
            validate_safe_entry_path(&entry.name)?;
            writer
                .start_file(&entry.name, file_opts)
                .map_err(|e| Error::from_reason(format!("Failed to add '{}': {e}", entry.name)))?;
            writer.write_all(entry.data.as_ref()).map_err(|e| {
                Error::from_reason(format!("Failed to write '{}': {e}", entry.name))
            })?;
        }
        writer
            .finish()
            .map_err(|e| Error::from_reason(format!("Failed to finalize zip: {e}")))?;
    }

    Ok(Buffer::from(cursor.into_inner()))
}

/// List entries in a ZIP buffer without decompressing file contents.
#[napi(catch_unwind)]
pub fn list_zip(buffer: Buffer) -> Result<Vec<ZipFileInfo>> {
    let mut archive = ZipArchive::new(Cursor::new(buffer.as_ref()))
        .map_err(|e| Error::from_reason(format!("Invalid zip archive: {e}")))?;

    let mut out = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| Error::from_reason(format!("Failed to read zip entry {i}: {e}")))?;
        let name = file
            .name()
            .map_err(|e| Error::from_reason(format!("Invalid UTF-8 zip entry name at {i}: {e}")))?
            .into_owned();
        out.push(ZipFileInfo {
            name,
            compressed_size: file.compressed_size() as i64,
            uncompressed_size: file.size() as i64,
            is_dir: file.is_dir(),
        });
    }
    Ok(out)
}

/// Extract all non-directory files from a ZIP buffer with Zip-Slip and Zip-Bomb protection.
#[napi(catch_unwind)]
pub fn unzip_files(buffer: Buffer, options: Option<UnzipOptions>) -> Result<Vec<ZipEntry>> {
    let max_total_bytes: u64 = match options.as_ref().and_then(|o| o.max_total_bytes) {
        Some(v) if v > 0 => v as u64,
        Some(_) => {
            return Err(Error::from_reason(
                "maxTotalBytes must be a positive integer",
            ))
        }
        None => DEFAULT_MAX_TOTAL_BYTES,
    };
    let max_files = options
        .as_ref()
        .and_then(|o| o.max_files)
        .map(|v| v as usize)
        .unwrap_or(DEFAULT_MAX_FILES);

    let mut archive = ZipArchive::new(Cursor::new(buffer.as_ref()))
        .map_err(|e| Error::from_reason(format!("Invalid zip archive: {e}")))?;

    if archive.len() > max_files {
        return Err(Error::from_reason(format!(
            "Archive contains {} entries, exceeding maxFiles limit ({max_files})",
            archive.len()
        )));
    }

    let mut entries = Vec::with_capacity(archive.len());
    let mut total_bytes: u64 = 0;

    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| Error::from_reason(format!("Failed to read zip entry {i}: {e}")))?;

        if file.is_dir() {
            continue;
        }

        let name = file
            .name()
            .map_err(|e| Error::from_reason(format!("Invalid UTF-8 zip entry name at {i}: {e}")))?
            .into_owned();
        validate_safe_entry_path(&name)?;

        let remaining = max_total_bytes.saturating_sub(total_bytes);
        let mut limited = file.take(remaining.saturating_add(1));
        let mut data = Vec::new();
        limited
            .read_to_end(&mut data)
            .map_err(|e| Error::from_reason(format!("Failed to decompress '{name}': {e}")))?;

        if data.len() as u64 > remaining {
            return Err(Error::from_reason(format!(
                "Uncompressed archive size exceeds maxTotalBytes limit ({max_total_bytes})"
            )));
        }

        total_bytes += data.len() as u64;
        entries.push(ZipEntry {
            name,
            data: Buffer::from(data),
        });
    }

    Ok(entries)
}
