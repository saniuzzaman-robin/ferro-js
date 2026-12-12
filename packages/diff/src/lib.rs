use std::time::Duration;

use ferro_core::BlockingTask;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use similar::{Algorithm, ChangeTag, TextDiff, TextDiffConfig};

/// Upper bound on LCS table cells (old tokens x new tokens). `similar`'s LCS
/// allocates the whole table, so two 50k-line inputs would need ~10 GB.
const LCS_MAX_CELLS: u64 = 25_000_000;

#[napi(object)]
pub struct DiffChunk {
    /// `"equal" | "insert" | "delete"`
    pub tag: String,
    pub value: String,
}

#[napi(object)]
pub struct DiffOptions {
    /// Diff algorithm: `"myers"` (default), `"patience"`, or `"lcs"`.
    /// `"lcs"` is O(N*M) in memory and is refused for very large inputs.
    pub algorithm: Option<String>,
    /// Give up after this many milliseconds and return an approximate
    /// (still valid, but possibly larger) diff. Default: no limit.
    pub timeout_ms: Option<u32>,
}

#[napi(object)]
pub struct UnifiedDiffOptions {
    /// Header for the old file (default: `"a"`).
    pub old_header: Option<String>,
    /// Header for the new file (default: `"b"`).
    pub new_header: Option<String>,
    /// Context lines around each hunk (default: 3).
    pub context_radius: Option<u32>,
    /// Diff algorithm: `"myers"` (default), `"patience"`, or `"lcs"`.
    /// `"lcs"` is O(N*M) in memory and is refused for very large inputs.
    pub algorithm: Option<String>,
    /// Give up after this many milliseconds and return an approximate
    /// (still valid, but possibly larger) diff. Default: no limit.
    pub timeout_ms: Option<u32>,
}

#[napi(object)]
pub struct DiffStats {
    pub insertions: u32,
    pub deletions: u32,
    pub equal: u32,
    /// Similarity ratio between 0.0 and 1.0.
    pub similarity: f64,
}

fn parse_algorithm(name: Option<&str>) -> Result<Algorithm> {
    match name {
        None | Some("myers") => Ok(Algorithm::Myers),
        Some("patience") => Ok(Algorithm::Patience),
        Some("lcs") => Ok(Algorithm::Lcs),
        Some(other) => Err(Error::from_reason(format!(
            "Unknown diff algorithm '{other}' (expected 'myers', 'patience', or 'lcs')"
        ))),
    }
}

#[derive(Clone, Copy)]
enum Granularity {
    Lines,
    Words,
    Chars,
}

/// Byte length of the longest common prefix, ending on a char boundary.
fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

/// Byte length of the longest common suffix, starting on a char boundary.
fn common_suffix_len(a: &str, b: &str) -> usize {
    a.chars()
        .rev()
        .zip(b.chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

/// Upper bound on the number of tokens `similar` produces for `text`.
fn token_upper_bound(text: &str, granularity: Granularity) -> u64 {
    let n = match granularity {
        Granularity::Lines => text.bytes().filter(|&b| b == b'\n').count(),
        Granularity::Chars => text.chars().count(),
        // Words and whitespace runs are separate tokens: count run boundaries.
        Granularity::Words => {
            let mut prev = None;
            text.chars()
                .filter(|c| {
                    let ws = c.is_whitespace();
                    let boundary = prev != Some(ws);
                    prev = Some(ws);
                    boundary
                })
                .count()
        }
    };
    n as u64 + 1
}

/// Refuse LCS inputs whose table (after stripping the common prefix/suffix,
/// as `similar` does) would exceed `LCS_MAX_CELLS`.
fn check_lcs_size(old: &str, new: &str, granularity: Granularity) -> Result<()> {
    let prefix = common_prefix_len(old, new);
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = common_suffix_len(old, new);
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    let (n, m) = (
        token_upper_bound(old, granularity),
        token_upper_bound(new, granularity),
    );
    if n.saturating_mul(m) > LCS_MAX_CELLS {
        return Err(Error::from_reason(format!(
            "LCS diff of ~{n} x {m} tokens exceeds the {LCS_MAX_CELLS}-cell limit; use algorithm 'myers' or 'patience' for large inputs"
        )));
    }
    Ok(())
}

/// Shared setup: algorithm, optional timeout, and the LCS size guard.
fn configure(
    algorithm: Option<&str>,
    timeout_ms: Option<u32>,
    old: &str,
    new: &str,
    granularity: Granularity,
) -> Result<TextDiffConfig> {
    let algo = parse_algorithm(algorithm)?;
    if matches!(algo, Algorithm::Lcs) {
        check_lcs_size(old, new, granularity)?;
    }
    let mut config = TextDiff::configure();
    config.algorithm(algo);
    if let Some(ms) = timeout_ms {
        config.timeout(Duration::from_millis(u64::from(ms)));
    }
    Ok(config)
}

fn configure_from(
    options: Option<&DiffOptions>,
    old: &str,
    new: &str,
    granularity: Granularity,
) -> Result<TextDiffConfig> {
    configure(
        options.and_then(|o| o.algorithm.as_deref()),
        options.and_then(|o| o.timeout_ms),
        old,
        new,
        granularity,
    )
}

#[inline]
fn tag_name(tag: ChangeTag) -> &'static str {
    match tag {
        ChangeTag::Equal => "equal",
        ChangeTag::Insert => "insert",
        ChangeTag::Delete => "delete",
    }
}

fn collect_chunks<'a>(diff: TextDiff<'a, 'a, str>) -> Vec<DiffChunk> {
    diff.iter_all_changes()
        .map(|change| DiffChunk {
            tag: tag_name(change.tag()).to_owned(),
            value: change.value().to_owned(),
        })
        .collect()
}

