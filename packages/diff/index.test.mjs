import assert from 'node:assert/strict';
import test from 'node:test';
import { diffChars, diffLines, diffWords, unifiedDiff } from './index.js';

test('diffLines, diffWords, diffChars, and unifiedDiff compute accurate changes', () => {
  const lines = diffLines('a\nb\nc\n', 'a\nx\nc\n', { algorithm: 'patience' });
  assert.deepEqual(lines, [
    { tag: 'equal', value: 'a\n' },
    { tag: 'delete', value: 'b\n' },
    { tag: 'insert', value: 'x\n' },
    { tag: 'equal', value: 'c\n' },
  ]);

  const words = diffWords('hello world', 'hello rust');
  assert.ok(words.some((w) => w.tag === 'delete' && w.value === 'world'));
  assert.ok(words.some((w) => w.tag === 'insert' && w.value === 'rust'));

  const chars = diffChars('cat', 'cut');
  assert.ok(chars.some((c) => c.tag === 'delete' && c.value === 'a'));
  assert.ok(chars.some((c) => c.tag === 'insert' && c.value === 'u'));

  const patch = unifiedDiff('a\nb\n', 'a\nc\n', {
    oldHeader: 'old.txt',
    newHeader: 'new.txt',
  });
  assert.ok(patch.includes('--- old.txt'));
  assert.ok(patch.includes('+++ new.txt'));
  assert.ok(patch.includes('-b'));
  assert.ok(patch.includes('+c'));
});

test('diffLines rejects unknown algorithm', () => {
  assert.throws(() => diffLines('a', 'b', { algorithm: 'bogus' }), /Unknown diff algorithm/);
});
