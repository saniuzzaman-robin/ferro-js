import assert from 'node:assert/strict';
import test from 'node:test';
import { listZip, unzipFiles, unzipFilesAsync, zipFiles, zipFilesAsync } from './index.js';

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

test('zipFiles rejects ":", Windows reserved names and trailing dots/spaces', () => {
  for (const name of ['a:b.txt', 'C:/x', 'file.txt:stream', 'CON', 'nul.txt', 'dir/aux.log', 'Com1', 'LPT9.tar.gz', 'trail.', 'dir/trail ']) {
    assert.throws(() => zipFiles([{ name, data: Buffer.from('x') }]), /Unsafe archive entry path/, name);
  }
  // Names that merely contain reserved words are fine.
  zipFiles([{ name: 'console.txt', data: Buffer.from('x') }, { name: 'dir/./ok.txt', data: Buffer.from('x') }]);
});

test('mtime and unix mode round-trip through zipFiles, listZip and unzipFiles', () => {
  const buf = zipFiles([
    { name: 'a.sh', data: Buffer.from('echo'), mtime: '2026-12-25T10:30:44', mode: 0o755 },
    { name: 'b.txt', data: Buffer.from('b') },
  ]);
  const info = listZip(buf);
  assert.equal(info[0].mtime, '2026-12-25T10:30:44');
  assert.equal(info[0].mode & 0o777, 0o755);
  const [a, b] = unzipFiles(buf);
  assert.equal(a.mtime, '2026-12-25T10:30:44');
  assert.equal(a.mode & 0o777, 0o755);
  assert.equal(typeof b.name, 'string');
  assert.throws(() => zipFiles([{ name: 'x', data: Buffer.from('x'), mtime: '1970-01-01T00:00:00' }]), /Invalid mtime/);
  assert.throws(() => zipFiles([{ name: 'x', data: Buffer.from('x'), mtime: 'yesterday' }]), /Invalid mtime/);
});

test('unzipFiles reads bzip2-compressed entries', () => {
  const buf = Buffer.from('UEsDBC4AAAAMAOoQjV1RL5pJPQAAAHgAAAAJAAAAaGVsbG8udHh0QlpoOTFBWSZTWeiCaq0AAB2ZgEAAEAASZMAQIAAgpVGjJ6hADDidp8mk2nSYnEwmJifi7kinChIdEE1VoFBLAQIuAy4AAAAMAOoQjV1RL5pJPQAAAHgAAAAJAAAAAAAAAAAAAACAAQAAAABoZWxsby50eHRQSwUGAAAAAAEAAQA3AAAAZAAAAAAA', 'base64');
  const [entry] = unzipFiles(buf);
  assert.equal(entry.name, 'hello.txt');
  assert.equal(entry.data.toString(), 'hello bzip2 '.repeat(10));
});

test('zipFilesAsync / unzipFilesAsync round-trip and reject unsafe input', async () => {
  const buf = await zipFilesAsync([{ name: 'a/b.txt', data: Buffer.from('hello') }]);
  const [entry] = await unzipFilesAsync(buf);
  assert.equal(entry.name, 'a/b.txt');
  assert.equal(entry.data.toString(), 'hello');
  assert.deepEqual(await unzipFilesAsync(buf), unzipFiles(buf));
  await assert.rejects(zipFilesAsync([{ name: '../x', data: Buffer.from('x') }]), /Zip Slip blocked/);
  await assert.rejects(unzipFilesAsync(Buffer.from('nope')), /Invalid zip archive/);
});

test('an empty archive round-trips and maxFiles is enforced', () => {
  assert.deepEqual(unzipFiles(zipFiles([])), []);
  const many = zipFiles([1, 2, 3].map((i) => ({ name: `f${i}.txt`, data: Buffer.from(String(i)) })));
  assert.equal(unzipFiles(many, { maxFiles: 3 }).length, 3);
  assert.throws(() => unzipFiles(many, { maxFiles: 2 }), /./);
});

test('corrupted and truncated archives are rejected cleanly', () => {
  const good = zipFiles([{ name: 'a.txt', data: Buffer.from('hello world'.repeat(50)) }]);
  assert.throws(() => unzipFiles(Buffer.from('definitely not a zip')), /./);
  assert.throws(() => listZip(good.subarray(0, good.length - 10)), /./);
  const flipped = Buffer.from(good);
  flipped[40] ^= 0xff; // inside the compressed data
  assert.throws(() => unzipFiles(flipped), /./);
});

test('stored (level 0) and compressed entries both round-trip; empty files and unicode names work', () => {
  const entries = [
    { name: 'empty.txt', data: Buffer.alloc(0) },
    { name: 'ünï/✓.txt', data: Buffer.from('payload') },
  ];
  for (const level of [0, 9]) {
    const out = unzipFiles(zipFiles(entries, { level }));
    assert.deepEqual(out.map((e) => [e.name, e.data.toString()]), [['empty.txt', ''], ['ünï/✓.txt', 'payload']]);
  }
});
