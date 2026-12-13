use std::collections::HashMap;

/// Longest close reason the protocol allows: a control frame carries at most 125 bytes, two of
/// which are the status code.
pub const MAX_CLOSE_REASON_BYTES: usize = 123;

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_query(query: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = query else {
        return map;
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        };
        map.insert(k, v);
    }
    map
}

pub fn normalize_path(path: &str) -> &str {
    if path == "/" {
        "/"
    } else {
        path.trim_end_matches('/')
    }
}

/// Turn the `path` option into the path to enforce. `None` or an empty string means "any path";
/// a missing leading slash is added.
pub fn expected_path(path: Option<&str>) -> Option<String> {
    let path = path?.trim();
    if path.is_empty() {
        return None;
    }
    let with_slash = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    Some(normalize_path(&with_slash).to_owned())
}

/// RFC 6455 section 7.4: the codes an endpoint may put in a Close frame. 1005, 1006 and 1015 are
/// reserved for local use and must never be sent; 3000-4999 belong to libraries and applications.
pub fn is_valid_close_code(code: u32) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

/// Cut `reason` to at most [`MAX_CLOSE_REASON_BYTES`] bytes without splitting a character.
pub fn truncate_reason(reason: &str) -> String {
    if reason.len() <= MAX_CLOSE_REASON_BYTES {
        return reason.to_owned();
    }
    let mut end = MAX_CLOSE_REASON_BYTES;
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

/// Compiled `allowedOrigins` entry. `*` inside an entry matches any run of host characters
/// (letters, digits, `.`, `-`), so `https://*.example.com` and `http://localhost:*` work but a
/// path, query or userinfo can never be smuggled through the wildcard. A bare `*` allows every
/// origin, including requests that send none.
pub struct OriginRules {
    allow_all: bool,
    patterns: Vec<String>,
}

impl OriginRules {
    pub fn new(entries: Vec<String>) -> Self {
        let mut allow_all = false;
        let mut patterns = Vec::with_capacity(entries.len());
        for entry in entries {
            let entry = entry.trim().to_ascii_lowercase();
            if entry == "*" {
                allow_all = true;
            } else if !entry.is_empty() {
                patterns.push(entry);
            }
        }
        Self {
            allow_all,
            patterns,
        }
    }

    pub fn allows(&self, origin: Option<&str>) -> bool {
        if self.allow_all {
            return true;
        }
        let Some(origin) = origin else {
            return false;
        };
        let origin = origin.trim().to_ascii_lowercase();
        self.patterns.iter().any(|p| glob_match(p, &origin))
    }
}

fn is_host_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'.' || c == b'-'
}

/// Anchored match of `pattern` (with `*` wildcards limited to host characters) against `text`.
fn glob_match(pattern: &str, text: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some((b'*', rest)) => {
                // `*` matches zero or more host characters.
                let mut n = 0;
                loop {
                    if go(rest, &t[n..]) {
                        return true;
                    }
                    if n < t.len() && is_host_char(t[n]) {
                        n += 1;
                    } else {
                        return false;
                    }
                }
            }
            Some((c, rest)) => t.first() == Some(c) && go(rest, &t[1..]),
        }
    }
    go(pattern.as_bytes(), text.as_bytes())
}

/// Pick the first server-side protocol (server preference order) that the client offered in its
/// `Sec-WebSocket-Protocol` header(s).
pub fn select_protocol<'a>(supported: &'a [String], offered_header: &str) -> Option<&'a str> {
    let offered: Vec<&str> = offered_header
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    supported
        .iter()
        .find(|s| offered.contains(&s.as_str()))
        .map(String::as_str)
}

/// A `Sec-WebSocket-Protocol` token is an HTTP token (RFC 7230); anything else cannot be echoed.
pub fn is_valid_protocol_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_codes() {
        for ok in [1000, 1001, 1003, 1007, 1011, 1013, 3000, 4401, 4999] {
            assert!(is_valid_close_code(ok), "{ok}");
        }
        for bad in [0, 999, 1004, 1005, 1006, 1015, 1016, 2999, 5000, 65536] {
            assert!(!is_valid_close_code(bad), "{bad}");
        }
    }

    #[test]
    fn reason_is_cut_on_a_char_boundary() {
        assert_eq!(truncate_reason("short"), "short");
        let long = "é".repeat(100); // 200 bytes
        let cut = truncate_reason(&long);
        assert!(cut.len() <= MAX_CLOSE_REASON_BYTES);
        assert_eq!(cut.len(), 122);
        assert!(cut.chars().all(|c| c == 'é'));
        assert_eq!(truncate_reason(&"a".repeat(500)).len(), 123);
    }

    #[test]
    fn origin_wildcards() {
        let rules = OriginRules::new(vec![
            "https://app.example.com".into(),
            "https://*.example.org".into(),
            "http://localhost:*".into(),
        ]);
        assert!(rules.allows(Some("https://app.example.com")));
        assert!(rules.allows(Some("HTTPS://App.Example.com")));
        assert!(rules.allows(Some("https://a.b.example.org")));
        assert!(rules.allows(Some("http://localhost:3000")));
        assert!(!rules.allows(Some("https://example.org"))); // needs the dot label
        assert!(!rules.allows(Some("https://example.org.evil.com")));
        assert!(!rules.allows(Some("https://evil.com/.example.org")));
        assert!(!rules.allows(Some("https://evil.com?.example.org")));
        assert!(!rules.allows(Some("https://a@evil.com#.example.org")));
        assert!(!rules.allows(Some("http://localhost.evil.com:80/x")));
        assert!(!rules.allows(None));
        assert!(OriginRules::new(vec!["*".into()]).allows(None));
        assert!(OriginRules::new(vec!["*".into()]).allows(Some("null")));
    }

    #[test]
    fn path_normalisation() {
        assert_eq!(expected_path(None), None);
        assert_eq!(expected_path(Some("")), None);
        assert_eq!(expected_path(Some("  ")), None);
        assert_eq!(expected_path(Some("/v1/ws/")), Some("/v1/ws".to_owned()));
        assert_eq!(expected_path(Some("v1/ws")), Some("/v1/ws".to_owned()));
        assert_eq!(expected_path(Some("/")), Some("/".to_owned()));
    }

    #[test]
    fn protocol_selection() {
        let supported = vec!["chat.v2".to_owned(), "chat.v1".to_owned()];
        assert_eq!(
            select_protocol(&supported, "chat.v1, chat.v2"),
            Some("chat.v2")
        );
        assert_eq!(select_protocol(&supported, "chat.v1"), Some("chat.v1"));
        assert_eq!(select_protocol(&supported, "other"), None);
        assert!(is_valid_protocol_token("graphql-ws"));
        assert!(!is_valid_protocol_token("a b"));
        assert!(!is_valid_protocol_token("a,b"));
        assert!(!is_valid_protocol_token(""));
    }

    #[test]
    fn query_parsing() {
        let q = parse_query(Some("a=1&b=hello%20world&c&d=x+y"));
        assert_eq!(q["a"], "1");
        assert_eq!(q["b"], "hello world");
        assert_eq!(q["c"], "");
        assert_eq!(q["d"], "x y");
    }
}
