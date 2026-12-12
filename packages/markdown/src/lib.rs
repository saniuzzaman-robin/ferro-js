use std::collections::HashSet;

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
}

fn sanitize_gfm_html(html: &str, gfm: bool) -> String {
    if !gfm {
        return ammonia::clean(html);
    }
    let mut builder = Builder::default();
    // Preserve GFM tasklist checkboxes (`<input type="checkbox" disabled checked>`)
    // and fenced code-block language classes (`<code class="language-ts">`) safely.
    builder.add_tags(["input"]);
    builder.add_tag_attributes("input", ["type", "disabled", "checked"]);
    builder.add_tag_attribute_values("input", "type", ["checkbox"]);
    let code_attrs: HashSet<&str> = ["class"].into_iter().collect();
    builder.add_tag_attributes("code", code_attrs);
    builder.clean(html).to_string()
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
        sanitize_gfm_html(&html, gfm)
    } else {
        html
    }
}
