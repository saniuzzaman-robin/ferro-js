import assert from 'node:assert/strict';
import test from 'node:test';
import { diffChars, diffCharsAsync, diffLines, diffLinesAsync, diffStats, diffStatsAsync, diffWords, diffWordsAsync, unifiedDiff, unifiedDiffAsync } from './index.js';

test('diffLines, diffWords, diffChars, diffStats, and unifiedDiff compute accurate changes', () => {
  const lines = diffLines('a\nb\nc\n', 'a\nx\nc\n', { algorithm: 'patience' });
  assert.equal(lines.length, 4);

  const stats = diffStats('a\nb\nc\n', 'a\nx\nc\n');
  assert.equal(stats.insertions, 1);
  assert.equal(stats.deletions, 1);
  assert.equal(stats.equal, 2);
  assert.ok(stats.similarity > 0.5 && stats.similarity < 1);

  assert.ok(diffWords('hello world', 'hello rust').some((w) => w.tag === 'insert'));
  assert.ok(diffChars('cat', 'cut').some((c) => c.tag === 'insert'));
  assert.ok(unifiedDiff('a\nb\n', 'a\nc\n').includes('+c'));
});

test('lcs refuses inputs whose O(N*M) table would exhaust memory', () => {
  const a = Array.from({ length: 50_000 }, (_, i) => `a${i}`).join('\n');
  const b = Array.from({ length: 50_000 }, (_, i) => `b${i}`).join('\n');
  assert.throws(() => diffLines(a, b, { algorithm: 'lcs' }), /exceeds the 25000000-cell limit/);
  assert.throws(() => unifiedDiff(a, b, { algorithm: 'lcs' }), /cell limit/);
  // Large but mostly identical inputs are fine: the shared prefix/suffix is not tabled.
  const big = Array.from({ length: 50_000 }, (_, i) => `line ${i}`).join('\n');
  const changed = big.replace('line 25000\n', 'line X\n');
  const stats = diffStats(big, changed, { algorithm: 'lcs' });
  assert.equal(stats.insertions, 1);
  assert.equal(stats.deletions, 1);
  // myers handles the large dissimilar case.
  assert.ok(diffLines(a, b).length > 0);
});

test('timeoutMs still yields a valid diff that reconstructs the new text', () => {
  const a = Array.from({ length: 20_000 }, (_, i) => `${i % 7} ${i}`).join('\n');
  const b = Array.from({ length: 20_000 }, (_, i) => `${i % 5} ${i}`).join('\n');
  const chunks = diffLines(a, b, { timeoutMs: 1 });
  const rebuilt = chunks.filter((c) => c.tag !== 'delete').map((c) => c.value).join('');
  assert.equal(rebuilt, b);
});

test('diff*Async functions match the sync versions and reject on errors', async () => {
  const a = 'one\ntwo\nthree\n';
  const b = 'one\n2\nthree\nfour\n';
  assert.deepEqual(await diffLinesAsync(a, b), diffLines(a, b));
  assert.deepEqual(await diffWordsAsync(a, b), diffWords(a, b));
  assert.deepEqual(await diffCharsAsync(a, b), diffChars(a, b));
  assert.deepEqual(await diffStatsAsync(a, b), diffStats(a, b));
  assert.equal(await unifiedDiffAsync(a, b), unifiedDiff(a, b));
  await assert.rejects(diffLinesAsync(a, b, { algorithm: 'nope' }), /algorithm/i);
});
