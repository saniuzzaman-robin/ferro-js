import assert from 'node:assert/strict';
import test from 'node:test';
import { listZip, unzipFiles, zipFiles } from './index.js';

test('zipFiles, listZip, and unzipFiles round-trip cleanly', () => {
  const archive = zipFiles([
    { name: 'docs/hello.txt', data: Buffer.from('Hello Rust!') },
    { name: 'data.json', data: Buffer.from('{"ok":true}') },
  ]);

  const listing = listZip(archive);
  assert.equal(listing.length, 2);
  assert.equal(listing[0].name, 'docs/hello.txt');
  assert.equal(listing[0].uncompressedSize, 11);

  const extracted = unzipFiles(archive);
  assert.equal(extracted.length, 2);
  assert.equal(extracted[0].data.toString('utf8'), 'Hello Rust!');
  assert.equal(extracted[1].data.toString('utf8'), '{"ok":true}');
});

test('zipFiles blocks Zip Slip path traversal', () => {
  assert.throws(
    () => zipFiles([{ name: '../etc/passwd', data: Buffer.from('x') }]),
    /Zip Slip blocked/,
  );
});

test('unzipFiles enforces maxTotalBytes Zip Bomb limit', () => {
  const big = Buffer.alloc(10_000, 'a');
  const archive = zipFiles([{ name: 'big.txt', data: big }]);
  assert.throws(() => unzipFiles(archive, { maxTotalBytes: 1024 }), /maxTotalBytes/);
});
