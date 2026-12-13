use indexmap::IndexMap;
use serde::Deserialize;
use wasm_bindgen::prelude::*;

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

/// Parse an RFC 4180 CSV string (stripping UTF-8 BOM if present) into an array of objects
/// (when `hasHeaders` is true, the default) or an array of string arrays.
#[wasm_bindgen(js_name = parseCsv)]
pub fn parse_csv(input: &str, options: JsValue) -> Result<JsValue, JsError> {
    let opts: CsvParseOptions = if options.is_undefined() || options.is_null() {
        CsvParseOptions::default()
    } else {
        serde_wasm_bindgen::from_value(options)
            .map_err(|e| JsError::new(&format!("Invalid parseCsv options: {e}")))?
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
        serde_wasm_bindgen::to_value(&rows)
            .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
    } else {
        let mut rows: Vec<Vec<String>> = Vec::new();
        for record in rdr.records() {
            let rec = record.map_err(|e| JsError::new(&format!("CSV parse error: {e}")))?;
            rows.push(rec.iter().map(ToOwned::to_owned).collect());
        }
        serde_wasm_bindgen::to_value(&rows)
            .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
    }
}

/// Stringify an array of string arrays (`string[][]`) into an RFC 4180 CSV string.
#[wasm_bindgen(js_name = stringifyCsv)]
pub fn stringify_csv(rows: JsValue, options: JsValue) -> Result<String, JsError> {
    let opts: CsvStringifyOptions = if options.is_undefined() || options.is_null() {
        CsvStringifyOptions::default()
    } else {
        serde_wasm_bindgen::from_value(options)
            .map_err(|e| JsError::new(&format!("Invalid stringifyCsv options: {e}")))?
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
