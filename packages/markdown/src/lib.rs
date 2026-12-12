use std::borrow::Cow;
use std::sync::OnceLock;

use ammonia::Builder;
use comrak::{markdown_to_html, Options};
use napi_derive::napi;

#[napi(object)]
pub struct MarkdownOptions {
    /// Sanitize output HTML with `ammonia` to prevent XSS (default: true).
    pub sanitize: Option<bool>,
    /// Enable GitHub Flavored Markdown extensions: tables, strikethrough, autolink, tasklists, footnotes (default: true).
    pub gfm: Option<bool>,
    /// Render soft line breaks as `<br>` (default: false).
    pub hardbreaks: Option<bool>,
    /// Allow raw HTML blocks/inlines to pass through `comrak` before optional sanitization (default: false).
    pub allow_raw_html: Option<bool>,
    /// Prefix for footnote ids and their `#` links in sanitized GFM output (default: `"user-content-"`).
    pub footnote_id_prefix: Option<String>,
}

const DEFAULT_FOOTNOTE_ID_PREFIX: &str = "user-content-";

/// ammonia policy for GFM output: tasklist checkboxes, `language-*` code classes and the footnote
/// markup comrak emits (`section.footnotes`, `li#fn-*`, `a#fnref-*`). Footnote ids and the
/// fragment links that point at them get `id_prefix`, so they can't clash with page ids.
fn gfm_sanitizer(id_prefix: String) -> Builder<'static> {
    let mut builder = Builder::default();
    builder.add_tags(["input", "section"]);
    builder.add_tag_attributes("input", ["type", "disabled", "checked"]);
    builder.add_tag_attribute_values("input", "type", ["checkbox"]);
    builder.add_tag_attributes("code", ["class"]);
    builder.add_tag_attributes("section", ["class"]);
    builder.add_tag_attributes("sup", ["class"]);
    builder.add_tag_attributes("li", ["id"]);
    builder.add_tag_attributes("a", ["id", "class", "aria-label"]);
    builder.attribute_filter(move |element, attr, value| match (element, attr) {
        ("code", "class") => value
            .strip_prefix("language-")
            .filter(|lang| {
                !lang.is_empty()
                    && lang.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '#' | '.' | '-')
                    })
            })
            .map(|_| Cow::Borrowed(value)),
        ("section", "class") => (value == "footnotes").then_some(Cow::Borrowed(value)),
        ("sup", "class") => (value == "footnote-ref").then_some(Cow::Borrowed(value)),
        ("a", "class") => (value == "footnote-backref").then_some(Cow::Borrowed(value)),
        ("a", "aria-label") => value
            .starts_with("Back to reference ")
            .then_some(Cow::Borrowed(value)),
        ("li" | "a", "id") => (value.starts_with("fn-") || value.starts_with("fnref-"))
            .then(|| Cow::Owned(format!("{id_prefix}{value}"))),
        ("a", "href") => match value.strip_prefix('#') {
            Some(frag) if frag.starts_with("fn-") || frag.starts_with("fnref-") => {
                Some(Cow::Owned(format!("#{id_prefix}{frag}")))
            }
            _ => Some(Cow::Borrowed(value)),
        },
        _ => Some(Cow::Borrowed(value)),
    });
    builder
}

fn sanitize_gfm_html(html: &str, gfm: bool, footnote_id_prefix: Option<String>) -> String {
    if !gfm {
        return ammonia::clean(html);
    }
    match footnote_id_prefix {
        Some(prefix) => gfm_sanitizer(prefix).clean(html).to_string(),
        None => {
            static DEFAULT: OnceLock<Builder<'static>> = OnceLock::new();
            DEFAULT
                .get_or_init(|| gfm_sanitizer(DEFAULT_FOOTNOTE_ID_PREFIX.to_owned()))
                .clean(html)
                .to_string()
        }
    }
}

/// Render Markdown to HTML using `comrak`, optionally sanitized in the same native pass via `ammonia`
/// while safely preserving GFM tasklist checkboxes and fenced code-block language classes.
#[napi(catch_unwind)]
pub fn render_markdown(input: String, options: Option<MarkdownOptions>) -> String {
    let gfm = options.as_ref().and_then(|o| o.gfm).unwrap_or(true);
    let sanitize = options.as_ref().and_then(|o| o.sanitize).unwrap_or(true);
    let hardbreaks = options.as_ref().and_then(|o| o.hardbreaks).unwrap_or(false);
    let allow_raw_html = options
        .as_ref()
        .and_then(|o| o.allow_raw_html)
        .unwrap_or(false);
    let footnote_id_prefix = options.and_then(|o| o.footnote_id_prefix);

    let mut opts = Options::default();
    if gfm {
        opts.extension.strikethrough = true;
        opts.extension.table = true;
        opts.extension.autolink = true;
        opts.extension.tasklist = true;
        opts.extension.footnotes = true;
    }
    opts.render.hardbreaks = hardbreaks;
    opts.render.r#unsafe = allow_raw_html;

    let html = markdown_to_html(&input, &opts);
    if sanitize {
        sanitize_gfm_html(&html, gfm, footnote_id_prefix)
    } else {
        html
    }
}
