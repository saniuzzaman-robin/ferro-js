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
