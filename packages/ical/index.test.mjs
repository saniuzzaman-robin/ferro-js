import assert from 'node:assert/strict';
import test from 'node:test';
import { generateIcs, parseIcs } from './index.js';

test('generateIcs and parseIcs round-trip calendar events', () => {
  const ics = generateIcs({
    name: 'CoU Alumni',
    events: [
      {
        uid: 'evt-1@cou-alumni.org',
        summary: 'Annual Reunion',
        description: 'Meetup in Dhaka',
        location: 'Dhaka',
        url: 'https://cou-alumni.saniuzzaman.dev/events/1',
        starts: '2026-12-25T10:00:00Z',
        ends: '2026-12-25T13:00:00Z',
      },
    ],
  });

  assert.ok(ics.includes('BEGIN:VCALENDAR'));
  assert.ok(ics.includes('SUMMARY:Annual Reunion'));

  const parsed = parseIcs(ics);
  assert.equal(parsed.length, 1);
  assert.equal(parsed[0].uid, 'evt-1@cou-alumni.org');
  assert.equal(parsed[0].summary, 'Annual Reunion');
  assert.equal(parsed[0].location, 'Dhaka');
});

test('generateIcs rejects invalid ISO timestamps cleanly', () => {
  assert.throws(
    () =>
      generateIcs({
        events: [{ summary: 'Bad', starts: 'not-a-date' }],
      }),
    /Invalid RFC 3339 timestamp/,
  );
});
