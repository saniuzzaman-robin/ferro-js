use std::io::Cursor;

use calamine::{Data, Range, Reader, Xlsx};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rust_xlsxwriter::Workbook;

const EXCEL_MAX_ROWS: usize = 1_048_576;
const EXCEL_MAX_COLS: usize = 16_384;

#[napi(object)]
pub struct SheetData {
    pub name: String,
    pub rows: Vec<Vec<serde_json::Value>>,
}

#[inline]
fn cell_to_json(cell: &Data) -> serde_json::Value {
    match cell {
        Data::Empty => serde_json::Value::Null,
        Data::String(s) => serde_json::Value::String(s.clone()),
        Data::Int(i) => serde_json::Value::from(*i),
        Data::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Data::Bool(b) => serde_json::Value::Bool(*b),
        Data::DateTime(dt) => serde_json::Number::from_f64(dt.as_f64())
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Data::DateTimeIso(s) | Data::DurationIso(s) => serde_json::Value::String(s.clone()),
        Data::Error(err) => serde_json::Value::String(format!("{err:?}")),
    }
}

fn range_to_rows(range: &Range<Data>) -> Vec<Vec<serde_json::Value>> {
    let (height, width) = range.get_size();
    let mut rows = Vec::with_capacity(height);
    for row in range.rows() {
        let mut out = Vec::with_capacity(width);
        for cell in row {
            out.push(cell_to_json(cell));
        }
        rows.push(out);
    }
    rows
}

/// List all sheet names in an `.xlsx` buffer without parsing cell data.
#[napi]
pub fn get_sheet_names(buffer: Buffer) -> Result<Vec<String>> {
    let cursor = Cursor::new(buffer.as_ref());
    let workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;
    Ok(workbook.sheet_names().to_vec())
}

/// Read a single named sheet from an `.xlsx` buffer (avoids parsing unused sheets).
#[napi]
pub fn read_xlsx_sheet(buffer: Buffer, sheet_name: String) -> Result<SheetData> {
    let cursor = Cursor::new(buffer.as_ref());
    let mut workbook: Xlsx<_> = Xlsx::new(cursor)
        .map_err(|e| Error::from_reason(format!("Failed to open xlsx workbook: {e}")))?;
    let range = workbook
        .worksheet_range(&sheet_name)
        .map_err(|e| Error::from_reason(format!("Failed to read sheet '{sheet_name}': {e}")))?;
    Ok(SheetData {
        name: sheet_name,
        rows: range_to_rows(&range),
    })
}

/// Read all sheets from an `.xlsx` buffer using `calamine`.
#[napi]
pub fn read_xlsx(buffer: Buffer) -> Result<Vec<SheetData>> {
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
            rows: range_to_rows(&range),
        });
    }

    Ok(sheets)
}

/// Write sheets and rows into an `.xlsx` buffer using `rust_xlsxwriter`.
/// Validates Excel's row (1,048,576) and column (16,384) limits to prevent silent truncation.
#[napi]
pub fn write_xlsx(sheets: Vec<SheetData>) -> Result<Buffer> {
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

        for (r_idx, row) in sheet.rows.iter().enumerate() {
            if row.len() > EXCEL_MAX_COLS {
                return Err(Error::from_reason(format!(
                    "Row {r_idx} in sheet '{}' exceeds Excel max column limit ({EXCEL_MAX_COLS})",
                    sheet.name
                )));
            }
            let r = r_idx as u32;
            for (c_idx, value) in row.iter().enumerate() {
                let c = c_idx as u16;
                match value {
                    serde_json::Value::Null => {}
                    serde_json::Value::Bool(b) => {
                        worksheet
                            .write_boolean(r, c, *b)
                            .map_err(|e| Error::from_reason(e.to_string()))?;
                    }
                    serde_json::Value::Number(n) => {
                        if let Some(f) = n.as_f64() {
                            if f.is_finite() {
                                worksheet
                                    .write_number(r, c, f)
                                    .map_err(|e| Error::from_reason(e.to_string()))?;
                            }
                        }
                    }
                    serde_json::Value::String(s) => {
                        worksheet
                            .write_string(r, c, s)
                            .map_err(|e| Error::from_reason(e.to_string()))?;
                    }
                    other => {
                        worksheet
                            .write_string(r, c, other.to_string())
                            .map_err(|e| Error::from_reason(e.to_string()))?;
                    }
                }
            }
        }
    }

    let bytes = workbook
        .save_to_buffer()
        .map_err(|e| Error::from_reason(format!("Failed to write xlsx buffer: {e}")))?;

    Ok(Buffer::from(bytes))
}
