use napi_derive::napi;

#[napi(object)]
pub struct ParsedUserAgent {
    pub browser: String,
    pub browser_version: Option<String>,
    pub os: String,
    pub os_version: Option<String>,
    /// `"desktop" | "mobile" | "tablet" | "bot" | "unknown"`
    pub device_type: String,
    pub is_bot: bool,
    pub bot_name: Option<String>,
}

/// ASCII case-insensitive substring search with zero heap allocations.
#[inline]
fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

#[inline]
fn contains_ci(haystack: &str, needle: &str) -> bool {
    find_ascii_ci(haystack.as_bytes(), needle.as_bytes()).is_some()
}

/// Extract version token immediately following `prefix` (e.g. `Chrome/120.0.6099.109` -> `120.0.6099.109`).
fn extract_version_after(ua: &str, prefix: &str) -> Option<String> {
    let bytes = ua.as_bytes();
    let idx = find_ascii_ci(bytes, prefix.as_bytes())?;
    let rest = &ua[idx + prefix.len()..];
    let ver: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_')
        .map(|c| if c == '_' { '.' } else { c })
        .collect();
    let trimmed = ver.trim_matches('.');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

const KNOWN_BOTS: &[(&str, &str)] = &[
    ("GPTBot", "GPTBot"),
    ("OAI-SearchBot", "OAI-SearchBot"),
    ("ChatGPT-User", "ChatGPT-User"),
    ("ClaudeBot", "ClaudeBot"),
    ("anthropic-ai", "Anthropic"),
    ("PerplexityBot", "PerplexityBot"),
    ("Googlebot", "Googlebot"),
    ("Google-InspectionTool", "Googlebot"),
    ("Bingbot", "Bingbot"),
    ("Applebot", "Applebot"),
    ("Bytespider", "Bytespider"),
    ("DuckDuckBot", "DuckDuckBot"),
    ("YandexBot", "YandexBot"),
    ("Baiduspider", "Baiduspider"),
    ("AhrefsBot", "AhrefsBot"),
    ("SemrushBot", "SemrushBot"),
    ("facebookexternalhit", "Facebook"),
    ("Twitterbot", "Twitterbot"),
    ("Slackbot", "Slackbot"),
    ("Discordbot", "Discordbot"),
    ("LinkedInBot", "LinkedInBot"),
    ("WhatsApp", "WhatsApp"),
    ("TelegramBot", "TelegramBot"),
    ("UptimeRobot", "UptimeRobot"),
    ("Better Stack", "Better Stack"),
    ("HeadlessChrome", "HeadlessChrome"),
];

fn detect_bot(ua: &str) -> Option<&'static str> {
    for &(needle, name) in KNOWN_BOTS {
        if contains_ci(ua, needle) {
            return Some(name);
        }
    }
    if contains_ci(ua, "bot/")
        || contains_ci(ua, "crawler")
        || contains_ci(ua, "spider")
        || contains_ci(ua, "slurp")
    {
        return Some("Bot");
    }
    None
}

