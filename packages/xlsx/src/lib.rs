use std::io::Cursor;

use calamine::{Data, Range, Reader, Xlsx};
use ferro_core::Json;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rust_xlsxwriter::{Format, Workbook};

const EXCEL_MAX_ROWS: usize = 1_048_576;
const EXCEL_MAX_COLS: usize = 16_384;

#[napi(object)]
pub struct SheetData {
    pub name: String,
    #[napi(ts_type = "Array<Array<any>>")]
    pub rows: Vec<Vec<Json>>,
}

#[napi(object)]
pub struct ReadXlsxOptions {
    /// Keep raw Excel numeric date serials instead of converting to ISO-8601 strings (default: false).
    pub raw_dates: Option<bool>,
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
        Data::Error(err) => serde_json::Value::String(format!("{err:?}")),
    }
}

fn range_to_rows(range: &Range<Data>, raw_dates: bool) -> Vec<Vec<Json>> {
    let (height, width) = range.get_size();
    let mut rows = Vec::with_capacity(height);
    for row in range.rows() {
        let mut out = Vec::with_capacity(width);
        for cell in row {
            out.push(Json(cell_to_json(cell, raw_dates)));
        }
        rows.push(out);
    }
    rows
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
    let raw_dates = options.and_then(|o| o.raw_dates).unwrap_or(false);
    let cursor = Cursor::new(buffer.as_ref());
    let mut workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;
    let range = workbook
        .worksheet_range(&sheet_name)
        .map_err(|e| Error::from_reason(format!("Failed to read sheet '{sheet_name}': {e}")))?;
    Ok(SheetData {
        name: sheet_name,
        rows: range_to_rows(&range, raw_dates),
    })
}

/// Read all sheets from an `.xlsx` buffer using `calamine`.
#[napi(catch_unwind)]
pub fn read_xlsx(buffer: Buffer, options: Option<ReadXlsxOptions>) -> Result<Vec<SheetData>> {
    let raw_dates = options.and_then(|o| o.raw_dates).unwrap_or(false);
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
            name,
            rows: range_to_rows(&range, raw_dates),
        });
    }

    Ok(sheets)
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
            let use_bold = bold_header && r_idx == 0;
            for (c_idx, value) in row.iter().enumerate() {
                let c = c_idx as u16;
                match &value.0 {
                    serde_json::Value::Null => {}
                    serde_json::Value::Bool(b) => {
                        if use_bold {
                            worksheet
                                .write_boolean_with_format(r, c, *b, &header_fmt)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        } else {
                            worksheet
                                .write_boolean(r, c, *b)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        }
                    }
                    serde_json::Value::Number(n) => {
                        if let Some(f) = n.as_f64() {
                            if f.is_finite() {
                                if use_bold {
                                    worksheet
                                        .write_number_with_format(r, c, f, &header_fmt)
                                        .map_err(|e| Error::from_reason(e.to_string()))?;
                                } else {
                                    worksheet
                                        .write_number(r, c, f)
                                        .map_err(|e| Error::from_reason(e.to_string()))?;
                                }
                            }
                        }
                    }
                    serde_json::Value::String(s) => {
                        if use_bold {
                            worksheet
                                .write_string_with_format(r, c, s, &header_fmt)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        } else {
                            worksheet
                                .write_string(r, c, s)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        }
                    }
                    other => {
                        let s = other.to_string();
                        if use_bold {
                            worksheet
                                .write_string_with_format(r, c, s, &header_fmt)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        } else {
                            worksheet
                                .write_string(r, c, s)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
                        }
                    }
                }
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
