use napi::bindgen_prelude::*;
use napi_derive::napi;

const LINE_LIMIT_OCTETS: usize = 75;

#[napi(object)]
pub struct IcalEventInput {
    pub uid: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    /// RFC 3339 / ISO-8601 timestamp (e.g. `"2026-12-25T10:00:00Z"` or `"2026-12-25T16:00:00+06:00"`).
    pub starts: String,
    /// Optional RFC 3339 / ISO-8601 end timestamp.
    pub ends: Option<String>,
    /// Optional RFC 3339 timestamp for `DTSTAMP` (defaults to `starts`).
    pub dtstamp: Option<String>,
    /// Optional RFC 5545 recurrence rule (e.g. `"FREQ=WEEKLY;COUNT=10"`).
    pub rrule: Option<String>,
    /// Optional status (`"CONFIRMED"`, `"TENTATIVE"`, `"CANCELLED"`).
    pub status: Option<String>,
}

#[napi(object)]
pub struct IcalCalendarInput {
    pub name: Option<String>,
    pub prod_id: Option<String>,
    pub method: Option<String>,
    pub events: Vec<IcalEventInput>,
}

#[napi(object)]
pub struct ParsedIcalEvent {
    pub uid: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    /// Start timestamp in ISO-8601 UTC format (e.g. `"2026-12-25T10:00:00Z"`), if present.
    pub starts: Option<String>,
    /// End timestamp in ISO-8601 UTC format, if present.
    pub ends: Option<String>,
    pub rrule: Option<String>,
    pub status: Option<String>,
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(m);
    let d = u64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

/// True when every byte in `range` exists and is an ASCII digit. Checking this
/// before slicing guarantees the slice boundaries fall on UTF-8 char boundaries.
fn digits_at(b: &[u8], range: std::ops::Range<usize>) -> bool {
    b.get(range)
        .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)`) and normalize to UTC `YYYYMMDDTHHMMSSZ`.
fn parse_rfc3339_to_ics_utc(iso: &str, field: &str) -> Result<String> {
    let s = iso.trim();
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b't')
        || b[13] != b':'
        || b[16] != b':'
        || ![0..4, 5..7, 8..10, 11..13, 14..16, 17..19]
            .into_iter()
            .all(|r| digits_at(b, r))
    {
        return Err(Error::from_reason(format!(
            "Invalid RFC 3339 timestamp for '{field}' ('{iso}')"
        )));
    }
    let year: i32 = s[0..4]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid year in '{iso}'")))?;
    let month: u32 = s[5..7]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid month in '{iso}'")))?;
    let day: u32 = s[8..10]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid day in '{iso}'")))?;
    let hour: u32 = s[11..13]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid hour in '{iso}'")))?;
    let min: u32 = s[14..16]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid minute in '{iso}'")))?;
    let sec: u32 = s[17..19]
        .parse()
        .map_err(|_| Error::from_reason(format!("Invalid second in '{iso}'")))?;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || min > 59
        || sec > 59
    {
        return Err(Error::from_reason(format!(
            "Out-of-range RFC 3339 timestamp for '{field}' ('{iso}')"
        )));
    }

    // Skip optional fractional seconds
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(|c| c.is_ascii_digit()).count();
        if frac_len == 0 {
            return Err(Error::from_reason(format!(
                "Invalid fractional seconds in '{iso}'"
            )));
        }
        rest = &after_dot[frac_len..];
    }

    let offset_secs: i64 = if rest.eq_ignore_ascii_case("Z") {
        0
    } else if rest.len() == 6
        && (rest.starts_with('+') || rest.starts_with('-'))
        && rest.as_bytes()[3] == b':'
        && digits_at(rest.as_bytes(), 1..3)
        && digits_at(rest.as_bytes(), 4..6)
    {
        let sign: i64 = if rest.starts_with('+') { 1 } else { -1 };
        let oh: i64 = rest[1..3]
            .parse()
            .map_err(|_| Error::from_reason(format!("Invalid tz offset in '{iso}'")))?;
        let om: i64 = rest[4..6]
            .parse()
            .map_err(|_| Error::from_reason(format!("Invalid tz offset in '{iso}'")))?;
        if oh > 23 || om > 59 {
            return Err(Error::from_reason(format!("Invalid tz offset in '{iso}'")));
        }
        sign * (oh * 3600 + om * 60)
    } else {
        return Err(Error::from_reason(format!(
            "Missing timezone (Z or ±HH:MM) in RFC 3339 timestamp for '{field}' ('{iso}')"
        )));
    };

    let unix = days_from_civil(year, month, day) * 86_400
        + i64::from(hour) * 3600
        + i64::from(min) * 60
        + i64::from(sec)
        - offset_secs;

    let utc_days = unix.div_euclid(86_400);
    let rem = unix.rem_euclid(86_400) as u32;
    let (uy, um, ud) = civil_from_days(utc_days);
    let uh = rem / 3600;
    let umin = (rem % 3600) / 60;
    let usec = rem % 60;

    Ok(format!("{uy:04}{um:02}{ud:02}T{uh:02}{umin:02}{usec:02}Z"))
}

fn ics_timestamp_to_iso(val: &str) -> String {
    let s = val.trim();
    let b = s.as_bytes();
    if b.len() >= 15 && b[8] == b'T' && digits_at(b, 0..8) && digits_at(b, 9..15) {
        let suffix = if s.ends_with('Z') { "Z" } else { "" };
        return format!(
            "{}-{}-{}T{}:{}:{}{}",
            &s[0..4],
            &s[4..6],
            &s[6..8],
            &s[9..11],
            &s[11..13],
            &s[13..15],
            suffix
        );
    }
    if b.len() == 8 && b.iter().all(|c| c.is_ascii_digit()) {
        return format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]);
    }
    s.to_owned()
}

/// RFC 5545 TEXT escaping.
fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

/// RFC 5545 TEXT unescaping.
fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(';') => out.push(';'),
                Some(',') => out.push(','),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// RFC 5545 content line folding at 75 octets without ever splitting a UTF-8 codepoint.
fn push_folded(out: &mut String, line: &str) {
    if line.len() <= LINE_LIMIT_OCTETS {
        out.push_str(line);
        out.push_str("\r\n");
        return;
    }
    let mut bytes_on_line = 0usize;
    let mut limit = LINE_LIMIT_OCTETS;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if bytes_on_line + len > limit {
            out.push_str("\r\n ");
            bytes_on_line = 0;
            limit = LINE_LIMIT_OCTETS - 1;
        }
        out.push(ch);
        bytes_on_line += len;
    }
    out.push_str("\r\n");
}

/// Zero-dependency RFC 5545 iCalendar (`.ics`) generator with UTF-8-safe 75-octet line folding.
#[napi(catch_unwind)]
pub fn generate_ics(input: IcalCalendarInput) -> Result<String> {
    let prod_id = input.prod_id.as_deref().unwrap_or("-//ferro-js//ical//EN");
    let mut out = String::with_capacity(256 + input.events.len() * 256);

    push_folded(&mut out, "BEGIN:VCALENDAR");
    push_folded(&mut out, "VERSION:2.0");
    push_folded(&mut out, &format!("PRODID:{prod_id}"));
    push_folded(&mut out, "CALSCALE:GREGORIAN");
    if let Some(method) = &input.method {
        push_folded(
            &mut out,
            &format!("METHOD:{}", method.trim().to_ascii_uppercase()),
        );
    }
    if let Some(name) = &input.name {
        push_folded(&mut out, &format!("X-WR-CALNAME:{}", escape_text(name)));
    }

    for (idx, ev) in input.events.iter().enumerate() {
        let dtstart = parse_rfc3339_to_ics_utc(&ev.starts, "starts")?;
        let dtstamp = match &ev.dtstamp {
            Some(ts) => parse_rfc3339_to_ics_utc(ts, "dtstamp")?,
            None => dtstart.clone(),
        };
        let dtend = match &ev.ends {
            Some(ts) => Some(parse_rfc3339_to_ics_utc(ts, "ends")?),
            None => None,
        };

        push_folded(&mut out, "BEGIN:VEVENT");
        let uid = ev
            .uid
            .as_deref()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("event-{idx}-{dtstart}@ferro-js"));
        push_folded(&mut out, &format!("UID:{uid}"));
        push_folded(&mut out, &format!("DTSTAMP:{dtstamp}"));
        push_folded(&mut out, &format!("DTSTART:{dtstart}"));
        if let Some(end) = dtend {
            push_folded(&mut out, &format!("DTEND:{end}"));
        }
        push_folded(&mut out, &format!("SUMMARY:{}", escape_text(&ev.summary)));
        if let Some(desc) = &ev.description {
            push_folded(&mut out, &format!("DESCRIPTION:{}", escape_text(desc)));
        }
        if let Some(loc) = &ev.location {
            push_folded(&mut out, &format!("LOCATION:{}", escape_text(loc)));
        }
        if let Some(url) = &ev.url {
            push_folded(&mut out, &format!("URL:{url}"));
        }
        if let Some(rrule) = &ev.rrule {
            push_folded(&mut out, &format!("RRULE:{rrule}"));
        }
        if let Some(status) = &ev.status {
            push_folded(
                &mut out,
                &format!("STATUS:{}", status.trim().to_ascii_uppercase()),
            );
        }
        push_folded(&mut out, "END:VEVENT");
    }

    push_folded(&mut out, "END:VCALENDAR");
    Ok(out)
}

/// Zero-dependency RFC 5545 iCalendar (`.ics`) parser with proper line unfolding & full event fields.
#[napi(catch_unwind)]
pub fn parse_ics(ics: String) -> Result<Vec<ParsedIcalEvent>> {
    // RFC 5545 Section 3.1: unfold CRLF (or LF) followed by a single space or horizontal tab.
    let mut lines: Vec<String> = Vec::new();
    for raw_line in ics.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(cont) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(prev) = lines.last_mut() {
                prev.push_str(cont);
                continue;
            }
        }
        lines.push(line.to_owned());
    }

    let mut events = Vec::new();
    let mut current: Option<ParsedIcalEvent> = None;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            current = Some(ParsedIcalEvent {
                uid: None,
                summary: None,
                description: None,
                location: None,
                url: None,
                starts: None,
                ends: None,
                rrule: None,
                status: None,
            });
            continue;
        }
        if line.eq_ignore_ascii_case("END:VEVENT") {
            if let Some(ev) = current.take() {
                events.push(ev);
            }
            continue;
        }
        let Some(ev) = current.as_mut() else {
            continue;
        };
        let Some((left, value)) = line.split_once(':') else {
            continue;
        };
        let prop_name = left.split(';').next().unwrap_or(left).trim();
        if prop_name.eq_ignore_ascii_case("UID") {
            ev.uid = Some(value.to_owned());
        } else if prop_name.eq_ignore_ascii_case("SUMMARY") {
            ev.summary = Some(unescape_text(value));
        } else if prop_name.eq_ignore_ascii_case("DESCRIPTION") {
            ev.description = Some(unescape_text(value));
        } else if prop_name.eq_ignore_ascii_case("LOCATION") {
            ev.location = Some(unescape_text(value));
        } else if prop_name.eq_ignore_ascii_case("URL") {
            ev.url = Some(value.to_owned());
        } else if prop_name.eq_ignore_ascii_case("DTSTART") {
            ev.starts = Some(ics_timestamp_to_iso(value));
        } else if prop_name.eq_ignore_ascii_case("DTEND") {
            ev.ends = Some(ics_timestamp_to_iso(value));
        } else if prop_name.eq_ignore_ascii_case("RRULE") {
            ev.rrule = Some(value.to_owned());
        } else if prop_name.eq_ignore_ascii_case("STATUS") {
            ev.status = Some(value.to_owned());
        }
    }

    Ok(events)
}
