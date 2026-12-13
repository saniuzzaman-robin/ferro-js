# @ferro-js/ical

RFC 5545 iCalendar (`.ics`) generator & parser for Node.js powered by Rust (custom zero-dependency implementation).

## Install

```bash
npm install @ferro-js/ical
```

## Usage

```js
import { generateIcs, parseIcs } from '@ferro-js/ical';

const ics = generateIcs({
  name: 'Alumni Events',
  events: [
    {
      uid: 'evt-1@example.com',
      summary: 'Annual Reunion',
      starts: '2026-12-25T10:00:00Z',
      ends: '2026-12-25T13:00:00Z',
      location: 'Dhaka',
    },
  ],
});

const events = parseIcs(ics);
```

## Behaviour changes in 0.3.0

- A missing `uid` is now a random UUID and a missing `dtstamp` is "now" (both used to be fixed values).
- CR, LF and other control characters in `uid`, `url`, `rrule`, `method`, `status` and `prodid` are rejected (they enabled CRLF injection).
- Parsed events gain `startsTzid`, `endsTzid`, `allDay`, `organizer`, `attendees` and `alarms`; properties of a nested `VALARM` no longer overwrite the `VEVENT`'s.
- Malformed input (for example non-ASCII bytes inside a date) throws an error instead of aborting the process.
- New: all-day events (`VALUE=DATE`), `TZID` output, `ATTENDEE`/`ORGANIZER` and `VALARM`.
