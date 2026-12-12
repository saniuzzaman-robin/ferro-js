use std::collections::{HashMap, HashSet};

use ammonia::Builder;
use napi_derive::napi;

#[napi(object)]
pub struct SanitizeOptions {
    /// Replace the default allowed HTML tags allowlist completely.
    pub allowed_tags: Option<Vec<String>>,
    /// Add extra HTML tags on top of ammonia's safe defaults.
    pub add_tags: Option<Vec<String>>,
    /// Replace allowed attributes per tag (e.g. `{ a: ["href", "title"] }`).
    pub allowed_attributes: Option<HashMap<String, Vec<String>>>,
    /// Add allowed attributes on any tag (e.g. `["class", "id"]`).
    pub generic_attributes: Option<Vec<String>>,
    /// Allowed URL schemes (defaults to http, https, mailto, etc.).
    pub allowed_url_schemes: Option<Vec<String>>,
    /// Strip HTML comments (default: true).
    pub strip_comments: Option<bool>,
    /// Value for `rel` attribute on links (e.g. `"noopener noreferrer"`). Pass `""` to omit.
    pub link_rel: Option<String>,
}

fn configure_builder<'a>(opts: &'a SanitizeOptions) -> Builder<'a> {
    let mut builder = Builder::default();

    if let Some(tags) = &opts.allowed_tags {
        let tag_refs: HashSet<&str> = tags.iter().map(String::as_str).collect();
        builder.tags(tag_refs);
    }
    if let Some(extra) = &opts.add_tags {
        builder.add_tags(extra.iter().map(String::as_str));
    }
    if let Some(attrs) = &opts.allowed_attributes {
        let attr_map: HashMap<&str, HashSet<&str>> = attrs
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(String::as_str).collect()))
            .collect();
        builder.tag_attributes(attr_map);
    }
    if let Some(gen_attrs) = &opts.generic_attributes {
        builder.add_generic_attributes(gen_attrs.iter().map(String::as_str));
    }
    if let Some(schemes) = &opts.allowed_url_schemes {
        let scheme_refs: HashSet<&str> = schemes.iter().map(String::as_str).collect();
        builder.url_schemes(scheme_refs);
    }
    if let Some(strip) = opts.strip_comments {
        builder.strip_comments(strip);
    }
    if let Some(rel) = &opts.link_rel {
        if rel.is_empty() {
            builder.link_rel(None);
        } else {
            builder.link_rel(Some(rel.as_str()));
        }
    }

    builder
}

/// Sanitize untrusted HTML with zero `jsdom` overhead using Rust's `ammonia`.
#[napi(catch_unwind)]
pub fn sanitize_html(input: String, options: Option<SanitizeOptions>) -> String {
    match options {
        None => ammonia::clean(&input),
        Some(ref opts) => configure_builder(opts).clean(&input).to_string(),
    }
}

/// Reusable HTML sanitizer that stores its configuration in Rust for repeated calls.
#[napi]
pub struct HtmlSanitizer {
    options: Option<SanitizeOptions>,
}

#[napi]
impl HtmlSanitizer {
    #[napi(constructor, catch_unwind)]
    pub fn new(options: Option<SanitizeOptions>) -> Self {
        Self { options }
    }

    #[napi(catch_unwind)]
    pub fn clean(&self, input: String) -> String {
        match &self.options {
            None => ammonia::clean(&input),
            Some(opts) => configure_builder(opts).clean(&input).to_string(),
        }
    }
}
