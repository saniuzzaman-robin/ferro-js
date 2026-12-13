use std::io::Cursor;

use calamine::{Data, Reader, Xlsx};
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export type XlsxCellValue = string | number | boolean | null;

export interface XlsxSheet {
  name: string;
  rows: XlsxCellValue[][];
}

export interface XlsxSheetInput {
  name: string;
  rows: XlsxCellValue[][];
  boldHeader?: boolean;
  freezeHeader?: boolean;
  autoFit?: boolean;
}
"#;

#[derive(Serialize)]
struct XlsxSheetOutput {
    name: String,
    rows: Vec<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct XlsxSheetInput {
    name: String,
    rows: Vec<Vec<Value>>,
    bold_header: Option<bool>,
    freeze_header: Option<bool>,
    auto_fit: Option<bool>,
}

fn cell_to_json(cell: &Data) -> Value {
    match cell {
        Data::Empty => Value::Null,
        Data::String(s) => Value::String(s.clone()),
        Data::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Data::Int(i) => Value::Number((*i).into()),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => dt
            .as_datetime()
            .map(|naive| Value::String(format!("{}T{}", naive.date(), naive.time())))
            .unwrap_or_else(|| {
                serde_json::Number::from_f64(dt.as_f64())
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }),
        Data::DateTimeIso(s) | Data::DurationIso(s) => Value::String(s.clone()),
        Data::Error(e) => Value::String(format!("#{e:?}")),
    }
}

/// Read all sheets (or a single named sheet) from an `.xlsx` `Uint8Array`.
#[wasm_bindgen(js_name = readXlsx, unchecked_return_type = "Array<XlsxSheet>")]
pub fn read_xlsx(bytes: &[u8], sheet_name: Option<String>) -> Result<JsValue, JsError> {
    let mut wb: Xlsx<_> = Xlsx::new(Cursor::new(bytes))
        .map_err(|e| JsError::new(&format!("Failed to open XLSX workbook: {e}")))?;
    let names: Vec<String> = match sheet_name {
        Some(name) => vec![name],
        None => wb.sheet_names(),
    };

    let mut sheets = Vec::with_capacity(names.len());
    for name in names {
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| JsError::new(&format!("Failed to read sheet '{name}': {e}")))?;
        let mut rows = Vec::with_capacity(range.height());
        for row in range.rows() {
            rows.push(row.iter().map(cell_to_json).collect());
        }
        sheets.push(XlsxSheetOutput { name, rows });
    }
    let serializer = serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true);
    sheets
        .serialize(&serializer)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

/// Write an array of `{ name, rows, boldHeader?, freezeHeader?, autoFit? }` sheets into an `.xlsx` `Uint8Array`.
#[wasm_bindgen(js_name = writeXlsx)]
pub fn write_xlsx(
    #[wasm_bindgen(unchecked_param_type = "Array<XlsxSheetInput>")] sheets: JsValue,
) -> Result<Vec<u8>, JsError> {
    let inputs: Vec<XlsxSheetInput> = serde_wasm_bindgen::from_value(sheets)
        .map_err(|e| JsError::new(&format!("Invalid writeXlsx sheets input: {e}")))?;

    let mut wb = Workbook::new();
    let bold_fmt = Format::new().set_bold();

    for sheet in inputs {
        let ws = wb.add_worksheet();
        ws.set_name(&sheet.name)
            .map_err(|e| JsError::new(&format!("Invalid sheet name '{}': {e}", sheet.name)))?;
        let bold_header = sheet.bold_header.unwrap_or(false);

        for (r_idx, row) in sheet.rows.iter().enumerate() {
            let r =
                u32::try_from(r_idx).map_err(|_| JsError::new("Row index exceeds Excel limit"))?;
            let is_header = bold_header && r == 0;
            for (c_idx, cell) in row.iter().enumerate() {
                let c = u16::try_from(c_idx)
                    .map_err(|_| JsError::new("Column index exceeds Excel limit"))?;
                match cell {
                    Value::Null => {}
                    Value::Bool(b) => {
                        if is_header {
                            ws.write_boolean_with_format(r, c, *b, &bold_fmt)
                        } else {
                            ws.write_boolean(r, c, *b)
                        }
                        .map_err(|e| JsError::new(&format!("XLSX write error: {e}")))?;
                    }
                    Value::Number(n) => {
                        if let Some(f) = n.as_f64() {
                            if is_header {
                                ws.write_number_with_format(r, c, f, &bold_fmt)
                            } else {
                                ws.write_number(r, c, f)
                            }
                            .map_err(|e| JsError::new(&format!("XLSX write error: {e}")))?;
                        }
                    }
                    Value::String(s) => {
                        if is_header {
                            ws.write_string_with_format(r, c, s, &bold_fmt)
                        } else {
                            ws.write_string(r, c, s)
                        }
                        .map_err(|e| JsError::new(&format!("XLSX write error: {e}")))?;
                    }
                    other => {
                        let s = other.to_string();
                        if is_header {
                            ws.write_string_with_format(r, c, &s, &bold_fmt)
                        } else {
                            ws.write_string(r, c, &s)
                        }
                        .map_err(|e| JsError::new(&format!("XLSX write error: {e}")))?;
                    }
                }
            }
        }

        if sheet.freeze_header.unwrap_or(false) {
            ws.set_freeze_panes(1, 0)
                .map_err(|e| JsError::new(&format!("XLSX freeze error: {e}")))?;
        }
        if sheet.auto_fit.unwrap_or(false) {
            ws.autofit();
        }
    }

    wb.save_to_buffer()
        .map_err(|e| JsError::new(&format!("Failed to save XLSX buffer: {e}")))
}
