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

  const extracted = unzipFiles(archive);
  assert.equal(extracted[0].data.toString('utf8'), 'Hello Rust!');
});

test('zipFiles blocks Unix and Windows backslash Zip Slip paths', () => {
  assert.throws(
    () => zipFiles([{ name: '../etc/passwd', data: Buffer.from('x') }]),
    /Zip Slip blocked/,
  );
  assert.throws(
    () => zipFiles([{ name: '..\\..\\Windows\\win.ini', data: Buffer.from('x') }]),
    /Zip Slip blocked/,
  );
  assert.throws(
    () => zipFiles([{ name: 'C:/secret.txt', data: Buffer.from('x') }]),
    /Zip Slip blocked/,
  );
});

test('unzipFiles enforces maxTotalBytes Zip Bomb limit', () => {
  const big = Buffer.alloc(10_000, 'a');
  const archive = zipFiles([{ name: 'big.txt', data: big }]);
  assert.throws(() => unzipFiles(archive, { maxTotalBytes: 1024 }), /maxTotalBytes/);
});
