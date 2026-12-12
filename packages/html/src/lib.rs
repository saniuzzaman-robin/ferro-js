use std::borrow::Cow;
use std::collections::HashMap;

use lol_html::html_content::{ContentType, Element};
use lol_html::{rewrite_str, ElementContentHandlers, RewriteStrSettings, Selector as LolSelector};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use scraper::{ElementRef, Html, Node, Selector};

#[napi(object)]
pub struct HtmlElement {
    pub tag: String,
    pub text: String,
    pub html: String,
    pub attrs: HashMap<String, String>,
}

#[napi(object)]
pub struct PageMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub lang: Option<String>,
    pub favicon: Option<String>,
    /// `og:*` tags by name (first occurrence wins).
    pub og: HashMap<String, String>,
    /// Every `og:image` value in document order (pages may declare several).
    pub og_images: Vec<String>,
    pub twitter: HashMap<String, String>,
}

#[napi(object)]
pub struct RewriteRule {
    pub selector: String,
    pub remove: Option<bool>,
    pub set_attrs: Option<HashMap<String, String>>,
    pub remove_attrs: Option<Vec<String>>,
    pub set_inner_text: Option<String>,
    pub set_inner_html: Option<String>,
}

fn normalize_ws(chunks: impl Iterator<Item = impl AsRef<str>>) -> String {
    let mut out = String::new();
    for chunk in chunks {
        for word in chunk.as_ref().split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// Elements whose subtree is never visible text.
const NON_TEXT_TAGS: [&str; 4] = ["script", "style", "noscript", "template"];

/// Elements that start and end a new line of text.
const BLOCK_TAGS: [&str; 32] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tr",
];

fn push_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Append the visible text under `el`: skips script/style/noscript/template subtrees and puts a
/// line break around block elements (and a space between table cells) so words don't fuse.
fn collect_text(el: ElementRef, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) => {
                let name = e.name();
                if NON_TEXT_TAGS.contains(&name) {
                    continue;
                }
                let Some(child_el) = ElementRef::wrap(child) else {
                    continue;
                };
                let block = BLOCK_TAGS.contains(&name);
                if block {
                    push_break(out);
                } else if (name == "td" || name == "th")
                    && !out.is_empty()
                    && !out.ends_with(['\n', ' '])
                {
                    out.push(' ');
                }
                collect_text(child_el, out);
                if block {
                    push_break(out);
                }
            }
            _ => {}
        }
    }
}

/// Query elements matching a CSS selector and return their tag, text, inner HTML, and attributes.
#[napi(catch_unwind)]
pub fn query_selector_all(html: String, selector: String) -> Result<Vec<HtmlElement>> {
    let parsed_selector = Selector::parse(&selector)
        .map_err(|e| Error::from_reason(format!("Invalid CSS selector '{selector}': {e:?}")))?;
    let document = Html::parse_document(&html);

    let results = document
        .select(&parsed_selector)
        .map(|el| {
            let attrs = el
                .value()
                .attrs()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let text = el.text().collect::<Vec<_>>().join("");
            HtmlElement {
                tag: el.value().name().to_owned(),
                text,
                html: el.inner_html(),
                attrs,
            }
        })
        .collect();

    Ok(results)
}

/// Extract text from the document or from elements matching an optional CSS selector.
/// Collapses whitespace cleanly between text nodes when `normalizeWhitespace` is true (default: false).
#[napi(catch_unwind)]
pub fn extract_text(
    html: String,
    selector: Option<String>,
    normalize_whitespace: Option<bool>,
) -> Result<String> {
    let document = Html::parse_document(&html);
    let norm = normalize_whitespace.unwrap_or(false);
    let mut out = String::new();
    match selector {
        None => collect_text(document.root_element(), &mut out),
        Some(sel) => {
            let parsed = Selector::parse(&sel)
                .map_err(|e| Error::from_reason(format!("Invalid CSS selector '{sel}': {e:?}")))?;
            for el in document.select(&parsed) {
                push_break(&mut out);
                collect_text(el, &mut out);
            }
        }
    }
    Ok(if norm {
        normalize_ws(std::iter::once(out))
    } else {
        out
    })
}

