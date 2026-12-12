import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCsv, parseCsvAsync, parseCsvRecords, parseCsvRecordsAsync, stringifyCsv } from './index.js';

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

test('parseCsvRecords keeps column order', () => {
  const header = Array.from({ length: 40 }, (_, i) => `col${i}`);
  const [rec] = parseCsvRecords(`${header.join(',')}\n${header.map((_, i) => i).join(',')}`);
  assert.deepEqual(Object.keys(rec), header);
});

test('parseCsvRecords errors on duplicate headers unless duplicateHeaders is "rename"', () => {
  const csv = 'id,name,name,name_2\n1,a,b,c';
  assert.throws(() => parseCsvRecords(csv), /Duplicate CSV header 'name' at column 3/);
  assert.deepEqual(parseCsvRecords(csv, { duplicateHeaders: 'rename' }), [
    { id: '1', name: 'a', name_2: 'b', name_2_2: 'c' },
  ]);
  assert.throws(() => parseCsvRecords(csv, { duplicateHeaders: 'nope' }), /Invalid duplicateHeaders/);
});

test('parseCsvAsync / parseCsvRecordsAsync match the sync versions and reject on errors', async () => {
  const csv = 'id,name\n1,a\n2,b';
  assert.deepEqual(await parseCsvAsync(csv), parseCsv(csv));
  assert.deepEqual(await parseCsvRecordsAsync(Buffer.from(csv)), parseCsvRecords(csv));
  await assert.rejects(parseCsvRecordsAsync('x,x\n1,2'), /Duplicate CSV header/);
  await assert.rejects(parseCsvAsync('a,b', { delimiter: 'ab' }), /single ASCII/);
});
