# @ferro-js/ical

[![npm](https://img.shields.io/npm/v/@ferro-js/ical)](https://www.npmjs.com/package/@ferro-js/ical) ![license](https://img.shields.io/npm/l/@ferro-js/ical) ![node](https://img.shields.io/node/v/@ferro-js/ical)

RFC 5545 iCalendar (`.ics`) generator & parser for Node.js powered by Rust (custom zero-dependency implementation).

## Install

```bash
npm install @ferro-js/ical
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { generateIcs, parseIcs } from '@ferro-js/ical';

const ics = generateIcs({
  name: 'Team calendar',
  events: [
    {
      summary: 'Planning',
      starts: '2026-03-02T09:00:00Z',
      ends: '2026-03-02T10:00:00Z',
      location: 'Room 4',
      organizer: { email: 'lead@example.com', name: 'Lee' },
      attendees: [{ email: 'a@example.com', rsvp: true }],
      alarms: [{ minutesBefore: 15 }],
    },
    { summary: 'Holiday', starts: '2026-03-10', allDay: true },
    { summary: 'Standup', starts: '2026-03-03T09:30:00', tzid: 'Europe/Berlin', rrule: 'FREQ=WEEKLY;BYDAY=MO,TU,WE' },
  ],
});

const events = parseIcs(ics);
events[0].attendees[0].email;   // 'a@example.com'
```

### Generating

- `starts` / `ends` are ISO-8601. A trailing `Z` writes UTC; with `tzid` the local time is written with a `TZID` parameter; with `allDay: true` the date is written as `VALUE=DATE`.
- A missing `uid` is a random UUID and a missing `dtstamp` is "now", so repeated calls produce distinct events; pass your own `uid` to update an existing event in a client.
- `method` (`PUBLISH`, `REQUEST`, `CANCEL`, ...) and `prodId` control the calendar header.
- Long lines are folded at 75 octets and text is escaped as RFC 5545 requires.
- CR, LF and other control characters in `uid`, `url`, `rrule`, `method`, `status` and `prodid` are rejected, which prevents injecting extra iCalendar properties.

### Parsing

`parseIcs` returns one object per `VEVENT`, with `startsTzid` / `endsTzid` when the source had a `TZID`, `allDay`, `organizer`, `attendees` and `alarms`. Properties of nested `VALARM` blocks do not overwrite the event's own. Quoted parameters (`CN="Doe, Jane"`) are handled, and unfolded lines are rejoined. Dates are returned as they were written (they are not converted to another zone).

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface IcalPerson {
  /** Address without the `mailto:` prefix. */
  email: string
  /** Display name (`CN`). */
  name?: string
  /** `ROLE` parameter, e.g. `"REQ-PARTICIPANT"`. Ignored for organizers. */
  role?: string
  /** `PARTSTAT` parameter, e.g. `"ACCEPTED"`. Ignored for organizers. */
  partstat?: string
  /** `RSVP` parameter. Ignored for organizers. */
  rsvp?: boolean
}
export interface IcalAlarm {
  /** Minutes before the event start at which the alarm fires. */
  minutesBefore: number
  /** `"DISPLAY"` (default) or `"AUDIO"`. */
  action?: string
  /** Text shown for `DISPLAY` alarms (defaults to the event summary). */
  description?: string
}
export interface IcalEventInput {
  /** Defaults to a random `<uuid>@ferro-js`. */
  uid?: string
  summary: string
  description?: string
  location?: string
  url?: string
  /**
   * RFC 3339 / ISO-8601 timestamp (e.g. `"2026-12-25T10:00:00Z"` or `"2026-12-25T16:00:00+06:00"`).
   * With `allDay` this is a date (`"2026-12-25"`); with `tzid` it is a local time without
   * offset (`"2026-12-25T16:00:00"`).
   */
  starts: string
  /** Optional end, in the same form as `starts`. For `allDay` events the end date is exclusive. */
  ends?: string
  /** Optional RFC 3339 timestamp for `DTSTAMP` (defaults to the current time). */
  dtstamp?: string
  /** Optional RFC 5545 recurrence rule (e.g. `"FREQ=WEEKLY;COUNT=10"`). */
  rrule?: string
  /** Optional status (`"CONFIRMED"`, `"TENTATIVE"`, `"CANCELLED"`). */
  status?: string
  /** Emit `DTSTART;VALUE=DATE` / `DTEND;VALUE=DATE`. `starts`/`ends` must be `YYYY-MM-DD`. */
  allDay?: boolean
  /**
   * IANA zone name (e.g. `"Asia/Dhaka"`). Emits `DTSTART;TZID=...` with local times. No
   * `VTIMEZONE` component is written, so consumers must know the zone by name.
   */
  tzid?: string
  organizer?: IcalPerson
  attendees?: Array<IcalPerson>
  alarms?: Array<IcalAlarm>
}
export interface IcalCalendarInput {
  name?: string
  prodId?: string
  method?: string
  events: Array<IcalEventInput>
}
export interface ParsedIcalPerson {
  /** Address without the `mailto:` prefix. */
  email: string
  name?: string
  role?: string
  partstat?: string
  rsvp?: boolean
}
export interface ParsedIcalAlarm {
  action?: string
  /** Raw `TRIGGER` value, e.g. `"-PT15M"`. */
  trigger?: string
  description?: string
}
export interface ParsedIcalEvent {
  uid?: string
  summary?: string
  description?: string
  location?: string
  url?: string
  /**
   * Start as an ISO-8601 string. A trailing `Z` means UTC; without it the value is a local
   * time in `startsTzid` (or a floating time when there is none). Date-only for all-day events.
   */
  starts?: string
  /** `TZID` parameter of `DTSTART`, if any. */
  startsTzid?: string
  /** End, in the same form as `starts`. */
  ends?: string
  /** `TZID` parameter of `DTEND`, if any. */
  endsTzid?: string
  /** True when `DTSTART` has `VALUE=DATE`. */
  allDay: boolean
  rrule?: string
  status?: string
  organizer?: ParsedIcalPerson
  attendees: Array<ParsedIcalPerson>
  alarms: Array<ParsedIcalAlarm>
}
/** Zero-dependency RFC 5545 iCalendar (`.ics`) generator with UTF-8-safe 75-octet line folding. */
export declare function generateIcs(input: IcalCalendarInput): string
/** Zero-dependency RFC 5545 iCalendar (`.ics`) parser with proper line unfolding & full event fields. */
export declare function parseIcs(ics: string): Array<ParsedIcalEvent>
```

## Behaviour changes in 0.3.0

- A missing `uid` is now a random UUID and a missing `dtstamp` is "now" (both used to be fixed values).
- CR, LF and other control characters in `uid`, `url`, `rrule`, `method`, `status` and `prodid` are rejected (they enabled CRLF injection).
- Parsed events gain `startsTzid`, `endsTzid`, `allDay`, `organizer`, `attendees` and `alarms`; properties of a nested `VALARM` no longer overwrite the `VEVENT`'s.
- Malformed input (for example non-ASCII bytes inside a date) throws an error instead of aborting the process.
- New: all-day events (`VALUE=DATE`), `TZID` output, `ATTENDEE`/`ORGANIZER` and `VALARM`.

## License

MIT
