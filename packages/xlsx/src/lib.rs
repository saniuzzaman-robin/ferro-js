use std::io::Cursor;

use calamine::{Data, Range, Reader, Xlsx};
use ferro_core::BlockingTask;
use ferro_core::ExtendedJson;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rust_xlsxwriter::{Format, Workbook};

const EXCEL_MAX_ROWS: usize = 1_048_576;
const EXCEL_MAX_COLS: usize = 16_384;
const DEFAULT_MAX_CELLS: u64 = 5_000_000;
const DATE_FORMAT: &str = "yyyy-mm-dd";
const DATETIME_FORMAT: &str = "yyyy-mm-dd hh:mm:ss";
const MS_PER_DAY: i64 = 86_400_000;
/// Excel serial number of 1970-01-01.
const UNIX_EPOCH_SERIAL: f64 = 25_569.0;

#[napi(object)]
pub struct SheetData {
    pub name: String,
    #[napi(ts_type = "Array<Array<any>>")]
    pub rows: Vec<Vec<ExtendedJson>>,
}

#[napi(object)]
pub struct ReadXlsxOptions {
    /// Keep raw Excel numeric date serials instead of converting to ISO-8601 strings (default: false).
    pub raw_dates: Option<bool>,
    /// Maximum number of cells (rows x columns, counted from A1) to materialize across all
    /// sheets read; larger workbooks are rejected (default: 5,000,000).
    pub max_cells: Option<u32>,
}

#[napi(object)]
pub struct WriteXlsxOptions {
    /// Bold the first row of each sheet (default: false).
    pub bold_header: Option<bool>,
    /// Freeze the first row so headers stay visible while scrolling (default: false).
    pub freeze_header: Option<bool>,
    /// Auto-fit column widths to cell content (default: false).
    pub auto_fit: Option<bool>,
}

#[inline]
fn cell_to_json(cell: &Data, raw_dates: bool) -> serde_json::Value {
    match cell {
        Data::Empty => serde_json::Value::Null,
        Data::String(s) => serde_json::Value::String(s.clone()),
        Data::Int(i) => serde_json::Value::from(*i),
        Data::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Data::Bool(b) => serde_json::Value::Bool(*b),
        Data::DateTime(dt) => {
            if !raw_dates {
                if let Some(naive) = dt.as_datetime() {
                    return serde_json::Value::String(format!("{}T{}", naive.date(), naive.time()));
                }
            }
            serde_json::Number::from_f64(dt.as_f64())
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null)
        }
        Data::DateTimeIso(s) | Data::DurationIso(s) => serde_json::Value::String(s.clone()),
        Data::Error(err) => serde_json::Value::String(err.to_string()),
    }
}

/// Convert a sheet range to rows anchored at A1: `calamine` ranges start at the first non-empty
/// cell, so leading empty rows/columns are padded back in. `budget` is the remaining cell
/// allowance (`maxCells`) and is reduced by what this sheet needs.
fn range_to_rows(
    range: &Range<Data>,
    raw_dates: bool,
    sheet: &str,
    budget: &mut u64,
) -> Result<Vec<Vec<ExtendedJson>>> {
    let Some((start_row, start_col)) = range.start() else {
        return Ok(Vec::new());
    };
    let (height, width) = range.get_size();
    let total_rows = start_row as u64 + height as u64;
    let total_cols = start_col as u64 + width as u64;
    let cells = total_rows.saturating_mul(total_cols);
    if cells > *budget {
        return Err(Error::from_reason(format!(
            "Sheet '{sheet}' spans {total_rows} rows x {total_cols} columns, which exceeds the maxCells limit; raise `maxCells` to read it"
        )));
    }
    *budget -= cells;

    let pad_cols = start_col as usize;
    let mut rows: Vec<Vec<ExtendedJson>> = Vec::with_capacity(total_rows as usize);
    rows.extend((0..start_row).map(|_| Vec::new()));
    for row in range.rows() {
        let mut out = Vec::with_capacity(pad_cols + width);
        out.extend((0..pad_cols).map(|_| ExtendedJson(serde_json::Value::Null)));
        out.extend(
            row.iter()
                .map(|cell| ExtendedJson(cell_to_json(cell, raw_dates))),
        );
        rows.push(out);
    }
    Ok(rows)
}

