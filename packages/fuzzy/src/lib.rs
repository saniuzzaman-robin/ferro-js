use napi_derive::napi;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};

#[napi(object)]
pub struct FuzzyMatch {
    pub index: u32,
    pub score: u32,
    pub value: String,
}

#[napi(object)]
pub struct FuzzyOptions {
    /// Maximum number of results to return.
    pub limit: Option<u32>,
    /// Match case strictly (default: false -> smart case).
    pub case_sensitive: Option<bool>,
}

#[inline]
fn case_mode(opts: Option<&FuzzyOptions>) -> CaseMatching {
    match opts.and_then(|o| o.case_sensitive) {
        Some(true) => CaseMatching::Respect,
        _ => CaseMatching::Smart,
    }
}

/// Fuzzy-search a list of strings using Helix's `nucleo-matcher`, sorted by descending score.
#[napi]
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

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(&query, case_mode(options.as_ref()), Normalization::Smart);
    let mut buf = Vec::new();

    let mut matches: Vec<FuzzyMatch> = items
        .into_iter()
        .enumerate()
        .filter_map(|(idx, value)| {
            let haystack = Utf32Str::new(&value, &mut buf);
            pattern.score(haystack, &mut matcher).map(|score| FuzzyMatch {
                index: idx as u32,
                score,
                value,
            })
        })
        .collect();

    matches.sort_unstable_by(|a, b| b.score.cmp(&a.score).then_with(|| a.index.cmp(&b.index)));

    if let Some(max) = limit {
        matches.truncate(max);
    }

    matches
}

/// Pre-indexed fuzzy corpus held in native Rust memory for sub-millisecond repeated searches
/// without re-transferring the dataset across the V8 boundary on every query.
#[napi]
pub struct FuzzyIndex {
    raw: Vec<String>,
    encoded: Vec<Utf32String>,
}

#[napi]
impl FuzzyIndex {
    #[napi(constructor)]
    pub fn new(items: Vec<String>) -> Self {
        let encoded = items.iter().map(|s| Utf32String::from(s.as_str())).collect();
        Self { raw: items, encoded }
    }

    #[napi(getter)]
    pub fn length(&self) -> u32 {
        self.raw.len() as u32
    }

    #[napi]
    pub fn search(&self, query: String, options: Option<FuzzyOptions>) -> Vec<FuzzyMatch> {
        if query.is_empty() || self.encoded.is_empty() {
            return Vec::new();
        }
        let limit = options.as_ref().and_then(|o| o.limit).map(|l| l as usize);
        if limit == Some(0) {
            return Vec::new();
        }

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

        scored.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        if let Some(max) = limit {
            scored.truncate(max);
        }

        scored
            .into_iter()
            .map(|(idx, score)| FuzzyMatch {
                index: idx as u32,
                score,
                value: self.raw[idx].clone(),
            })
            .collect()
    }
}