/// Extract `<title>`, `<meta name="description">`, canonical link, `lang`, favicon, OpenGraph (`og:*`), and Twitter Card tags.
#[napi(catch_unwind)]
pub fn extract_metadata(html: String) -> Result<PageMetadata> {
    let document = Html::parse_document(&html);

    let html_sel = Selector::parse("html").map_err(|e| Error::from_reason(format!("{e:?}")))?;
    let title_sel = Selector::parse("title").map_err(|e| Error::from_reason(format!("{e:?}")))?;
    let meta_sel = Selector::parse("meta").map_err(|e| Error::from_reason(format!("{e:?}")))?;
    let canonical_sel = Selector::parse("link[rel~='canonical' i]")
        .map_err(|e| Error::from_reason(format!("{e:?}")))?;
    let icon_sel =
        Selector::parse("link[rel~='icon' i]").map_err(|e| Error::from_reason(format!("{e:?}")))?;

    let lang = document
        .select(&html_sel)
        .next()
        .and_then(|el| el.value().attr("lang"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let title = document
        .select(&title_sel)
        .next()
        .map(|el| normalize_ws(el.text()))
        .filter(|s| !s.is_empty());

    let canonical = document
        .select(&canonical_sel)
        .next()
        .and_then(|el| el.value().attr("href"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let favicon = document
        .select(&icon_sel)
        .next()
        .and_then(|el| el.value().attr("href"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let mut description = None;
    let mut og = HashMap::new();
    let mut og_images = Vec::new();
    let mut twitter = HashMap::new();

    for meta in document.select(&meta_sel) {
        let Some(content) = meta.value().attr("content") else {
            continue;
        };
        if let Some(name) = meta.value().attr("name") {
            let lower = name.to_ascii_lowercase();
            if lower == "description" && description.is_none() {
                description = Some(content.to_owned());
            } else if let Some(key) = lower.strip_prefix("twitter:") {
                twitter
                    .entry(key.to_owned())
                    .or_insert_with(|| content.to_owned());
            }
        }
        if let Some(prop) = meta.value().attr("property") {
            let lower = prop.to_ascii_lowercase();
            if let Some(key) = lower.strip_prefix("og:") {
                if key == "image" {
                    og_images.push(content.to_owned());
                }
                og.entry(key.to_owned())
                    .or_insert_with(|| content.to_owned());
            }
        }
    }

    Ok(PageMetadata {
        title,
        description,
        canonical,
        lang,
        favicon,
        og,
        og_images,
        twitter,
    })
}

/// Stream-rewrite HTML using Cloudflare's `lol_html` engine with declarative CSS selector rules.
#[napi(catch_unwind)]
pub fn rewrite_html(html: String, rules: Vec<RewriteRule>) -> Result<String> {
    let mut settings = RewriteStrSettings::new();

    for rule in rules {
        let selector: LolSelector = rule.selector.parse().map_err(|e| {
            Error::from_reason(format!("Invalid CSS selector '{}': {e}", rule.selector))
        })?;
        let remove = rule.remove.unwrap_or(false);
        let set_attrs = rule.set_attrs;
        let remove_attrs = rule.remove_attrs;
        let set_inner_text = rule.set_inner_text;
        let set_inner_html = rule.set_inner_html;

        let handler = ElementContentHandlers::default().element(move |el: &mut Element| {
            if remove {
                el.remove();
                return Ok(());
            }
            if let Some(attrs) = &remove_attrs {
                for name in attrs {
                    el.remove_attribute(name);
                }
            }
            if let Some(attrs) = &set_attrs {
                for (name, val) in attrs {
                    el.set_attribute(name, val)?;
                }
            }
            if let Some(inner_html) = &set_inner_html {
                el.set_inner_content(inner_html, ContentType::Html);
            } else if let Some(text) = &set_inner_text {
                el.set_inner_content(text, ContentType::Text);
            }
            Ok(())
        });
        settings = settings.append_element_content_handler((Cow::Owned(selector), handler));
    }

    rewrite_str(&html, settings)
        .map_err(|e| Error::from_reason(format!("HTML rewrite failed: {e}")))
}
