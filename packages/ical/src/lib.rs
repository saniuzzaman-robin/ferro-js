use chrono::{DateTime, Utc};
use icalendar::{Calendar, CalendarComponent, Component, Event, EventLike};
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct IcalEventInput {
    pub uid: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    /// ISO-8601 UTC timestamp (e.g. `"2026-12-25T10:00:00Z"`).
    pub starts: String,
    /// ISO-8601 UTC timestamp (e.g. `"2026-12-25T12:00:00Z"`).
    pub ends: Option<String>,
}

#[napi(object)]
pub struct IcalCalendarInput {
    pub name: Option<String>,
    pub events: Vec<IcalEventInput>,
}

#[napi(object)]
pub struct ParsedIcalEvent {
    pub uid: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
}

fn parse_utc(iso: &str, field: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(iso)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| Error::from_reason(format!("Invalid RFC 3339 timestamp for '{field}' ('{iso}'): {e}")))
}

/// Generate an RFC 5545 `.ics` iCalendar string from structured events.
#[napi]
pub fn generate_ics(input: IcalCalendarInput) -> Result<String> {
    let mut cal = Calendar::new();
    if let Some(name) = input.name {
        cal.name(&name);
    }

    for ev in input.events {
        let starts = parse_utc(&ev.starts, "starts")?;
        let mut event = Event::new();
        if let Some(uid) = &ev.uid {
            event.uid(uid);
        }
        event.summary(&ev.summary);
        event.starts(starts);
        if let Some(ends_iso) = &ev.ends {
            event.ends(parse_utc(ends_iso, "ends")?);
        }
        if let Some(desc) = &ev.description {
            event.description(desc);
        }
        if let Some(loc) = &ev.location {
            event.location(loc);
        }
        if let Some(url) = &ev.url {
            event.url(url);
        }
        cal.push(event.done());
    }

    Ok(cal.done().to_string())
}

/// Parse an RFC 5545 `.ics` string into an array of events.
#[napi]
pub fn parse_ics(ics: String) -> Result<Vec<ParsedIcalEvent>> {
    let calendar: Calendar = ics
        .parse()
        .map_err(|e| Error::from_reason(format!("Failed to parse iCalendar: {e}")))?;

    let mut events = Vec::new();
    for component in &calendar.components {
        if let CalendarComponent::Event(ev) = component {
            events.push(ParsedIcalEvent {
                uid: ev.get_uid().map(ToOwned::to_owned),
                summary: ev.get_summary().map(ToOwned::to_owned),
                description: ev.get_description().map(ToOwned::to_owned),
                location: ev.get_location().map(ToOwned::to_owned),
                url: ev.get_url().map(ToOwned::to_owned),
            });
        }
    }

    Ok(events)
}
