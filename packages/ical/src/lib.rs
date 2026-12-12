use napi::bindgen_prelude::*;
use napi_derive::napi;

const LINE_LIMIT_OCTETS: usize = 75;

#[napi(object)]
pub struct IcalPerson {
    /// Address without the `mailto:` prefix.
    pub email: String,
    /// Display name (`CN`).
    pub name: Option<String>,
    /// `ROLE` parameter, e.g. `"REQ-PARTICIPANT"`. Ignored for organizers.
    pub role: Option<String>,
    /// `PARTSTAT` parameter, e.g. `"ACCEPTED"`. Ignored for organizers.
    pub partstat: Option<String>,
    /// `RSVP` parameter. Ignored for organizers.
    pub rsvp: Option<bool>,
}

#[napi(object)]
pub struct IcalAlarm {
    /// Minutes before the event start at which the alarm fires.
    pub minutes_before: u32,
    /// `"DISPLAY"` (default) or `"AUDIO"`.
    pub action: Option<String>,
    /// Text shown for `DISPLAY` alarms (defaults to the event summary).
    pub description: Option<String>,
}

#[napi(object)]
pub struct IcalEventInput {
    /// Defaults to a random `<uuid>@ferro-js`.
    pub uid: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    /// RFC 3339 / ISO-8601 timestamp (e.g. `"2026-12-25T10:00:00Z"` or `"2026-12-25T16:00:00+06:00"`).
    /// With `allDay` this is a date (`"2026-12-25"`); with `tzid` it is a local time without
    /// offset (`"2026-12-25T16:00:00"`).
    pub starts: String,
    /// Optional end, in the same form as `starts`. For `allDay` events the end date is exclusive.
    pub ends: Option<String>,
    /// Optional RFC 3339 timestamp for `DTSTAMP` (defaults to the current time).
    pub dtstamp: Option<String>,
    /// Optional RFC 5545 recurrence rule (e.g. `"FREQ=WEEKLY;COUNT=10"`).
    pub rrule: Option<String>,
    /// Optional status (`"CONFIRMED"`, `"TENTATIVE"`, `"CANCELLED"`).
    pub status: Option<String>,
    /// Emit `DTSTART;VALUE=DATE` / `DTEND;VALUE=DATE`. `starts`/`ends` must be `YYYY-MM-DD`.
    pub all_day: Option<bool>,
    /// IANA zone name (e.g. `"Asia/Dhaka"`). Emits `DTSTART;TZID=...` with local times. No
    /// `VTIMEZONE` component is written, so consumers must know the zone by name.
    pub tzid: Option<String>,
    pub organizer: Option<IcalPerson>,
    pub attendees: Option<Vec<IcalPerson>>,
    pub alarms: Option<Vec<IcalAlarm>>,
}

#[napi(object)]
pub struct IcalCalendarInput {
    pub name: Option<String>,
    pub prod_id: Option<String>,
    pub method: Option<String>,
    pub events: Vec<IcalEventInput>,
}

#[napi(object)]
#[derive(Default)]
pub struct ParsedIcalPerson {
    /// Address without the `mailto:` prefix.
    pub email: String,
    pub name: Option<String>,
    pub role: Option<String>,
    pub partstat: Option<String>,
    pub rsvp: Option<bool>,
}

