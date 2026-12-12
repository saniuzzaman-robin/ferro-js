use std::cmp::Ordering;

use napi_derive::napi;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};

#[napi(object)]
pub struct FuzzyMatch {
    pub index: u32,
    pub score: u32,
    pub value: String,
    /// Optional matched character indices (when `includeIndices: true`).
    pub indices: Option<Vec<u32>>,
}

#[napi(object)]
pub struct FuzzyOptions {
    /// Maximum number of results to return.
    pub limit: Option<u32>,
    /// Match case strictly (default: false -> smart case).
    pub case_sensitive: Option<bool>,
    /// Include matched character positions for UI highlighting (default: false).
    pub include_indices: Option<bool>,
}

#[inline]
fn case_mode(opts: Option<&FuzzyOptions>) -> CaseMatching {
    match opts.and_then(|o| o.case_sensitive) {
        Some(true) => CaseMatching::Respect,
        _ => CaseMatching::Smart,
    }
}

#[inline]
fn cmp_scored(a: &(usize, u32), b: &(usize, u32)) -> Ordering {
    b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
}

/// Top-K selection in O(n + k log k) using quickselect when `limit < len`.
fn top_k_scored(scored: &mut Vec<(usize, u32)>, limit: Option<usize>) {
    if let Some(k) = limit {
        if k < scored.len() {
            scored.select_nth_unstable_by(k, cmp_scored);
            scored.truncate(k);
        }
    }
    scored.sort_unstable_by(cmp_scored);
}

/// Fuzzy-search a list of strings using Helix's `nucleo-matcher`, sorted by descending score.
#[napi(catch_unwind)]
pub fn fuzzy_search(
    query: String,
    items: Vec<String>,
    options: Option<FuzzyOptions>,
) -> Vec<FuzzyMatch> {
    if query.is_empty() || items.is_empty() {
        return Vec::new();
    }

    let limit = options.as_ref().and_then(|o| o.limit).map(|l| l as usize);
    if limit == Some(0) {
        return Vec::new();
    }
    let include_indices = options
        .as_ref()
        .and_then(|o| o.include_indices)
        .unwrap_or(false);

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(&query, case_mode(options.as_ref()), Normalization::Smart);
    let mut buf = Vec::new();

    let mut scored: Vec<(usize, u32)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, value)| {
            let haystack = Utf32Str::new(value, &mut buf);
            pattern
                .score(haystack, &mut matcher)
                .map(|score| (idx, score))
        })
        .collect();

    top_k_scored(&mut scored, limit);

    let mut idx_buf = Vec::new();
    scored
        .into_iter()
        .map(|(idx, score)| {
            let indices = if include_indices {
                idx_buf.clear();
                let haystack = Utf32Str::new(&items[idx], &mut buf);
                pattern.indices(haystack, &mut matcher, &mut idx_buf);
                idx_buf.sort_unstable();
                idx_buf.dedup();
                Some(idx_buf.clone())
            } else {
                None
            };
            FuzzyMatch {
                index: idx as u32,
                score,
                value: items[idx].clone(),
                indices,
            }
        })
        .collect()
}

/// Pre-indexed fuzzy corpus held in native Rust memory for sub-millisecond repeated searches
/// without re-transferring or re-decoding the dataset across V8 on every keystroke.
#[napi]
pub struct FuzzyIndex {
    raw: Vec<String>,
    encoded: Vec<Utf32String>,
}

#[napi]
impl FuzzyIndex {
    #[napi(constructor, catch_unwind)]
    pub fn new(items: Vec<String>) -> Self {
        let encoded = items
            .iter()
            .map(|s| Utf32String::from(s.as_str()))
            .collect();
        Self {
            raw: items,
            encoded,
        }
    }

    #[napi(getter)]
    pub fn length(&self) -> u32 {
        self.raw.len() as u32
    }

    #[napi(catch_unwind)]
    pub fn search(&self, query: String, options: Option<FuzzyOptions>) -> Vec<FuzzyMatch> {
        if query.is_empty() || self.encoded.is_empty() {
            return Vec::new();
        }
        let limit = options.as_ref().and_then(|o| o.limit).map(|l| l as usize);
        if limit == Some(0) {
            return Vec::new();
        }
        let include_indices = options
            .as_ref()
            .and_then(|o| o.include_indices)
            .unwrap_or(false);

        let mut matcher = Matcher::new(Config::DEFAULT);
        let pattern = Pattern::parse(&query, case_mode(options.as_ref()), Normalization::Smart);

        let mut scored: Vec<(usize, u32)> = self
            .encoded
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                pattern
                    .score(item.slice(..), &mut matcher)
                    .map(|score| (idx, score))
            })
            .collect();

        top_k_scored(&mut scored, limit);

        let mut idx_buf = Vec::new();
        scored
            .into_iter()
            .map(|(idx, score)| {
                let indices = if include_indices {
                    idx_buf.clear();
                    pattern.indices(self.encoded[idx].slice(..), &mut matcher, &mut idx_buf);
                    idx_buf.sort_unstable();
                    idx_buf.dedup();
                    Some(idx_buf.clone())
                } else {
                    None
                };
                FuzzyMatch {
                    index: idx as u32,
                    score,
                    value: self.raw[idx].clone(),
                    indices,
                }
            })
            .collect()
    }
}
