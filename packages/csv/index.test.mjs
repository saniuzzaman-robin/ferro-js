import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCsv, parseCsvRecords, stringifyCsv } from './index.js';

test('parseCsv strips leading UTF-8 BOM and stringifyCsv supports BOM, CRLF, and formulaSafe', () => {
  const csv = stringifyCsv(
    [
      ['name', 'formula'],
      ['Alice', '=SUM(A1:A5)'],
      ['Bob', 'normal'],
    ],
    { bom: true, formulaSafe: true, lineEnding: 'crlf' },
  );

  assert.ok(csv.startsWith('\uFEFF'));
  assert.ok(csv.includes("\r\nAlice,'=SUM(A1:A5)\r\n"));

  const records = parseCsvRecords(csv);
  assert.deepEqual(records, [
    { name: 'Alice', formula: "'=SUM(A1:A5)" },
    { name: 'Bob', formula: 'normal' },
  ]);
});

test('parseCsv rejects invalid multi-byte delimiter cleanly', () => {
  assert.throws(() => parseCsv('a,b', { delimiter: '🔥' }), /single ASCII character/);
});
