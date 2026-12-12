import assert from 'node:assert/strict';
import test from 'node:test';
import { getSheetNames, readXlsx, readXlsxSheet, writeXlsx } from './index.js';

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
  assert.deepEqual(sheet.rows, [[12345678901, '1970-01-01T00:00:00.000Z', 5000000001]]);
});
