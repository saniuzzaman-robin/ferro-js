import assert from 'node:assert/strict';
import test from 'node:test';
import { readXlsx, writeXlsx } from './index.js';

test('writeXlsx and readXlsx round-trip sheets and values', () => {
  const buf = writeXlsx([
    {
      name: 'Users',
      rows: [
        ['Name', 'Age', 'Active'],
        ['Alice', 30, true],
        ['Bob', 25.5, false],
      ],
    },
  ]);

  assert.ok(Buffer.isBuffer(buf));
  assert.ok(buf.length > 0);

  const sheets = readXlsx(buf);
  assert.equal(sheets.length, 1);
  assert.equal(sheets[0].name, 'Users');
  assert.deepEqual(sheets[0].rows, [
    ['Name', 'Age', 'Active'],
    ['Alice', 30, true],
    ['Bob', 25.5, false],
  ]);
});
