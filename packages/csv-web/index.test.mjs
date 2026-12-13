import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { initSync, parseCsv, stringifyCsv } from './pkg/ferro_js_csv_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_csv_web_bg.wasm', import.meta.url)) });

test('parseCsv handles UTF-8 BOM, headers, and custom delimiters', () => {
  const rows = parseCsv('\ufeffname,city\nAda,"Dhaka, BD"\nBob,London');
  assert.equal(rows.length, 2);
  assert.equal(rows[0].get('name'), 'Ada');
  assert.equal(rows[0].get('city'), 'Dhaka, BD');

  const raw = parseCsv('a;b\n1;2', { delimiter: ';', hasHeaders: false });
  assert.deepEqual(raw, [
    ['a', 'b'],
    ['1', '2'],
  ]);
});

test('stringifyCsv supports headers, BOM, and CRLF', () => {
  const out = stringifyCsv([['Ada', 'Dhaka, BD']], {
    headers: ['name', 'city'],
    bom: true,
    crlf: true,
  });
  assert.equal(out, '\ufeffname,city\r\nAda,"Dhaka, BD"\r\n');
});

test('parseCsv rejects invalid multi-byte delimiter', () => {
  assert.throws(() => parseCsv('a,b', { delimiter: '::' }), /single ASCII byte/);
});
