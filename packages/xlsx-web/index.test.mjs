import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { initSync, readXlsx, writeXlsx } from './pkg/ferro_js_xlsx_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_xlsx_web_bg.wasm', import.meta.url)) });

test('writeXlsx and readXlsx round-trip cleanly', () => {
  const bytes = writeXlsx([
    {
      name: 'Members',
      rows: [
        ['Name', 'Year', 'Active'],
        ['Ada', 2015, true],
      ],
      boldHeader: true,
      freezeHeader: true,
      autoFit: true,
    },
  ]);
  assert.ok(bytes instanceof Uint8Array && bytes.length > 100);

  const sheets = readXlsx(bytes);
  assert.equal(sheets.length, 1);
  assert.equal(sheets[0].name, 'Members');
  assert.deepEqual(sheets[0].rows, [
    ['Name', 'Year', 'Active'],
    ['Ada', 2015, true],
  ]);
});

test('readXlsx rejects invalid bytes cleanly', () => {
  assert.throws(() => readXlsx(new Uint8Array([1, 2, 3])), /Failed to open XLSX/);
});