fn max_cells(options: Option<&ReadXlsxOptions>) -> u64 {
    options
        .and_then(|o| o.max_cells)
        .map_or(DEFAULT_MAX_CELLS, u64::from)
}

/// List all sheet names in an `.xlsx` buffer without parsing cell data.
#[napi(catch_unwind)]
pub fn get_sheet_names(buffer: Buffer) -> Result<Vec<String>> {
    let cursor = Cursor::new(buffer.as_ref());
    let workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;
    Ok(workbook.sheet_names().to_vec())
}

/// Read a single named sheet from an `.xlsx` buffer (avoids parsing unused sheets).
#[napi(catch_unwind)]
pub fn read_xlsx_sheet(
    buffer: Buffer,
    sheet_name: String,
    options: Option<ReadXlsxOptions>,
) -> Result<SheetData> {
    let raw_dates = options.as_ref().and_then(|o| o.raw_dates).unwrap_or(false);
    let mut budget = max_cells(options.as_ref());
    let cursor = Cursor::new(buffer.as_ref());
    let mut workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;
    let range = workbook
        .worksheet_range(&sheet_name)
        .map_err(|e| Error::from_reason(format!("Failed to read sheet '{sheet_name}': {e}")))?;
    Ok(SheetData {
        rows: range_to_rows(&range, raw_dates, &sheet_name, &mut budget)?,
        name: sheet_name,
    })
}

/// Read all sheets from an `.xlsx` buffer using `calamine`.
#[napi(catch_unwind)]
pub fn read_xlsx(buffer: Buffer, options: Option<ReadXlsxOptions>) -> Result<Vec<SheetData>> {
    let raw_dates = options.as_ref().and_then(|o| o.raw_dates).unwrap_or(false);
    let mut budget = max_cells(options.as_ref());
    let cursor = Cursor::new(buffer.as_ref());
    let mut workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;

    let sheet_names = workbook.sheet_names().to_vec();
    let mut sheets = Vec::with_capacity(sheet_names.len());

    for name in sheet_names {
        let range = workbook
            .worksheet_range(&name)
            .map_err(|e| Error::from_reason(format!("Failed to read sheet '{name}': {e}")))?;
        sheets.push(SheetData {
            rows: range_to_rows(&range, raw_dates, &name, &mut budget)?,
            name,
        });
    }

    Ok(sheets)
}

enum ExtendedCell {
    /// Unix epoch milliseconds from a JS `Date`.
    Date(i64),
    /// A JS `BigInt`, written as an Excel number (Excel only stores doubles).
    Number(f64),
}

/// Recognise the Extended JSON wrappers `ferro_core::ExtendedJson` emits for `Date` and `BigInt`.
fn extended_cell(map: &serde_json::Map<String, serde_json::Value>) -> Option<ExtendedCell> {
    if map.len() != 1 {
        return None;
    }
    let long = |v: &serde_json::Value| v.get("$numberLong")?.as_str()?.parse::<i64>().ok();
    if let Some(date) = map.get("$date") {
        return long(date).map(ExtendedCell::Date);
    }
    map.get("$numberLong")?
        .as_str()?
        .parse::<i64>()
        .ok()
        .map(|n| ExtendedCell::Number(n as f64))
}

