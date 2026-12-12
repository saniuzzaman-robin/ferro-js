use napi_derive::napi;
use woothee::parser::Parser;

#[napi(object)]
pub struct ParsedUserAgent {
    pub name: String,
    pub category: String,
    pub os: String,
    pub os_version: String,
    pub version: String,
    pub vendor: String,
    pub is_crawler: bool,
}

/// Parse an HTTP `User-Agent` header into browser, OS, vendor, category, and crawler status.
#[napi]
pub fn parse_user_agent(ua: String) -> ParsedUserAgent {
    let parser = Parser::new();
    match parser.parse(&ua) {
        Some(res) => ParsedUserAgent {
            name: res.name.to_owned(),
            category: res.category.to_owned(),
            os: res.os.to_owned(),
            os_version: res.os_version.into_owned(),
            version: res.version.to_owned(),
            vendor: res.vendor.to_owned(),
            is_crawler: res.category == "crawler",
        },
        None => ParsedUserAgent {
            name: "UNKNOWN".to_owned(),
            category: "UNKNOWN".to_owned(),
            os: "UNKNOWN".to_owned(),
            os_version: "UNKNOWN".to_owned(),
            version: "UNKNOWN".to_owned(),
            vendor: "UNKNOWN".to_owned(),
            is_crawler: false,
        },
    }
}

/// Fast check for whether a `User-Agent` belongs to a known crawler or bot.
#[napi]
pub fn is_bot(ua: String) -> bool {
    woothee::is_crawler(&ua)
}
