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

test('generateIcs rejects non-ASCII and non-digit timestamps without crashing', () => {
  for (const starts of [
    '2026-12-25T10:00:0é0Z',
    '2026-12-25T10:00:00+0é:00',
    '2é26-12-25T10:00:00Z',
    '+026-12-25T10:00:00Z',
    '2026-12-25T10:00:00+-1:00',
  ]) {
    assert.throws(() => generateIcs({ events: [{ summary: 'x', starts }] }), /Invalid|Missing timezone/, starts);
  }
});

test('parseIcs leaves malformed non-ASCII timestamps unchanged instead of crashing', () => {
  const ics = 'BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:202é122T100000Z\r\nDTEND:20261225Té00000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n';
  const [event] = parseIcs(ics);
  assert.equal(event.starts, '202é122T100000Z');
  assert.equal(event.ends, '20261225Té00000Z');
});

test('generateIcs rejects CR/LF/control characters in raw fields', () => {
  const base = { summary: 'x', starts: '2026-12-25T10:00:00Z' };
  const bad = 'a\r\nATTENDEE:mailto:evil@example.com';
  for (const ev of [{ uid: bad }, { url: bad }, { rrule: bad }, { status: bad }]) {
    assert.throws(() => generateIcs({ events: [{ ...base, ...ev }] }), /control characters/);
  }
  assert.throws(() => generateIcs({ prodId: bad, events: [] }), /control characters/);
  assert.throws(() => generateIcs({ method: bad, events: [] }), /control characters/);
});

test('generateIcs defaults to a random UID and a current DTSTAMP', () => {
  const ics = generateIcs({ events: [{ summary: 'x', starts: '2026-12-25T10:00:00Z' }] });
  const [uid] = ics.match(/UID:(.+)\r\n/).slice(1);
  assert.match(uid, /^[0-9a-f-]{36}@ferro-js$/);
  const stamp = ics.match(/DTSTAMP:(\d{8}T\d{6}Z)/)[1];
  assert.notEqual(stamp, '20261225T100000Z');
  const ics2 = generateIcs({ events: [{ summary: 'x', starts: '2026-12-25T10:00:00Z' }] });
  assert.notEqual(ics2.match(/UID:(.+)\r\n/)[1], uid);
});

test('all-day, TZID, attendees, organizer and alarms round-trip', () => {
  const ics = generateIcs({
    events: [
      { uid: 'a', summary: 'Holiday', starts: '2026-12-25', ends: '2026-12-26', allDay: true },
      {
        uid: 'b',
        summary: 'Meet',
        starts: '2026-12-25T16:00:00',
        ends: '2026-12-25T17:00:00',
        tzid: 'Asia/Dhaka',
        organizer: { email: 'boss@example.com', name: 'Boss, The' },
        attendees: [{ email: 'a@example.com', name: 'A', role: 'req-participant', partstat: 'accepted', rsvp: true }],
        alarms: [{ minutesBefore: 15 }, { minutesBefore: 5, action: 'audio' }],
      },
    ],
  });
  assert.ok(ics.includes('DTSTART;VALUE=DATE:20261225\r\n'));
  assert.ok(ics.includes('DTSTART;TZID=Asia/Dhaka:20261225T160000\r\n'));
  const [day, meet] = parseIcs(ics);
  assert.equal(day.allDay, true);
  assert.equal(day.starts, '2026-12-25');
  assert.equal(meet.allDay, false);
  assert.equal(meet.starts, '2026-12-25T16:00:00');
  assert.equal(meet.startsTzid, 'Asia/Dhaka');
  assert.equal(meet.endsTzid, 'Asia/Dhaka');
  assert.deepEqual(meet.organizer, { email: 'boss@example.com', name: 'Boss, The' });
  assert.deepEqual(meet.attendees, [
    { email: 'a@example.com', name: 'A', role: 'REQ-PARTICIPANT', partstat: 'ACCEPTED', rsvp: true },
  ]);
  assert.deepEqual(
    meet.alarms.map((a) => [a.action, a.trigger, a.description]),
    [['DISPLAY', '-PT15M', 'Meet'], ['AUDIO', '-PT5M', undefined]],
  );
});

test('generateIcs validates allDay / tzid inputs', () => {
  const ev = { summary: 'x' };
  assert.throws(() => generateIcs({ events: [{ ...ev, starts: '2026-12-25T10:00:00Z', allDay: true }] }), /YYYY-MM-DD/);
  assert.throws(() => generateIcs({ events: [{ ...ev, starts: '2026-12-25T10:00:00Z', tzid: 'Asia/Dhaka' }] }), /local time/);
  assert.throws(() => generateIcs({ events: [{ ...ev, starts: '2026-12-25', allDay: true, tzid: 'Asia/Dhaka' }] }), /cannot be combined/);
  assert.throws(() => generateIcs({ events: [{ ...ev, starts: '2026-12-25T10:00:00', tzid: 'A\r\nB' }] }), /Invalid tzid/);
  assert.throws(() => generateIcs({ events: [{ ...ev, starts: '2026-12-25T10:00:00Z', attendees: [{ email: 'a@b.c', name: 'x"y' }] }] }), /double quotes/);
});

test('parseIcs keeps VEVENT properties when a VALARM follows and handles quoted params', () => {
  const ics = [
    'BEGIN:VCALENDAR',
    'BEGIN:VEVENT',
    'UID:u1',
    'SUMMARY:Real',
    'DESCRIPTION:Real description',
    'ATTENDEE;CN="Doe; John: Jr.";RSVP=TRUE:mailto:john@example.com',
    'BEGIN:VALARM',
    'ACTION:DISPLAY',
    'DESCRIPTION:Reminder text',
    'TRIGGER:-PT10M',
    'END:VALARM',
    'END:VEVENT',
    'END:VCALENDAR',
    '',
  ].join('\r\n');
  const [ev] = parseIcs(ics);
  assert.equal(ev.description, 'Real description');
  assert.equal(ev.attendees[0].name, 'Doe; John: Jr.');
  assert.equal(ev.attendees[0].email, 'john@example.com');
  assert.equal(ev.attendees[0].rsvp, true);
  assert.deepEqual(ev.alarms, [{ action: 'DISPLAY', trigger: '-PT10M', description: 'Reminder text' }]);
});