#[napi(object)]
#[derive(Default)]
pub struct ParsedIcalAlarm {
    pub action: Option<String>,
    /// Raw `TRIGGER` value, e.g. `"-PT15M"`.
    pub trigger: Option<String>,
    pub description: Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct ParsedIcalEvent {
    pub uid: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    /// Start as an ISO-8601 string. A trailing `Z` means UTC; without it the value is a local
    /// time in `startsTzid` (or a floating time when there is none). Date-only for all-day events.
    pub starts: Option<String>,
    /// `TZID` parameter of `DTSTART`, if any.
    pub starts_tzid: Option<String>,
    /// End, in the same form as `starts`.
    pub ends: Option<String>,
    /// `TZID` parameter of `DTEND`, if any.
    pub ends_tzid: Option<String>,
    /// True when `DTSTART` has `VALUE=DATE`.
    pub all_day: bool,
    pub rrule: Option<String>,
    pub status: Option<String>,
    pub organizer: Option<ParsedIcalPerson>,
    pub attendees: Vec<ParsedIcalPerson>,
    pub alarms: Vec<ParsedIcalAlarm>,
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

fn invalid_ts(field: &str, iso: &str) -> Error {
    Error::from_reason(format!(
        "Invalid RFC 3339 timestamp for '{field}' ('{iso}')"
    ))
}

fn out_of_range_ts(field: &str, iso: &str) -> Error {
    Error::from_reason(format!(
        "Out-of-range RFC 3339 timestamp for '{field}' ('{iso}')"
    ))
}

/// Parse and range-check `YYYY-MM-DD` at the start of `s`.
fn parse_date_part(s: &str, iso: &str, field: &str) -> Result<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() < 10
        || b[4] != b'-'
        || b[7] != b'-'
        || ![0..4, 5..7, 8..10].into_iter().all(|r| digits_at(b, r))
    {
        return Err(invalid_ts(field, iso));
    }
    let year: i32 = s[0..4].parse().map_err(|_| invalid_ts(field, iso))?;
    let month: u32 = s[5..7].parse().map_err(|_| invalid_ts(field, iso))?;
    let day: u32 = s[8..10].parse().map_err(|_| invalid_ts(field, iso))?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return Err(out_of_range_ts(field, iso));
    }
    Ok((year, month, day))
}

type DateTimeParts = (i32, u32, u32, u32, u32, u32);

