use napi::bindgen_prelude::*;
use napi_derive::napi;
use similar::{Algorithm, ChangeTag, TextDiff};

#[napi(object)]
pub struct DiffChunk {
    /// `"equal" | "insert" | "delete"`
    pub tag: String,
    pub value: String,
}

#[napi(object)]
pub struct DiffOptions {
    /// Diff algorithm: `"myers"` (default), `"patience"`, or `"lcs"`.
    pub algorithm: Option<String>,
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
    pub algorithm: Option<String>,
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
    let algo = parse_algorithm(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let diff = TextDiff::configure()
        .algorithm(algo)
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
    let algo = parse_algorithm(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let diff = TextDiff::configure()
        .algorithm(algo)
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
    let algo = parse_algorithm(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let diff = TextDiff::configure()
        .algorithm(algo)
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
    let algo = parse_algorithm(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let diff = TextDiff::configure()
        .algorithm(algo)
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
    let algo = parse_algorithm(options.as_ref().and_then(|o| o.algorithm.as_deref()))?;
    let old_header = options
        .as_ref()
        .and_then(|o| o.old_header.as_deref())
        .unwrap_or("a");
    let new_header = options
        .as_ref()
        .and_then(|o| o.new_header.as_deref())
        .unwrap_or("b");
    let radius = options.as_ref().and_then(|o| o.context_radius).unwrap_or(3) as usize;

    let diff = TextDiff::configure()
        .algorithm(algo)
        .diff_lines(&old_text, &new_text);

    Ok(diff
        .unified_diff()
        .context_radius(radius)
        .header(old_header, new_header)
        .to_string())
}
