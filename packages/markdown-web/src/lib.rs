use comrak::{markdown_to_html, Options};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export interface MarkdownOptions {
  sanitize?: boolean;
  gfm?: boolean;
  hardBreaks?: boolean;
  unsafeHtml?: boolean;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "MarkdownOptions")]
    pub type IMarkdownOptions;
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkdownOptions {
    sanitize: Option<bool>,
    gfm: Option<bool>,
    hard_breaks: Option<bool>,
    unsafe_html: Option<bool>,
}

/// Render GFM Markdown into sanitized HTML in a single native WASM pass.
#[wasm_bindgen(js_name = renderMarkdown)]
pub fn render_markdown(input: &str, options: Option<IMarkdownOptions>) -> Result<String, JsError> {
    let opts: MarkdownOptions = match options.map(JsValue::from) {
        Some(v) if !v.is_undefined() && !v.is_null() => serde_wasm_bindgen::from_value(v)
            .map_err(|e| JsError::new(&format!("Invalid renderMarkdown options: {e}")))?,
        _ => MarkdownOptions::default(),
    };

    let mut comrak_opts = Options::default();
    if opts.gfm.unwrap_or(true) {
        comrak_opts.extension.strikethrough = true;
        comrak_opts.extension.table = true;
        comrak_opts.extension.autolink = true;
        comrak_opts.extension.tasklist = true;
        comrak_opts.extension.footnotes = true;
    }
    comrak_opts.render.hardbreaks = opts.hard_breaks.unwrap_or(false);
    comrak_opts.render.r#unsafe = opts.unsafe_html.unwrap_or(false);

    let html = markdown_to_html(input, &comrak_opts);
    if opts.sanitize.unwrap_or(true) {
        Ok(ammonia::clean(&html))
    } else {
        Ok(html)
    }
}
