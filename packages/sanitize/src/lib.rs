use std::collections::HashSet;

use ammonia::Builder;
use napi_derive::napi;

#[napi(object)]
pub struct SanitizeOptions {
    /// Override allowed HTML tags (defaults to ammonia's safe allowlist).
    pub allowed_tags: Option<Vec<String>>,
    /// Strip HTML comments (default: true).
    pub strip_comments: Option<bool>,
}

/// Sanitize untrusted HTML with zero `jsdom` overhead using Rust's `ammonia`.
#[napi]
pub fn sanitize_html(input: String, options: Option<SanitizeOptions>) -> String {
    let allowed_tags = options.as_ref().and_then(|o| o.allowed_tags.as_ref());
    let strip_comments = options.as_ref().and_then(|o| o.strip_comments);

    let mut builder = Builder::default();
    if let Some(tags) = allowed_tags {
        let tag_refs: HashSet<&str> = tags.iter().map(String::as_str).collect();
        builder.tags(tag_refs);
    }
    if let Some(strip) = strip_comments {
        builder.strip_comments(strip);
    }

    builder.clean(&input).to_string()
}
