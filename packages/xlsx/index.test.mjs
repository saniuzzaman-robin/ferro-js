import assert from 'node:assert/strict';
import test from 'node:test';
import { getSheetNames, readXlsx, readXlsxSheet, writeXlsx } from './index.js';

test('writeXlsx, getSheetNames, readXlsxSheet, and readXlsx round-trip', () => {
  const buf = writeXlsx([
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
  ]);

  assert.ok(Buffer.isBuffer(buf));
  assert.deepEqual(getSheetNames(buf), ['Users', 'Summary']);

  const summary = readXlsxSheet(buf, 'Summary');
  assert.equal(summary.name, 'Summary');
  assert.deepEqual(summary.rows, [['Total', 2]]);

  const sheets = readXlsx(buf);
  assert.equal(sheets.length, 2);
  assert.deepEqual(sheets[0].rows, [
    ['Name', 'Age', 'Active'],
    ['Alice', 30, true],
    ['Bob', 25.5, false],
  ]);
});

test('readXlsx rejects invalid buffers cleanly', () => {
  assert.throws(() => readXlsx(Buffer.from('not an xlsx')), /Failed to open xlsx/);
});
