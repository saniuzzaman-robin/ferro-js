use std::collections::HashMap;

use csv::{ReaderBuilder, Terminator, Trim, WriterBuilder};
use napi::bindgen_prelude::*;
use napi_derive::napi;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

#[napi(object)]
pub struct CsvParseOptions {
    /// Single ASCII delimiter byte (default: `,`).
    pub delimiter: Option<String>,
    /// Single ASCII quote byte (default: double quote).
    pub quote: Option<String>,
    /// Optional single ASCII comment prefix byte (e.g. `#`).
    pub comment: Option<String>,
    /// Allow rows with different column counts (default: false).
    pub flexible: Option<bool>,
    /// Trim leading/trailing whitespace from fields (default: false).
    pub trim: Option<bool>,
}

#[napi(object)]
pub struct CsvStringifyOptions {
    /// Single ASCII delimiter byte (default: `,`).
    pub delimiter: Option<String>,
    /// Single ASCII quote byte (default: double quote).
    pub quote: Option<String>,
    /// Prepend a UTF-8 BOM so Excel opens non-ASCII text cleanly (default: false).
    pub bom: Option<bool>,
    /// Neutralize spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) with a leading `'` (default: false).
    pub formula_safe: Option<bool>,
    /// Line ending: `"lf"` (default) or `"crlf"`.
    pub line_ending: Option<String>,
}

#[inline]
fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes)
}

#[inline]
fn is_formula_start(s: &str) -> bool {
    matches!(
        s.as_bytes().first(),
        Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')
    )
}

fn parse_ascii_byte(value: Option<&str>, name: &str, default: u8) -> Result<u8> {
    match value {
        None => Ok(default),
        Some(s) => {
            let bytes = s.as_bytes();
            if bytes.len() != 1 || !bytes[0].is_ascii() {
                return Err(Error::from_reason(format!(
                    "{name} must be a single ASCII character"
                )));
            }
            Ok(bytes[0])
        }
    }
}

fn build_reader<'a>(
    input: &'a [u8],
    has_headers: bool,
    options: Option<&CsvParseOptions>,
) -> Result<csv::Reader<&'a [u8]>> {
    let delimiter = parse_ascii_byte(
        options.and_then(|o| o.delimiter.as_deref()),
        "delimiter",
        b',',
    )?;
    let quote = parse_ascii_byte(options.and_then(|o| o.quote.as_deref()), "quote", b'"')?;
    let comment = match options.and_then(|o| o.comment.as_deref()) {
        None => None,
        Some(s) => Some(parse_ascii_byte(Some(s), "comment", b'#')?),
    };

    let mut builder = ReaderBuilder::new();
    builder
        .has_headers(has_headers)
        .delimiter(delimiter)
        .quote(quote)
        .comment(comment)
        .flexible(options.and_then(|o| o.flexible).unwrap_or(false));

    if options.and_then(|o| o.trim).unwrap_or(false) {
        builder.trim(Trim::All);
    }

    Ok(builder.from_reader(strip_bom(input)))
}

/// Parse CSV text or Buffer (auto-stripping any leading UTF-8 BOM) into a 2D array of strings.
#[napi(catch_unwind)]
pub fn parse_csv(
    input: Either<String, Buffer>,
    options: Option<CsvParseOptions>,
) -> Result<Vec<Vec<String>>> {
    let bytes: &[u8] = match &input {
        Either::A(s) => s.as_bytes(),
        Either::B(b) => b.as_ref(),
    };

    let mut reader = build_reader(bytes, false, options.as_ref())?;
    let mut rows = Vec::new();

    for record in reader.records() {
        let record = record.map_err(|e| Error::from_reason(format!("CSV parse error: {e}")))?;
        let mut row = Vec::with_capacity(record.len());
        for field in &record {
            row.push(field.to_owned());
        }
        rows.push(row);
    }

    Ok(rows)
}

/// Parse CSV text using the first row as object keys (auto-stripping any leading UTF-8 BOM).
#[napi(catch_unwind)]
pub fn parse_csv_records(
    input: Either<String, Buffer>,
    options: Option<CsvParseOptions>,
) -> Result<Vec<HashMap<String, String>>> {
    let bytes: &[u8] = match &input {
        Either::A(s) => s.as_bytes(),
        Either::B(b) => b.as_ref(),
    };

    let mut reader = build_reader(bytes, true, options.as_ref())?;
    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| Error::from_reason(format!("CSV header parse error: {e}")))?
        .iter()
        .map(ToOwned::to_owned)
        .collect();

    let mut out = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| Error::from_reason(format!("CSV parse error: {e}")))?;
        let mut map = HashMap::with_capacity(headers.len());
        for (i, header) in headers.iter().enumerate() {
            let val = record.get(i).unwrap_or("");
            map.insert(header.clone(), val.to_owned());
        }
        out.push(map);
    }

    Ok(out)
}

/// Serialize a 2D array of strings into RFC 4180 CSV text.
#[napi(catch_unwind)]
pub fn stringify_csv(
    rows: Vec<Vec<String>>,
    options: Option<CsvStringifyOptions>,
) -> Result<String> {
    let delimiter = parse_ascii_byte(
        options.as_ref().and_then(|o| o.delimiter.as_deref()),
        "delimiter",
        b',',
    )?;
    let quote = parse_ascii_byte(
        options.as_ref().and_then(|o| o.quote.as_deref()),
        "quote",
        b'"',
    )?;
    let bom = options.as_ref().and_then(|o| o.bom).unwrap_or(false);
    let formula_safe = options
        .as_ref()
        .and_then(|o| o.formula_safe)
        .unwrap_or(false);
    let terminator = match options.as_ref().and_then(|o| o.line_ending.as_deref()) {
        None | Some("lf") | Some("LF") => Terminator::Any(b'\n'),
        Some("crlf") | Some("CRLF") => Terminator::CRLF,
        Some(other) => {
            return Err(Error::from_reason(format!(
                "Invalid lineEnding '{other}' (expected 'lf' or 'crlf')"
            )))
        }
    };

    let mut buf = Vec::with_capacity(rows.len() * 32 + 3);
    if bom {
        buf.extend_from_slice(UTF8_BOM);
    }

    let mut writer = WriterBuilder::new()
        .delimiter(delimiter)
        .quote(quote)
        .terminator(terminator)
        .from_writer(buf);

    if formula_safe {
        let mut safe_row: Vec<std::borrow::Cow<'_, str>> = Vec::new();
        for row in &rows {
            safe_row.clear();
            for cell in row {
                if is_formula_start(cell) {
                    safe_row.push(std::borrow::Cow::Owned(format!("'{cell}")));
                } else {
                    safe_row.push(std::borrow::Cow::Borrowed(cell.as_str()));
                }
            }
            writer
                .write_record(safe_row.iter().map(|c| c.as_ref()))
                .map_err(|e| Error::from_reason(format!("CSV write error: {e}")))?;
        }
    } else {
        for row in &rows {
            writer
                .write_record(row)
                .map_err(|e| Error::from_reason(format!("CSV write error: {e}")))?;
        }
    }

    let bytes = writer
        .into_inner()
        .map_err(|e| Error::from_reason(format!("CSV flush error: {e}")))?;

    String::from_utf8(bytes).map_err(|e| Error::from_reason(format!("CSV UTF-8 error: {e}")))
}
