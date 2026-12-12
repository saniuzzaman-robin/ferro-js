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