/// Write sheets and rows into an `.xlsx` buffer using `rust_xlsxwriter`.
/// Validates Excel's row (1,048,576) and column (16,384) limits to prevent silent truncation.
#[napi(catch_unwind)]
pub fn write_xlsx(sheets: Vec<SheetData>, options: Option<WriteXlsxOptions>) -> Result<Buffer> {
    let bold_header = options
        .as_ref()
        .and_then(|o| o.bold_header)
        .unwrap_or(false);
    let freeze_header = options
        .as_ref()
        .and_then(|o| o.freeze_header)
        .unwrap_or(false);
    let auto_fit = options.as_ref().and_then(|o| o.auto_fit).unwrap_or(false);

    let header_fmt = Format::new().set_bold();
    let plain_fmt = Format::new();
    let mut workbook = Workbook::new();

    for sheet in sheets {
        if sheet.rows.len() > EXCEL_MAX_ROWS {
            return Err(Error::from_reason(format!(
                "Sheet '{}' exceeds Excel max row limit ({EXCEL_MAX_ROWS})",
                sheet.name
            )));
        }

        let worksheet = workbook.add_worksheet();
        worksheet
            .set_name(&sheet.name)
            .map_err(|e| Error::from_reason(format!("Invalid sheet name '{}': {e}", sheet.name)))?;

        if freeze_header {
            worksheet
                .set_freeze_panes(1, 0)
                .map_err(|e| Error::from_reason(e.to_string()))?;
        }

        for (r_idx, row) in sheet.rows.iter().enumerate() {
            if row.len() > EXCEL_MAX_COLS {
                return Err(Error::from_reason(format!(
                    "Row {r_idx} in sheet '{}' exceeds Excel max column limit ({EXCEL_MAX_COLS})",
                    sheet.name
                )));
            }
            let r = r_idx as u32;
            let fmt = if bold_header && r_idx == 0 {
                &header_fmt
            } else {
                &plain_fmt
            };
            for (c_idx, value) in row.iter().enumerate() {
                let c = c_idx as u16;
                let written = match &value.0 {
                    serde_json::Value::Null => continue,
                    serde_json::Value::Bool(b) => {
                        worksheet.write_boolean_with_format(r, c, *b, fmt)
                    }
                    serde_json::Value::Number(n) => match n.as_f64().filter(|f| f.is_finite()) {
                        Some(f) => worksheet.write_number_with_format(r, c, f, fmt),
                        None => continue,
                    },
                    serde_json::Value::String(s) => {
                        worksheet.write_string_with_format(r, c, s, fmt)
                    }
                    serde_json::Value::Object(map) => match extended_cell(map) {
                        Some(ExtendedCell::Date(ms)) => {
                            let serial = ms as f64 / MS_PER_DAY as f64 + UNIX_EPOCH_SERIAL;
                            let num_format = if ms.rem_euclid(MS_PER_DAY) == 0 {
                                DATE_FORMAT
                            } else {
                                DATETIME_FORMAT
                            };
                            let date_fmt = fmt.clone().set_num_format(num_format);
                            worksheet.write_number_with_format(r, c, serial, &date_fmt)
                        }
                        Some(ExtendedCell::Number(f)) => {
                            worksheet.write_number_with_format(r, c, f, fmt)
                        }
                        None => worksheet.write_string_with_format(r, c, value.0.to_string(), fmt),
                    },
                    other => worksheet.write_string_with_format(r, c, other.to_string(), fmt),
                };
                written.map_err(|e| Error::from_reason(e.to_string()))?;
            }
        }
        if auto_fit {
            worksheet.autofit();
        }
    }

    let bytes = workbook
        .save_to_buffer()
        .map_err(|e| Error::from_reason(format!("Failed to write xlsx buffer: {e}")))?;

    Ok(Buffer::from(bytes))
}

/// Async twin of `readXlsx`: parses on the libuv thread pool so the event loop stays free.
#[napi(ts_return_type = "Promise<Array<SheetData>>")]
pub fn read_xlsx_async(
    buffer: Buffer,
    options: Option<ReadXlsxOptions>,
) -> AsyncTask<BlockingTask<Vec<SheetData>>> {
    AsyncTask::new(BlockingTask::new(move || read_xlsx(buffer, options)))
}

/// Async twin of `writeXlsx`: builds the workbook on the libuv thread pool.
#[napi(ts_return_type = "Promise<Buffer>")]
pub fn write_xlsx_async(
    sheets: Vec<SheetData>,
    options: Option<WriteXlsxOptions>,
) -> AsyncTask<BlockingTask<Buffer>> {
    AsyncTask::new(BlockingTask::new(move || write_xlsx(sheets, options)))
}