/// Parse `YYYY-MM-DDTHH:MM:SS[.fff]` and return the parts plus the unparsed rest (the offset).
fn parse_datetime_part<'a>(s: &'a str, iso: &str, field: &str) -> Result<(DateTimeParts, &'a str)> {
    let b = s.as_bytes();
    if b.len() < 19
        || (b[10] != b'T' && b[10] != b't')
        || b[13] != b':'
        || b[16] != b':'
        || ![11..13, 14..16, 17..19]
            .into_iter()
            .all(|r| digits_at(b, r))
    {
        return Err(invalid_ts(field, iso));
    }
    let (year, month, day) = parse_date_part(s, iso, field)?;
    let hour: u32 = s[11..13].parse().map_err(|_| invalid_ts(field, iso))?;
    let min: u32 = s[14..16].parse().map_err(|_| invalid_ts(field, iso))?;
    let sec: u32 = s[17..19].parse().map_err(|_| invalid_ts(field, iso))?;
    if hour > 23 || min > 59 || sec > 59 {
        return Err(out_of_range_ts(field, iso));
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
    Ok(((year, month, day, hour, min, sec), rest))
}

fn format_utc(unix: i64) -> String {
    let (y, m, d) = civil_from_days(unix.div_euclid(86_400));
    let rem = unix.rem_euclid(86_400) as u32;
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Current time as `YYYYMMDDTHHMMSSZ`.
fn now_ics_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    format_utc(secs)
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)`) and normalize to UTC `YYYYMMDDTHHMMSSZ`.
fn parse_rfc3339_to_ics_utc(iso: &str, field: &str) -> Result<String> {
    let s = iso.trim();
    let ((year, month, day, hour, min, sec), rest) = parse_datetime_part(s, iso, field)?;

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
    Ok(format_utc(unix))
}

/// Local `YYYY-MM-DDTHH:MM:SS` (no offset, no `Z`) to `YYYYMMDDTHHMMSS`, for `TZID` properties.
fn parse_local_to_ics(iso: &str, field: &str) -> Result<String> {
    let s = iso.trim();
    let ((y, m, d, h, mi, se), rest) = parse_datetime_part(s, iso, field)?;
    if !rest.is_empty() {
        return Err(Error::from_reason(format!(
            "'{field}' must be a local time without offset or 'Z' when tzid is set ('{iso}')"
        )));
    }
    Ok(format!("{y:04}{m:02}{d:02}T{h:02}{mi:02}{se:02}"))
}

/// `YYYY-MM-DD` to `YYYYMMDD`, for `VALUE=DATE` properties.
fn parse_date_to_ics(iso: &str, field: &str) -> Result<String> {
    let s = iso.trim();
    if s.len() != 10 {
        return Err(Error::from_reason(format!(
            "'{field}' must be a YYYY-MM-DD date when allDay is set ('{iso}')"
        )));
    }
    let (y, m, d) = parse_date_part(s, iso, field)?;
    Ok(format!("{y:04}{m:02}{d:02}"))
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

/// Reject control characters (CR, LF, NUL, ...) in values written verbatim to a content line,
/// which would otherwise let callers inject extra properties.
fn no_ctl<'a>(field: &str, value: &'a str) -> Result<&'a str> {
    if value.chars().any(char::is_control) {
        return Err(Error::from_reason(format!(
            "'{field}' must not contain control characters (CR, LF, ...)"
        )));
    }
    Ok(value)
}

/// Value of a parameter token such as `ROLE` or `PARTSTAT`: letters, digits and `-` only.
fn param_token(field: &str, value: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::from_reason(format!(
            "'{field}' may only contain letters, digits and '-' ('{value}')"
        )));
    }
    Ok(v.to_ascii_uppercase())
}

fn validate_tzid(tzid: &str) -> Result<&str> {
    let ok = !tzid.is_empty()
        && tzid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '/' | '.'));
    if !ok {
        return Err(Error::from_reason(format!(
            "Invalid tzid '{tzid}': expected an IANA zone name such as 'Asia/Dhaka'"
        )));
    }
    Ok(tzid)
}

/// `DTSTART` / `DTEND` content line for the three supported forms (UTC, `TZID`, all-day).
fn time_line(
    prop: &str,
    value: &str,
    field: &str,
    all_day: bool,
    tzid: Option<&str>,
) -> Result<String> {
    if all_day {
        Ok(format!(
            "{prop};VALUE=DATE:{}",
            parse_date_to_ics(value, field)?
        ))
    } else if let Some(tz) = tzid {
        Ok(format!(
            "{prop};TZID={tz}:{}",
            parse_local_to_ics(value, field)?
        ))
    } else {
        Ok(format!(
            "{prop}:{}",
            parse_rfc3339_to_ics_utc(value, field)?
        ))
    }
}

fn person_line(prop: &str, p: &IcalPerson, is_attendee: bool) -> Result<String> {
    let email = no_ctl(&format!("{prop} email"), p.email.trim())?;
    if email.is_empty() {
        return Err(Error::from_reason(format!(
            "{prop} email must not be empty"
        )));
    }
    let mut line = prop.to_owned();
    if let Some(name) = &p.name {
        let name = no_ctl(&format!("{prop} name"), name)?;
        if name.contains('"') {
            return Err(Error::from_reason(format!(
                "{prop} name must not contain double quotes"
            )));
        }
        line.push_str(&format!(";CN=\"{name}\""));
    }
    if is_attendee {
        if let Some(role) = &p.role {
            line.push_str(&format!(";ROLE={}", param_token("ATTENDEE role", role)?));
        }
        if let Some(partstat) = &p.partstat {
            line.push_str(&format!(
                ";PARTSTAT={}",
                param_token("ATTENDEE partstat", partstat)?
            ));
        }
        if let Some(rsvp) = p.rsvp {
            line.push_str(if rsvp { ";RSVP=TRUE" } else { ";RSVP=FALSE" });
        }
    }
    line.push_str(&format!(":mailto:{email}"));
    Ok(line)
}

/// Zero-dependency RFC 5545 iCalendar (`.ics`) generator with UTF-8-safe 75-octet line folding.
#[napi(catch_unwind)]
pub fn generate_ics(input: IcalCalendarInput) -> Result<String> {
    let prod_id = no_ctl(
        "prodId",
        input.prod_id.as_deref().unwrap_or("-//ferro-js//ical//EN"),
    )?;
    let mut out = String::with_capacity(256 + input.events.len() * 256);

    push_folded(&mut out, "BEGIN:VCALENDAR");
    push_folded(&mut out, "VERSION:2.0");
    push_folded(&mut out, &format!("PRODID:{prod_id}"));
    push_folded(&mut out, "CALSCALE:GREGORIAN");
    if let Some(method) = &input.method {
        let method = no_ctl("method", method)?;
        push_folded(
            &mut out,
            &format!("METHOD:{}", method.trim().to_ascii_uppercase()),
        );
    }
    if let Some(name) = &input.name {
        push_folded(&mut out, &format!("X-WR-CALNAME:{}", escape_text(name)));
    }

    for ev in &input.events {
        let all_day = ev.all_day.unwrap_or(false);
        let tzid = ev.tzid.as_deref().map(validate_tzid).transpose()?;
        if all_day && tzid.is_some() {
            return Err(Error::from_reason(
                "allDay and tzid cannot be combined".to_owned(),
            ));
        }
        let dtstart = time_line("DTSTART", &ev.starts, "starts", all_day, tzid)?;
        let dtend = ev
            .ends
            .as_deref()
            .map(|ts| time_line("DTEND", ts, "ends", all_day, tzid))
            .transpose()?;
        let dtstamp = match &ev.dtstamp {
            Some(ts) => parse_rfc3339_to_ics_utc(ts, "dtstamp")?,
            None => now_ics_utc(),
        };
        let uid = match &ev.uid {
            Some(uid) => no_ctl("uid", uid)?.to_owned(),
            None => format!("{}@ferro-js", uuid::Uuid::new_v4()),
        };

        push_folded(&mut out, "BEGIN:VEVENT");
        push_folded(&mut out, &format!("UID:{uid}"));
        push_folded(&mut out, &format!("DTSTAMP:{dtstamp}"));
        push_folded(&mut out, &dtstart);
        if let Some(end) = dtend {
            push_folded(&mut out, &end);
        }
        push_folded(&mut out, &format!("SUMMARY:{}", escape_text(&ev.summary)));
        if let Some(desc) = &ev.description {
            push_folded(&mut out, &format!("DESCRIPTION:{}", escape_text(desc)));
        }
        if let Some(loc) = &ev.location {
            push_folded(&mut out, &format!("LOCATION:{}", escape_text(loc)));
        }
        if let Some(url) = &ev.url {
            push_folded(&mut out, &format!("URL:{}", no_ctl("url", url)?));
        }
        if let Some(rrule) = &ev.rrule {
            push_folded(&mut out, &format!("RRULE:{}", no_ctl("rrule", rrule)?));
        }
        if let Some(status) = &ev.status {
            let status = no_ctl("status", status)?;
            push_folded(
                &mut out,
                &format!("STATUS:{}", status.trim().to_ascii_uppercase()),
            );
        }
        if let Some(org) = &ev.organizer {
            push_folded(&mut out, &person_line("ORGANIZER", org, false)?);
        }
        for att in ev.attendees.iter().flatten() {
            push_folded(&mut out, &person_line("ATTENDEE", att, true)?);
        }
        for alarm in ev.alarms.iter().flatten() {
            let action = match alarm
                .action
                .as_deref()
                .map(|a| a.trim().to_ascii_uppercase())
            {
                None => "DISPLAY".to_owned(),
                Some(a) if a == "DISPLAY" || a == "AUDIO" => a,
                Some(a) => {
                    return Err(Error::from_reason(format!(
                        "Unsupported alarm action '{a}' (expected DISPLAY or AUDIO)"
                    )))
                }
            };
            push_folded(&mut out, "BEGIN:VALARM");
            push_folded(&mut out, &format!("ACTION:{action}"));
            push_folded(&mut out, &format!("TRIGGER:-PT{}M", alarm.minutes_before));
            if action == "DISPLAY" {
                let text = alarm.description.as_deref().unwrap_or(&ev.summary);
                push_folded(&mut out, &format!("DESCRIPTION:{}", escape_text(text)));
            }
            push_folded(&mut out, "END:VALARM");
        }
        push_folded(&mut out, "END:VEVENT");
    }

    push_folded(&mut out, "END:VCALENDAR");
    Ok(out)
}

struct ContentLine<'a> {
    name: &'a str,
    params: Vec<(&'a str, &'a str)>,
    value: &'a str,
}

impl ContentLine<'_> {
    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| *v)
    }
}

/// Split a content line into name, parameters and value, treating `:` and `;` inside
/// double-quoted parameter values as data (RFC 5545 section 3.1).
fn parse_content_line(line: &str) -> Option<ContentLine<'_>> {
    let mut in_quotes = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (left, value) = (&line[..colon], &line[colon + 1..]);

    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    in_quotes = false;
    for (i, c) in left.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(&left[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&left[start..]);

    let params = parts[1..]
        .iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim(), v.trim().trim_matches('"')))
        })
        .collect();
    Some(ContentLine {
        name: parts[0].trim(),
        params,
        value,
    })
}

fn parse_person(cl: &ContentLine) -> ParsedIcalPerson {
    let v = cl.value.trim();
    let email = match v.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("mailto:") => &v[7..],
        _ => v,
    };
    ParsedIcalPerson {
        email: email.to_owned(),
        name: cl.param("CN").map(str::to_owned),
        role: cl.param("ROLE").map(str::to_owned),
        partstat: cl.param("PARTSTAT").map(str::to_owned),
        rsvp: cl.param("RSVP").map(|v| v.eq_ignore_ascii_case("TRUE")),
    }
}

fn apply_event_prop(ev: &mut ParsedIcalEvent, cl: &ContentLine) {
    let value = cl.value;
    match cl.name.to_ascii_uppercase().as_str() {
        "UID" => ev.uid = Some(value.to_owned()),
        "SUMMARY" => ev.summary = Some(unescape_text(value)),
        "DESCRIPTION" => ev.description = Some(unescape_text(value)),
        "LOCATION" => ev.location = Some(unescape_text(value)),
        "URL" => ev.url = Some(value.to_owned()),
        "DTSTART" => {
            ev.starts = Some(ics_timestamp_to_iso(value));
            ev.starts_tzid = cl.param("TZID").map(str::to_owned);
            ev.all_day = cl
                .param("VALUE")
                .is_some_and(|v| v.eq_ignore_ascii_case("DATE"));
        }
        "DTEND" => {
            ev.ends = Some(ics_timestamp_to_iso(value));
            ev.ends_tzid = cl.param("TZID").map(str::to_owned);
        }
        "RRULE" => ev.rrule = Some(value.to_owned()),
        "STATUS" => ev.status = Some(value.to_owned()),
        "ORGANIZER" => ev.organizer = Some(parse_person(cl)),
        "ATTENDEE" => ev.attendees.push(parse_person(cl)),
        _ => {}
    }
}

fn apply_alarm_prop(alarm: &mut ParsedIcalAlarm, cl: &ContentLine) {
    match cl.name.to_ascii_uppercase().as_str() {
        "ACTION" => alarm.action = Some(cl.value.to_owned()),
        "TRIGGER" => alarm.trigger = Some(cl.value.to_owned()),
        "DESCRIPTION" => alarm.description = Some(unescape_text(cl.value)),
        _ => {}
    }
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
    let mut alarm: Option<ParsedIcalAlarm> = None;
    // Open components, so properties of VALARM, VTIMEZONE, ... don't overwrite VEVENT ones.
    let mut stack: Vec<String> = Vec::new();

    for line in &lines {
        let Some(cl) = parse_content_line(line) else {
            continue;
        };
        if cl.name.eq_ignore_ascii_case("BEGIN") {
            let comp = cl.value.trim().to_ascii_uppercase();
            match comp.as_str() {
                "VEVENT" => current = Some(ParsedIcalEvent::default()),
                "VALARM" if current.is_some() => alarm = Some(ParsedIcalAlarm::default()),
                _ => {}
            }
            stack.push(comp);
            continue;
        }
        if cl.name.eq_ignore_ascii_case("END") {
            let comp = cl.value.trim().to_ascii_uppercase();
            let Some(pos) = stack.iter().rposition(|c| *c == comp) else {
                continue;
            };
            stack.truncate(pos);
            match comp.as_str() {
                "VEVENT" => {
                    alarm = None;
                    if let Some(ev) = current.take() {
                        events.push(ev);
                    }
                }
                "VALARM" => {
                    if let (Some(a), Some(ev)) = (alarm.take(), current.as_mut()) {
                        ev.alarms.push(a);
                    }
                }
                _ => {}
            }
            continue;
        }
        match stack.last().map(String::as_str) {
            Some("VEVENT") => {
                if let Some(ev) = current.as_mut() {
                    apply_event_prop(ev, &cl);
                }
            }
            Some("VALARM") => {
                if let Some(a) = alarm.as_mut() {
                    apply_alarm_prop(a, &cl);
                }
            }
            _ => {}
        }
    }

    Ok(events)
}
