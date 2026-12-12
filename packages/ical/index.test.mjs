import assert from 'node:assert/strict';
import test from 'node:test';
import { generateIcs, parseIcs } from './index.js';

test('generateIcs and parseIcs round-trip all fields, timezones, escaping, and folding', () => {
  const ics = generateIcs({
    name: 'CoU Alumni',
    prodId: '-//CoU Alumni//Events//EN',
    method: 'PUBLISH',
    events: [
      {
        uid: 'evt-1@cou-alumni.org',
        summary: 'Annual Reunion, Dhaka; 2026',
        description: 'Line 1\nLine 2 with unicode বাংলা text that is long enough to trigger 75-octet RFC 5545 folding safely',
        location: 'Dhaka, Bangladesh',
        url: 'https://cou-alumni.saniuzzaman.dev/events/1',
        // +06:00 -> 10:00:00Z
        starts: '2026-12-25T16:00:00+06:00',
        ends: '2026-12-25T13:00:00Z',
        rrule: 'FREQ=YEARLY;COUNT=3',
        status: 'CONFIRMED',
      },
    ],
  });

  assert.ok(ics.includes('PRODID:-//CoU Alumni//Events//EN\r\n'));
  assert.ok(ics.includes('DTSTART:20261225T100000Z\r\n'));

  const parsed = parseIcs(ics);
  assert.equal(parsed.length, 1);
  assert.equal(parsed[0].uid, 'evt-1@cou-alumni.org');
  assert.equal(parsed[0].summary, 'Annual Reunion, Dhaka; 2026');
  assert.equal(
    parsed[0].description,
    'Line 1\nLine 2 with unicode বাংলা text that is long enough to trigger 75-octet RFC 5545 folding safely',
  );
  assert.equal(parsed[0].location, 'Dhaka, Bangladesh');
  assert.equal(parsed[0].starts, '2026-12-25T10:00:00Z');
  assert.equal(parsed[0].ends, '2026-12-25T13:00:00Z');
  assert.equal(parsed[0].rrule, 'FREQ=YEARLY;COUNT=3');
  assert.equal(parsed[0].status, 'CONFIRMED');
});

test('generateIcs rejects invalid ISO timestamps cleanly', () => {
  assert.throws(
    () =>
      generateIcs({
        events: [{ summary: 'Bad', starts: '2026-02-30T10:00:00Z' }],
      }),
    /Out-of-range RFC 3339/,
  );
});
