import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCsv, parseCsvRecords, stringifyCsv } from './index.js';

test('parseCsv and stringifyCsv round-trip quoted fields and newlines', () => {
  const rows = [
    ['name', 'bio', 'city'],
    ['Alice', 'Likes "Rust", JS', 'Dhaka'],
    ['Bob', 'Line1\nLine2', 'London'],
  ];

  const csv = stringifyCsv(rows);
  assert.deepEqual(parseCsv(csv), rows);
  assert.deepEqual(parseCsv(Buffer.from(csv)), rows);
});

test('parseCsvRecords maps rows using header names and custom delimiter', () => {
  const records = parseCsvRecords('name;age\n Alice ; 30 \nBob;25\n', {
    delimiter: ';',
    trim: true,
  });
  assert.deepEqual(records, [
    { name: 'Alice', age: '30' },
    { name: 'Bob', age: '25' },
  ]);
});

test('parseCsv rejects invalid multi-byte delimiter cleanly', () => {
  assert.throws(() => parseCsv('a,b', { delimiter: '🔥' }), /single ASCII character/);
});
