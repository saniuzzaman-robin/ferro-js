use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export type DiffTag = 'equal' | 'insert' | 'delete';

export interface DiffChunk {
  tag: DiffTag;
  value: string;
}

export interface DiffStats {
  insertions: number;
  deletions: number;
  equal: number;
  similarity: number;
}
"#;

#[derive(Serialize)]
struct DiffChunk {
    tag: &'static str,
    value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiffStats {
    insertions: usize,
    deletions: usize,
    equal: usize,
    similarity: f32,
}

fn tag_str(tag: ChangeTag) -> &'static str {
    match tag {
        ChangeTag::Equal => "equal",
        ChangeTag::Insert => "insert",
        ChangeTag::Delete => "delete",
    }
}

#[wasm_bindgen(js_name = diffLines, unchecked_return_type = "Array<DiffChunk>")]
pub fn diff_lines(old_text: &str, new_text: &str) -> Result<JsValue, JsError> {
    let diff = TextDiff::from_lines(old_text, new_text);
    let chunks: Vec<DiffChunk> = diff
        .iter_all_changes()
        .map(|c| DiffChunk {
            tag: tag_str(c.tag()),
            value: c.value().to_owned(),
        })
        .collect();
    serde_wasm_bindgen::to_value(&chunks)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

#[wasm_bindgen(js_name = diffWords, unchecked_return_type = "Array<DiffChunk>")]
pub fn diff_words(old_text: &str, new_text: &str) -> Result<JsValue, JsError> {
    let diff = TextDiff::from_words(old_text, new_text);
    let chunks: Vec<DiffChunk> = diff
        .iter_all_changes()
        .map(|c| DiffChunk {
            tag: tag_str(c.tag()),
            value: c.value().to_owned(),
        })
        .collect();
    serde_wasm_bindgen::to_value(&chunks)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

#[wasm_bindgen(js_name = diffChars, unchecked_return_type = "Array<DiffChunk>")]
pub fn diff_chars(old_text: &str, new_text: &str) -> Result<JsValue, JsError> {
    let diff = TextDiff::from_chars(old_text, new_text);
    let chunks: Vec<DiffChunk> = diff
        .iter_all_changes()
        .map(|c| DiffChunk {
            tag: tag_str(c.tag()),
            value: c.value().to_owned(),
        })
        .collect();
    serde_wasm_bindgen::to_value(&chunks)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

#[wasm_bindgen(js_name = diffStats, unchecked_return_type = "DiffStats")]
pub fn diff_stats(old_text: &str, new_text: &str) -> Result<JsValue, JsError> {
    let diff = TextDiff::from_lines(old_text, new_text);
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    let mut equal = 0usize;
    for c in diff.iter_all_changes() {
        match c.tag() {
            ChangeTag::Insert => insertions += 1,
            ChangeTag::Delete => deletions += 1,
            ChangeTag::Equal => equal += 1,
        }
    }
    let stats = DiffStats {
        insertions,
        deletions,
        equal,
        similarity: diff.ratio(),
    };
    serde_wasm_bindgen::to_value(&stats)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

#[wasm_bindgen(js_name = unifiedDiff)]
pub fn unified_diff(
    old_text: &str,
    new_text: &str,
    old_header: Option<String>,
    new_header: Option<String>,
    context_radius: Option<usize>,
) -> String {
    let diff = TextDiff::from_lines(old_text, new_text);
    let mut u = diff.unified_diff();
    u.context_radius(context_radius.unwrap_or(3));
    if let (Some(oh), Some(nh)) = (old_header.as_deref(), new_header.as_deref()) {
        u.header(oh, nh);
    }
    u.to_string()
}
