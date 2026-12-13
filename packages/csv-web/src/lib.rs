use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export interface CsvParseOptions {
  delimiter?: string;
  hasHeaders?: boolean;
  flexible?: boolean;
  trim?: boolean;
}

export interface CsvStringifyOptions {
  delimiter?: string;
  headers?: string[];
  bom?: boolean;
  crlf?: boolean;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "CsvParseOptions")]
    pub type ICsvParseOptions;

    #[wasm_bindgen(typescript_type = "CsvStringifyOptions")]
    pub type ICsvStringifyOptions;
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CsvParseOptions {
    delimiter: Option<String>,
    has_headers: Option<bool>,
    flexible: Option<bool>,
    trim: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CsvStringifyOptions {
    delimiter: Option<String>,
    headers: Option<Vec<String>>,
    bom: Option<bool>,
    crlf: Option<bool>,
}

fn single_ascii_byte(s: Option<String>, default: u8) -> Result<u8, JsError> {
    match s {
        None => Ok(default),
        Some(ref v) if v.len() == 1 && v.is_ascii() => Ok(v.as_bytes()[0]),
        Some(v) => Err(JsError::new(&format!(
            "Delimiter must be a single ASCII byte, got '{v}'"
        ))),
    }
}

fn to_js_object<T: Serialize>(value: &T) -> Result<JsValue, JsError> {
    let serializer = serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true);
    value
        .serialize(&serializer)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

/// Parse an RFC 4180 CSV string (stripping UTF-8 BOM if present) into plain JS objects
/// (when `hasHeaders` is true, the default) or an array of string arrays.
#[wasm_bindgen(
    js_name = parseCsv,
    unchecked_return_type = "Array<Record<string, string>> | Array<Array<string>>"
)]
pub fn parse_csv(input: &str, options: Option<ICsvParseOptions>) -> Result<JsValue, JsError> {
    let opts: CsvParseOptions = match options.map(JsValue::from) {
        Some(v) if !v.is_undefined() && !v.is_null() => serde_wasm_bindgen::from_value(v)
            .map_err(|e| JsError::new(&format!("Invalid parseCsv options: {e}")))?,
        _ => CsvParseOptions::default(),
    };

    let delimiter = single_ascii_byte(opts.delimiter, b',')?;
    let has_headers = opts.has_headers.unwrap_or(true);
    let flexible = opts.flexible.unwrap_or(true);
    let trim = if opts.trim.unwrap_or(false) {
        csv::Trim::All
    } else {
        csv::Trim::None
    };

    let cleaned = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(has_headers)
        .flexible(flexible)
        .trim(trim)
        .from_reader(cleaned.as_bytes());

    if has_headers {
        let headers: Vec<String> = rdr
            .headers()
            .map_err(|e| JsError::new(&format!("CSV header error: {e}")))?
            .iter()
            .map(ToOwned::to_owned)
            .collect();
        let mut rows: Vec<IndexMap<String, String>> = Vec::new();
        for record in rdr.records() {
            let rec = record.map_err(|e| JsError::new(&format!("CSV parse error: {e}")))?;
            let mut map = IndexMap::with_capacity(headers.len());
            for (i, h) in headers.iter().enumerate() {
                map.insert(h.clone(), rec.get(i).unwrap_or("").to_owned());
            }
            rows.push(map);
        }
        to_js_object(&rows)
    } else {
        let mut rows: Vec<Vec<String>> = Vec::new();
        for record in rdr.records() {
            let rec = record.map_err(|e| JsError::new(&format!("CSV parse error: {e}")))?;
            rows.push(rec.iter().map(ToOwned::to_owned).collect());
        }
        to_js_object(&rows)
    }
}

/// Stringify an array of string arrays (`string[][]`) into an RFC 4180 CSV string.
#[wasm_bindgen(js_name = stringifyCsv)]
pub fn stringify_csv(
    #[wasm_bindgen(unchecked_param_type = "Array<Array<string>>")] rows: JsValue,
    options: Option<ICsvStringifyOptions>,
) -> Result<String, JsError> {
    let opts: CsvStringifyOptions = match options.map(JsValue::from) {
        Some(v) if !v.is_undefined() && !v.is_null() => serde_wasm_bindgen::from_value(v)
            .map_err(|e| JsError::new(&format!("Invalid stringifyCsv options: {e}")))?,
        _ => CsvStringifyOptions::default(),
    };

    let data: Vec<Vec<String>> = serde_wasm_bindgen::from_value(rows)
        .map_err(|e| JsError::new(&format!("rows must be string[][]: {e}")))?;

    let delimiter = single_ascii_byte(opts.delimiter, b',')?;
    let terminator = if opts.crlf.unwrap_or(false) {
        csv::Terminator::CRLF
    } else {
        csv::Terminator::Any(b'\n')
    };

    let mut wtr = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .terminator(terminator)
        .from_writer(Vec::new());

    if let Some(headers) = opts.headers {
        wtr.write_record(headers)
            .map_err(|e| JsError::new(&format!("CSV write error: {e}")))?;
    }
    for row in data {
        wtr.write_record(row)
            .map_err(|e| JsError::new(&format!("CSV write error: {e}")))?;
    }
    let bytes = wtr
        .into_inner()
        .map_err(|e| JsError::new(&format!("CSV flush error: {e}")))?;
    let mut out =
        String::from_utf8(bytes).map_err(|e| JsError::new(&format!("CSV UTF-8 error: {e}")))?;
    if opts.bom.unwrap_or(false) {
        out.insert(0, '\u{feff}');
    }
    Ok(out)
}
