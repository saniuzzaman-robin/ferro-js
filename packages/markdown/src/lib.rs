use comrak::{markdown_to_html, Options};
use napi_derive::napi;

#[napi(object)]
pub struct MarkdownOptions {
    /// Sanitize output HTML with `ammonia` to prevent XSS (default: true).
    pub sanitize: Option<bool>,
    /// Enable GitHub Flavored Markdown extensions: tables, strikethrough, autolink, tasklists (default: true).
    pub gfm: Option<bool>,
    /// Render soft line breaks as `<br>` (default: false).
    pub hardbreaks: Option<bool>,
    /// Allow raw HTML blocks/inlines to pass through `comrak` before optional sanitization (default: false).
    pub allow_raw_html: Option<bool>,
}

/// Render Markdown to HTML using `comrak`, optionally sanitized in the same native pass via `ammonia`.
#[napi]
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
        ammonia::clean(&html)
    } else {
        html
    }
}
