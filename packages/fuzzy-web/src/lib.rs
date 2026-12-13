use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export interface FuzzyMatch {
  index: number;
  score: number;
  item: string;
  indices: number[];
}
"#;

#[derive(Serialize)]
struct FuzzyMatch {
    index: usize,
    score: u32,
    item: String,
    indices: Vec<u32>,
}

fn run_search(
    query: &str,
    items: &[String],
    limit: Option<usize>,
    case_sensitive: bool,
) -> Vec<FuzzyMatch> {
    if query.is_empty() || items.is_empty() {
        return Vec::new();
    }
    let case = if case_sensitive {
        CaseMatching::Respect
    } else {
        CaseMatching::Smart
    };
    let pattern = Pattern::parse(query, case, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut indices = Vec::new();
    let mut scored: Vec<(usize, u32, Vec<u32>)> = Vec::new();

    for (idx, item) in items.iter().enumerate() {
        indices.clear();
        let haystack = Utf32Str::new(item, &mut buf);
        if let Some(score) = pattern.indices(haystack, &mut matcher, &mut indices) {
            indices.sort_unstable();
            indices.dedup();
            scored.push((idx, score, indices.clone()));
        }
    }

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(max) = limit {
        scored.truncate(max);
    }

    scored
        .into_iter()
        .map(|(index, score, indices)| FuzzyMatch {
            index,
            score,
            item: items[index].clone(),
            indices,
        })
        .collect()
}

/// Fuzzy-search an array of strings and return ranked matches with highlight indices.
#[wasm_bindgen(js_name = fuzzySearch, unchecked_return_type = "Array<FuzzyMatch>")]
pub fn fuzzy_search(
    query: &str,
    items: Vec<String>,
    limit: Option<usize>,
    case_sensitive: Option<bool>,
) -> Result<JsValue, JsError> {
    let results = run_search(query, &items, limit, case_sensitive.unwrap_or(false));
    serde_wasm_bindgen::to_value(&results)
        .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
}

/// Persistent in-WASM fuzzy search index for instant repeated queries over large lists.
#[wasm_bindgen]
pub struct FuzzyIndex {
    items: Vec<String>,
}

#[wasm_bindgen]
impl FuzzyIndex {
    #[wasm_bindgen(constructor)]
    pub fn new(items: Vec<String>) -> Self {
        Self { items }
    }

    #[wasm_bindgen(getter)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[wasm_bindgen(js_name = isEmpty)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[wasm_bindgen(unchecked_return_type = "Array<FuzzyMatch>")]
    pub fn search(
        &self,
        query: &str,
        limit: Option<usize>,
        case_sensitive: Option<bool>,
    ) -> Result<JsValue, JsError> {
        let results = run_search(query, &self.items, limit, case_sensitive.unwrap_or(false));
        serde_wasm_bindgen::to_value(&results)
            .map_err(|e| JsError::new(&format!("Serialization error: {e}")))
    }
}
