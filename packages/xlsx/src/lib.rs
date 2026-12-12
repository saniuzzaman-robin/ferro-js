use std::io::Cursor;

use calamine::{Data, Reader, Xlsx};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use rust_xlsxwriter::Workbook;

#[napi(object)]
pub struct SheetData {
    pub name: String,
    pub rows: Vec<Vec<serde_json::Value>>,
}

/// Read an `.xlsx` buffer into an array of sheets and rows using `calamine`.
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

        let rows = range
            .rows()
            .map(|row| {
                row.iter()
                    .map(|cell| match cell {
                        Data::Empty => serde_json::Value::Null,
                        Data::String(s) => serde_json::Value::String(s.clone()),
                        Data::Int(i) => serde_json::json!(i),
                        Data::Float(f) => serde_json::json!(f),
                        Data::Bool(b) => serde_json::Value::Bool(*b),
                        Data::DateTime(dt) => serde_json::json!(dt.as_f64()),
                        Data::DateTimeIso(s) | Data::DurationIso(s) => {
                            serde_json::Value::String(s.clone())
                        }
                        Data::Error(err) => serde_json::Value::String(format!("{err:?}")),
                    })
                    .collect()
            })
            .collect();

        sheets.push(SheetData { name, rows });
    }

    Ok(sheets)
}

/// Write sheets and rows into an `.xlsx` buffer using `rust_xlsxwriter`.
#[napi]
pub fn write_xlsx(sheets: Vec<SheetData>) -> Result<Buffer> {
    let mut workbook = Workbook::new();

    for sheet in sheets {
        let worksheet = workbook.add_worksheet();
        worksheet
            .set_name(&sheet.name)
            .map_err(|e| Error::from_reason(format!("Invalid sheet name '{}': {e}", sheet.name)))?;

        for (r_idx, row) in sheet.rows.iter().enumerate() {
            for (c_idx, value) in row.iter().enumerate() {
                let r = r_idx as u32;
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
                            worksheet
                                .write_number(r, c, f)
                                .map_err(|e| Error::from_reason(e.to_string()))?;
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
