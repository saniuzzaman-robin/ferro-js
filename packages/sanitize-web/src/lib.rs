use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SanitizeOptions {
    allowed_tags: Option<Vec<String>>,
    allowed_attributes: Option<HashMap<String, Vec<String>>>,
    generic_attributes: Option<Vec<String>>,
    url_schemes: Option<Vec<String>>,
    strip_comments: Option<bool>,
}

/// Sanitize untrusted HTML against XSS using `ammonia` (HTML5 parser).
#[wasm_bindgen(js_name = sanitizeHtml)]
pub fn sanitize_html(html: &str, options: JsValue) -> Result<String, JsError> {
    if options.is_undefined() || options.is_null() {
        return Ok(ammonia::clean(html));
    }

    let opts: SanitizeOptions = serde_wasm_bindgen::from_value(options)
        .map_err(|e| JsError::new(&format!("Invalid sanitizeHtml options: {e}")))?;

    let tags_owned = opts.allowed_tags;
    let attrs_owned = opts.allowed_attributes;
    let generic_owned = opts.generic_attributes;
    let schemes_owned = opts.url_schemes;

    let mut builder = ammonia::Builder::default();

    if let Some(ref tags) = tags_owned {
        let set: HashSet<&str> = tags.iter().map(String::as_str).collect();
        builder.tags(set);
    }
    if let Some(ref attrs) = attrs_owned {
        let map: HashMap<&str, HashSet<&str>> = attrs
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(String::as_str).collect()))
            .collect();
        builder.tag_attributes(map);
    }
    if let Some(ref generic) = generic_owned {
        let set: HashSet<&str> = generic.iter().map(String::as_str).collect();
        builder.generic_attributes(set);
    }
    if let Some(ref schemes) = schemes_owned {
        let set: HashSet<&str> = schemes.iter().map(String::as_str).collect();
        builder.url_schemes(set);
    }
    if let Some(strip) = opts.strip_comments {
        builder.strip_comments(strip);
    }

    Ok(builder.clean(html).to_string())
}
