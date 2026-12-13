import assert from 'node:assert/strict';
import test from 'node:test';
import { getSheetNames, readXlsx, readXlsxAsync, readXlsxSheet, writeXlsx, writeXlsxAsync } from './index.js';

test('writeXlsx (with boldHeader/freezeHeader/autoFit) and readXlsx round-trip', () => {
  const buf = writeXlsx(
    [
      {
        name: 'Users',
        rows: [
          ['Name', 'Age', 'Active'],
          ['Alice', 30, true],
          ['Bob', 25.5, false],
        ],
      },
      {
        name: 'Summary',
        rows: [['Total', 2]],
      },
    ],
    { boldHeader: true, freezeHeader: true, autoFit: true },
  );

  assert.deepEqual(getSheetNames(buf), ['Users', 'Summary']);
  assert.deepEqual(readXlsxSheet(buf, 'Summary').rows, [['Total', 2]]);
  assert.deepEqual(readXlsx(buf)[0].rows, [
    ['Name', 'Age', 'Active'],
    ['Alice', 30, true],
    ['Bob', 25.5, false],
  ]);
});

test('readXlsx rejects invalid buffers cleanly', () => {
  assert.throws(() => readXlsx(Buffer.from('not an xlsx')), /Failed to open xlsx/);
});

test('writeXlsx rejects cyclic cells instead of crashing and converts BigInt/Date cells', () => {
  const cyclic = {};
  cyclic.self = cyclic;
  assert.throws(() => writeXlsx([{ name: 'S', rows: [[cyclic]] }]), /Cyclic reference/);

  const buf = writeXlsx([{ name: 'S', rows: [[12345678901n, new Date(0), 5000000001]] }]);
  const [sheet] = readXlsx(buf);
  assert.deepEqual(sheet.rows, [[12345678901, '1970-01-01T00:00:00', 5000000001]]);
});

test('writeXlsx writes real date cells for Date values and keeps date-like strings as text', () => {
  const when = new Date(Date.UTC(2026, 11, 25, 10, 30, 15));
  const buf = writeXlsx([{ name: 'S', rows: [[when, new Date(Date.UTC(2026, 11, 25)), '2026-12-25T10:30:15Z']] }]);
  const [sheet] = readXlsx(buf);
  assert.deepEqual(sheet.rows, [['2026-12-25T10:30:15', '2026-12-25T00:00:00', '2026-12-25T10:30:15Z']]);
  const [raw] = readXlsx(buf, { rawDates: true });
  assert.equal(typeof raw.rows[0][0], 'number');
  assert.equal(typeof raw.rows[0][2], 'string');
});

test('readXlsx keeps the sheet origin by padding leading empty rows and columns', () => {
  const buf = writeXlsx([{ name: 'S', rows: [[], [], [null, null, 'C3', 'D3']] }]);
  const [sheet] = readXlsx(buf);
  assert.deepEqual(sheet.rows, [[], [], [null, null, 'C3', 'D3']]);
});

test('readXlsx enforces maxCells', () => {
  const rows = Array.from({ length: 20 }, (_, r) => Array.from({ length: 10 }, (_, c) => r * 10 + c));
  const buf = writeXlsx([{ name: 'S', rows }]);
  assert.throws(() => readXlsx(buf, { maxCells: 100 }), /maxCells/);
  assert.throws(() => readXlsxSheet(buf, 'S', { maxCells: 100 }), /maxCells/);
  assert.equal(readXlsx(buf, { maxCells: 200 })[0].rows.length, 20);
});

test('readXlsxAsync / writeXlsxAsync match the sync versions and reject on bad input', async () => {
  const sheets = [{ name: 'S', rows: [['a', 1, true, new Date(Date.UTC(2026, 11, 25))], [null, 2.5]] }];
  const asyncBuf = await writeXlsxAsync(sheets, { boldHeader: true });
  assert.ok(Buffer.isBuffer(asyncBuf));
  assert.deepEqual(await readXlsxAsync(asyncBuf), readXlsx(asyncBuf));
  await assert.rejects(readXlsxAsync(Buffer.from('nope')), /Failed to open xlsx/);
  await assert.rejects(writeXlsxAsync([{ name: 'x'.repeat(40), rows: [] }]), /Invalid sheet name/);
});

test('multi-sheet workbooks keep sheet order, names and mixed cell types', () => {
  const sheets = [
    { name: 'First', rows: [['text', 1, 2.5, true, null]] },
    { name: 'Empty', rows: [] },
    { name: 'Third', rows: [['ünï ✓'], ['b']] },
  ];
  const buf = writeXlsx(sheets);
  assert.deepEqual(getSheetNames(buf), ['First', 'Empty', 'Third']);
  const read = readXlsx(buf);
  assert.deepEqual(read.map((s) => s.name), ['First', 'Empty', 'Third']);
  assert.deepEqual(read[0].rows[0].slice(0, 4), ['text', 1, 2.5, true]);
  assert.deepEqual(read[1].rows, []);
  assert.deepEqual(read[2].rows, [['ünï ✓'], ['b']]);
});

test('readXlsxSheet rejects an unknown sheet and writeXlsx rejects invalid sheet names', () => {
  const buf = writeXlsx([{ name: 'Only', rows: [['x']] }]);
  assert.deepEqual(readXlsxSheet(buf, 'Only').rows, [['x']]);
  assert.throws(() => readXlsxSheet(buf, 'Missing'), /./);
  assert.throws(() => writeXlsx([{ name: 'a'.repeat(32), rows: [] }]), /./);
  assert.throws(() => writeXlsx([{ name: 'bad/name', rows: [] }]), /./);
});
