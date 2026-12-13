use std::io::{Cursor, Read, Write};
use std::path::{Component, Path};

use ferro_core::BlockingTask;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipArchive, ZipWriter};

/// Default safety limit: 100 MB total uncompressed output to protect against Zip Bombs.
const DEFAULT_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
const DEFAULT_MAX_FILES: usize = 10_000;

#[napi(object)]
pub struct ZipEntry {
    pub name: String,
    pub data: Buffer,
    /// Modification time as `YYYY-MM-DDTHH:MM:SS` (ZIP stores local time without a zone, 1980-2107).
    /// Optional when zipping; filled in when unzipping if the archive has one.
    pub mtime: Option<String>,
    /// Unix permission bits (e.g. `0o644`). Optional when zipping; filled in when unzipping
    /// if the archive records them.
    pub mode: Option<u32>,
}

#[napi(object)]
pub struct ZipFileInfo {
    pub name: String,
    pub compressed_size: i64,
    pub uncompressed_size: i64,
    pub is_dir: bool,
    /// Modification time as `YYYY-MM-DDTHH:MM:SS` (no zone), if the entry has a valid one.
    pub mtime: Option<String>,
    /// Unix permission bits, if the archive records them.
    pub mode: Option<u32>,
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

const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn unsafe_path(name: &str, why: &str) -> Error {
    Error::from_reason(format!("Unsafe archive entry path ({why}): '{name}'"))
}

/// Reject entry names that could escape the extraction root or can't be created on Windows:
/// absolute paths, `..`, backslashes, NUL, `:` anywhere (drive letters, NTFS streams), reserved
/// device names (`CON`, `NUL.txt`, ...) and segments ending in `.` or a space.
fn validate_safe_entry_path(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('\0') || name.contains('\\') || name.starts_with('/') {
        return Err(unsafe_path(name, "Zip Slip blocked"));
    }
    for segment in name.split('/') {
        if segment == ".." || segment.as_bytes().get(1) == Some(&b':') {
            return Err(unsafe_path(name, "Zip Slip blocked"));
        }
        if segment.contains(':') {
            return Err(unsafe_path(name, "':' is not allowed"));
        }
        if segment != "." && segment.ends_with(['.', ' ']) {
            return Err(unsafe_path(
                name,
                "segments must not end with '.' or a space",
            ));
        }
        let stem = segment.split('.').next().unwrap_or(segment).trim_end();
        if WINDOWS_RESERVED
            .iter()
            .any(|reserved| stem.eq_ignore_ascii_case(reserved))
        {
            return Err(unsafe_path(name, "reserved Windows device name"));
        }
    }
    for component in Path::new(name).components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(unsafe_path(name, "Zip Slip blocked"));
            }
        }
    }
    Ok(())
}

fn format_mtime(dt: Option<DateTime>) -> Option<String> {
    let dt = dt.filter(DateTime::is_valid)?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    ))
}

fn parse_mtime(name: &str, value: &str) -> Result<DateTime> {
    let bad = || {
        Error::from_reason(format!(
            "Invalid mtime '{value}' for '{name}' (expected YYYY-MM-DDTHH:MM:SS between 1980 and 2107)"
        ))
    };
    let b = value.as_bytes();
    let digits_ok =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    if b.len() != 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || ![0..4, 5..7, 8..10, 11..13, 14..16, 17..19]
            .into_iter()
            .all(digits_ok)
    {
        return Err(bad());
    }
    let n = |r: std::ops::Range<usize>| value[r].parse::<u16>().map_err(|_| bad());
    DateTime::from_date_and_time(
        n(0..4)?,
        n(5..7)? as u8,
        n(8..10)? as u8,
        n(11..13)? as u8,
        n(14..16)? as u8,
        n(17..19)? as u8,
    )
    .map_err(|_| bad())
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
            let mut opts = file_opts;
            if let Some(mtime) = &entry.mtime {
                opts = opts.last_modified_time(parse_mtime(&entry.name, mtime)?);
            }
            if let Some(mode) = entry.mode {
                // On Windows the zip crate defaults to the DOS host system, which ignores the Unix
                // mode bits; mark the entry as Unix so the mode survives on every platform.
                opts = opts.unix_permissions(mode).system(System::Unix);
            }
            writer
                .start_file(&entry.name, opts)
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
            mtime: format_mtime(file.last_modified()),
            mode: file.unix_mode(),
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

        let mtime = format_mtime(file.last_modified());
        let mode = file.unix_mode();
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
            mtime,
            mode,
        });
    }

    Ok(entries)
}

/// Async twin of `zipFiles`: compresses on the libuv thread pool.
#[napi(ts_return_type = "Promise<Buffer>")]
pub fn zip_files_async(
    entries: Vec<ZipEntry>,
    options: Option<ZipOptions>,
) -> AsyncTask<BlockingTask<Buffer>> {
    AsyncTask::new(BlockingTask::new(move || zip_files(entries, options)))
}

/// Async twin of `unzipFiles`: decompresses on the libuv thread pool.
#[napi(ts_return_type = "Promise<Array<ZipEntry>>")]
pub fn unzip_files_async(
    buffer: Buffer,
    options: Option<UnzipOptions>,
) -> AsyncTask<BlockingTask<Vec<ZipEntry>>> {
    AsyncTask::new(BlockingTask::new(move || unzip_files(buffer, options)))
}
