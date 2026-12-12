use std::cmp::Ordering;

use napi_derive::napi;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};

#[napi(object)]
pub struct FuzzyMatch {
    pub index: u32,
    pub score: u32,
    pub value: String,
    /// Matched positions as UTF-16 code-unit offsets into `value`, i.e. usable with
    /// `value.slice()` / `value[i]` (when `includeIndices: true`).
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
    /// Treat the query as plain text: `^`, `$`, `!` and `'` are matched literally instead of acting
    /// as operators. Whitespace still separates words, which are matched independently
    /// (default: false).
    pub literal: Option<bool>,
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

/// Items a query can be scored against; lets `fuzzySearch` and `FuzzyIndex` share one search path.
trait Corpus {
    fn len(&self) -> usize;
    fn raw(&self, idx: usize) -> &str;
    fn haystack<'a>(&'a self, idx: usize, buf: &'a mut Vec<char>) -> Utf32Str<'a>;
}

impl Corpus for [String] {
    fn len(&self) -> usize {
        <[String]>::len(self)
    }
    fn raw(&self, idx: usize) -> &str {
        &self[idx]
    }
    fn haystack<'a>(&'a self, idx: usize, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
        Utf32Str::new(&self[idx], buf)
    }
}

impl Corpus for FuzzyIndex {
    fn len(&self) -> usize {
        self.raw.len()
    }
    fn raw(&self, idx: usize) -> &str {
        &self.raw[idx]
    }
    fn haystack<'a>(&'a self, idx: usize, _buf: &'a mut Vec<char>) -> Utf32Str<'a> {
        self.encoded[idx].slice(..)
    }
}

/// nucleo reports positions in `char`s (code points); JS strings index by UTF-16 code units.
fn char_to_utf16_indices(value: &str, char_indices: &[u32]) -> Vec<u32> {
    if value.is_ascii() {
        return char_indices.to_vec();
    }
    let mut offsets = Vec::with_capacity(value.len());
    let mut at = 0u32;
    for c in value.chars() {
        offsets.push(at);
        at += c.len_utf16() as u32;
    }
    char_indices
        .iter()
        .filter_map(|&i| offsets.get(i as usize).copied())
        .collect()
}

fn search_corpus<C: Corpus + ?Sized>(
    corpus: &C,
    query: &str,
    options: Option<&FuzzyOptions>,
) -> Vec<FuzzyMatch> {
    if query.is_empty() || corpus.len() == 0 {
        return Vec::new();
    }
    let limit = options.and_then(|o| o.limit).map(|l| l as usize);
    if limit == Some(0) {
        return Vec::new();
    }
    let include_indices = options.and_then(|o| o.include_indices).unwrap_or(false);
    let literal = options.and_then(|o| o.literal).unwrap_or(false);

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = if literal {
        Pattern::new(
            query,
            case_mode(options),
            Normalization::Smart,
            AtomKind::Fuzzy,
        )
    } else {
        Pattern::parse(query, case_mode(options), Normalization::Smart)
    };
    let mut buf = Vec::new();
    let mut scored: Vec<(usize, u32)> = (0..corpus.len())
        .filter_map(|idx| {
            let haystack = corpus.haystack(idx, &mut buf);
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
            let value = corpus.raw(idx);
            let indices = include_indices.then(|| {
                idx_buf.clear();
                let haystack = corpus.haystack(idx, &mut buf);
                pattern.indices(haystack, &mut matcher, &mut idx_buf);
                idx_buf.sort_unstable();
                idx_buf.dedup();
                char_to_utf16_indices(value, &idx_buf)
            });
            FuzzyMatch {
                index: idx as u32,
                score,
                value: value.to_owned(),
                indices,
            }
        })
        .collect()
}

/// Fuzzy-search a list of strings using Helix's `nucleo-matcher`, sorted by descending score.
#[napi(catch_unwind)]
pub fn fuzzy_search(
    query: String,
    items: Vec<String>,
    options: Option<FuzzyOptions>,
) -> Vec<FuzzyMatch> {
    search_corpus(items.as_slice(), &query, options.as_ref())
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
        search_corpus(self, &query, options.as_ref())
    }
}
