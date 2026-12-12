import assert from 'node:assert/strict';
import test from 'node:test';
import { diffChars, diffLines, diffStats, diffWords, unifiedDiff } from './index.js';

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
