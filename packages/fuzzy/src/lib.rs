use napi_derive::napi;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[napi(object)]
pub struct FuzzyMatch {
    pub index: u32,
    pub score: u32,
    pub value: String,
}

/// Fuzzy-search a list of strings using Helix's `nucleo-matcher`, sorted by descending score.
#[napi]
pub fn fuzzy_search(query: String, items: Vec<String>, limit: Option<u32>) -> Vec<FuzzyMatch> {
    if query.is_empty() {
        return Vec::new();
    }

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(&query, CaseMatching::Smart, Normalization::Smart);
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

    matches.sort_unstable_by(|a, b| b.score.cmp(&a.score));

    if let Some(max) = limit {
        matches.truncate(max as usize);
    }

    matches
}