fn detect_browser(ua: &str) -> (&'static str, Option<String>) {
    // Order matters: Edge/Opera/Samsung/Vivaldi include "Chrome" and "Safari" tokens.
    if let Some(v) = extract_version_after(ua, "Edg/")
        .or_else(|| extract_version_after(ua, "EdgA/"))
        .or_else(|| extract_version_after(ua, "EdgiOS/"))
        .or_else(|| extract_version_after(ua, "Edge/"))
    {
        return ("Edge", Some(v));
    }
    if let Some(v) =
        extract_version_after(ua, "OPR/").or_else(|| extract_version_after(ua, "Opera/"))
    {
        return ("Opera", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "SamsungBrowser/") {
        return ("Samsung Internet", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "Vivaldi/") {
        return ("Vivaldi", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "Brave/") {
        return ("Brave", Some(v));
    }
    if let Some(v) =
        extract_version_after(ua, "Firefox/").or_else(|| extract_version_after(ua, "FxiOS/"))
    {
        return ("Firefox", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "Chrome/")
        .or_else(|| extract_version_after(ua, "CriOS/"))
        .or_else(|| extract_version_after(ua, "Chromium/"))
    {
        return ("Chrome", Some(v));
    }
    if contains_ci(ua, "Safari/") {
        let v =
            extract_version_after(ua, "Version/").or_else(|| extract_version_after(ua, "Safari/"));
        return ("Safari", v);
    }
    if let Some(v) = extract_version_after(ua, "curl/") {
        return ("curl", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "Go-http-client/") {
        return ("Go-http-client", Some(v));
    }
    if let Some(v) = extract_version_after(ua, "python-requests/")
        .or_else(|| extract_version_after(ua, "httpx/"))
    {
        return ("Python", Some(v));
    }
    if contains_ci(ua, "undici") || contains_ci(ua, "node-fetch") || contains_ci(ua, "axios/") {
        return ("Node.js", extract_version_after(ua, "axios/"));
    }
    ("Unknown", None)
}

fn detect_os(ua: &str) -> (&'static str, Option<String>) {
    if contains_ci(ua, "iPad") {
        let v = extract_version_after(ua, "CPU OS ");
        return ("iPadOS", v);
    }
    if contains_ci(ua, "iPhone") || contains_ci(ua, "iPod") {
        let v = extract_version_after(ua, "iPhone OS ");
        return ("iOS", v);
    }
    if contains_ci(ua, "Android") {
        let v = extract_version_after(ua, "Android ");
        return ("Android", v);
    }
    if contains_ci(ua, "Windows NT") {
        let raw = extract_version_after(ua, "Windows NT ");
        let mapped = match raw.as_deref() {
            Some("10.0") => Some("10/11".to_owned()),
            Some("6.3") => Some("8.1".to_owned()),
            Some("6.2") => Some("8".to_owned()),
            Some("6.1") => Some("7".to_owned()),
            other => other.map(ToOwned::to_owned),
        };
        return ("Windows", mapped);
    }
    if contains_ci(ua, "Windows") {
        return ("Windows", None);
    }
    if contains_ci(ua, "CrOS") {
        return ("ChromeOS", None);
    }
    if contains_ci(ua, "Mac OS X") || contains_ci(ua, "Macintosh") {
        let v = extract_version_after(ua, "Mac OS X ");
        return ("macOS", v);
    }
    if contains_ci(ua, "Linux") {
        return ("Linux", None);
    }
    ("Unknown", None)
}

fn detect_device_type(ua: &str, os: &str, is_bot: bool) -> &'static str {
    if is_bot {
        return "bot";
    }
    if os == "iPadOS"
        || contains_ci(ua, "Tablet")
        || (os == "Android" && !contains_ci(ua, "Mobile"))
    {
        return "tablet";
    }
    if os == "iOS" || contains_ci(ua, "Mobile") || os == "Android" {
        return "mobile";
    }
    if matches!(os, "macOS" | "Windows" | "Linux" | "ChromeOS") {
        return "desktop";
    }
    "unknown"
}

/// Zero-dependency, zero-regex HTTP `User-Agent` parser & modern bot/AI-crawler detector.
#[napi(catch_unwind)]
pub fn parse_user_agent(ua: String) -> ParsedUserAgent {
    let bot = detect_bot(&ua);
    let is_bot = bot.is_some();
    let (browser, browser_version) = detect_browser(&ua);
    let (os, os_version) = detect_os(&ua);
    let device_type = detect_device_type(&ua, os, is_bot);

    ParsedUserAgent {
        browser: if let Some(b) = bot {
            b.to_owned()
        } else {
            browser.to_owned()
        },
        browser_version,
        os: os.to_owned(),
        os_version,
        device_type: device_type.to_owned(),
        is_bot,
        bot_name: bot.map(ToOwned::to_owned),
    }
}

/// Fast zero-allocation check for whether a `User-Agent` belongs to a search engine or AI crawler/bot.
#[napi(catch_unwind)]
pub fn is_bot(ua: String) -> bool {
    detect_bot(&ua).is_some()
}