/// Compute a line-by-line diff between two strings.
#[napi(catch_unwind)]
pub fn diff_lines(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> Result<Vec<DiffChunk>> {
    let diff = configure_from(options.as_ref(), &old_text, &new_text, Granularity::Lines)?
        .diff_lines(&old_text, &new_text);
    Ok(collect_chunks(diff))
}

/// Compute a word-by-word diff between two strings.
#[napi(catch_unwind)]
pub fn diff_words(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> Result<Vec<DiffChunk>> {
    let diff = configure_from(options.as_ref(), &old_text, &new_text, Granularity::Words)?
        .diff_words(&old_text, &new_text);
    Ok(collect_chunks(diff))
}

/// Compute a character-by-character diff between two strings.
#[napi(catch_unwind)]
pub fn diff_chars(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> Result<Vec<DiffChunk>> {
    let diff = configure_from(options.as_ref(), &old_text, &new_text, Granularity::Chars)?
        .diff_chars(&old_text, &new_text);
    Ok(collect_chunks(diff))
}

/// Compute line-level diff statistics (insertions, deletions, unchanged lines, and similarity 0..1).
#[napi(catch_unwind)]
pub fn diff_stats(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> Result<DiffStats> {
    let diff = configure_from(options.as_ref(), &old_text, &new_text, Granularity::Lines)?
        .diff_lines(&old_text, &new_text);

    let mut insertions = 0u32;
    let mut deletions = 0u32;
    let mut equal = 0u32;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => insertions += 1,
            ChangeTag::Delete => deletions += 1,
            ChangeTag::Equal => equal += 1,
        }
    }

    Ok(DiffStats {
        insertions,
        deletions,
        equal,
        similarity: f64::from(diff.ratio()),
    })
}

/// Generate a standard unified diff string (like `diff -u`).
#[napi(catch_unwind)]
pub fn unified_diff(
    old_text: String,
    new_text: String,
    options: Option<UnifiedDiffOptions>,
) -> Result<String> {
    let old_header = options
        .as_ref()
        .and_then(|o| o.old_header.as_deref())
        .unwrap_or("a");
    let new_header = options
        .as_ref()
        .and_then(|o| o.new_header.as_deref())
        .unwrap_or("b");
    let radius = options.as_ref().and_then(|o| o.context_radius).unwrap_or(3) as usize;

    let diff = configure(
        options.as_ref().and_then(|o| o.algorithm.as_deref()),
        options.as_ref().and_then(|o| o.timeout_ms),
        &old_text,
        &new_text,
        Granularity::Lines,
    )?
    .diff_lines(&old_text, &new_text);

    Ok(diff
        .unified_diff()
        .context_radius(radius)
        .header(old_header, new_header)
        .to_string())
}

/// Async twin of `diffLines`: diffs on the libuv thread pool.
#[napi(ts_return_type = "Promise<Array<DiffChunk>>")]
pub fn diff_lines_async(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> AsyncTask<BlockingTask<Vec<DiffChunk>>> {
    AsyncTask::new(BlockingTask::new(move || {
        diff_lines(old_text, new_text, options)
    }))
}

/// Async twin of `diffWords`: diffs on the libuv thread pool.
#[napi(ts_return_type = "Promise<Array<DiffChunk>>")]
pub fn diff_words_async(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> AsyncTask<BlockingTask<Vec<DiffChunk>>> {
    AsyncTask::new(BlockingTask::new(move || {
        diff_words(old_text, new_text, options)
    }))
}

/// Async twin of `diffChars`: diffs on the libuv thread pool.
#[napi(ts_return_type = "Promise<Array<DiffChunk>>")]
pub fn diff_chars_async(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> AsyncTask<BlockingTask<Vec<DiffChunk>>> {
    AsyncTask::new(BlockingTask::new(move || {
        diff_chars(old_text, new_text, options)
    }))
}

/// Async twin of `diffStats`: diffs on the libuv thread pool.
#[napi(ts_return_type = "Promise<DiffStats>")]
pub fn diff_stats_async(
    old_text: String,
    new_text: String,
    options: Option<DiffOptions>,
) -> AsyncTask<BlockingTask<DiffStats>> {
    AsyncTask::new(BlockingTask::new(move || {
        diff_stats(old_text, new_text, options)
    }))
}

/// Async twin of `unifiedDiff`: diffs on the libuv thread pool.
#[napi(ts_return_type = "Promise<string>")]
pub fn unified_diff_async(
    old_text: String,
    new_text: String,
    options: Option<UnifiedDiffOptions>,
) -> AsyncTask<BlockingTask<String>> {
    AsyncTask::new(BlockingTask::new(move || {
        unified_diff(old_text, new_text, options)
    }))
}
