use std::collections::{HashMap, HashSet};

use ammonia::Builder;
use napi::{Error, Result};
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

/// Reject option combinations that would trip ammonia's internal `assert!`s.
fn validate_options(opts: &SanitizeOptions) -> Result<()> {
    let link_rel_active = opts.link_rel.as_deref() != Some("");
    if link_rel_active {
        let rel_on_a = opts
            .allowed_attributes
            .as_ref()
            .and_then(|m| m.get("a"))
            .is_some_and(|attrs| attrs.iter().any(|a| a == "rel"));
        let rel_generic = opts
            .generic_attributes
            .as_ref()
            .is_some_and(|attrs| attrs.iter().any(|a| a == "rel"));
        if rel_on_a || rel_generic {
            return Err(Error::from_reason(
                "'rel' cannot be an allowed attribute while linkRel is active: either remove 'rel' or pass linkRel: '' to keep author-supplied rel values",
            ));
        }
    }
    Ok(())
}

fn configure_builder(opts: &SanitizeOptions) -> Result<Builder<'_>> {
    validate_options(opts)?;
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

    // A tag the caller explicitly allows (e.g. `style`) must not also be in
    // `clean_content_tags` (script/style by default), or ammonia panics.
    let explicit_tags = opts
        .allowed_tags
        .iter()
        .chain(opts.add_tags.iter())
        .flatten()
        .chain(opts.allowed_attributes.iter().flat_map(|m| m.keys()));
    builder.rm_clean_content_tags(explicit_tags.map(String::as_str));

    Ok(builder)
}

/// Sanitize untrusted HTML with zero `jsdom` overhead using Rust's `ammonia`.
#[napi(catch_unwind)]
pub fn sanitize_html(input: String, options: Option<SanitizeOptions>) -> Result<String> {
    match options {
        None => Ok(ammonia::clean(&input)),
        Some(ref opts) => Ok(configure_builder(opts)?.clean(&input).to_string()),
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
    pub fn new(options: Option<SanitizeOptions>) -> Result<Self> {
        // Fail at construction rather than on every clean() call.
        if let Some(opts) = &options {
            validate_options(opts)?;
        }
        Ok(Self { options })
    }

    #[napi(catch_unwind)]
    pub fn clean(&self, input: String) -> Result<String> {
        match &self.options {
            None => Ok(ammonia::clean(&input)),
            Some(opts) => Ok(configure_builder(opts)?.clean(&input).to_string()),
        }
    }
}
