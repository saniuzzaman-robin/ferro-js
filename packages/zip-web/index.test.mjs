import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { initSync, unzipFiles, zipFiles } from './pkg/ferro_js_zip_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_zip_web_bg.wasm', import.meta.url)) });

test('zipFiles and unzipFiles round-trip cleanly', () => {
  const payload = Array.from(new TextEncoder().encode('hello ferro-web'));
  const archive = zipFiles([{ name: 'dir/hello.txt', data: payload }], 6);
  assert.ok(archive instanceof Uint8Array && archive.length > 0);

  const files = unzipFiles(archive);
  assert.equal(files.length, 1);
  assert.equal(files[0].name, 'dir/hello.txt');
  assert.equal(new TextDecoder().decode(new Uint8Array(files[0].data)), 'hello ferro-web');
});

test('zipFiles blocks Zip Slip paths and unzipFiles enforces maxTotalBytes', () => {
  assert.throws(() => zipFiles([{ name: '../evil.txt', data: [1] }]), /Unsafe zip entry path/);
  const archive = zipFiles([{ name: 'big.txt', data: Array(200).fill(65) }]);
  assert.throws(() => unzipFiles(archive, { maxTotalBytes: 50 }), /maxTotalBytes/);
});
