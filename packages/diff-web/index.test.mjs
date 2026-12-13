import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  diffChars,
  diffLines,
  diffStats,
  diffWords,
  initSync,
  unifiedDiff,
} from './pkg/ferro_js_diff_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_diff_web_bg.wasm', import.meta.url)) });

test('diffLines, diffWords, diffChars, diffStats, and unifiedDiff', () => {
  const lines = diffLines('a\nb\n', 'a\nc\n');
  assert.deepEqual(lines, [
    { tag: 'equal', value: 'a\n' },
    { tag: 'delete', value: 'b\n' },
    { tag: 'insert', value: 'c\n' },
  ]);

  const words = diffWords('hello world', 'hello rust');
  assert.ok(words.some((w) => w.tag === 'insert' && w.value === 'rust'));

  const chars = diffChars('ab', 'ac');
  assert.equal(chars.length, 3);

  const stats = diffStats('a\nb\n', 'a\nc\n');
  assert.equal(stats.insertions, 1);
  assert.equal(stats.deletions, 1);
  assert.equal(stats.equal, 1);
  assert.ok(stats.similarity > 0 && stats.similarity < 1);

  const patch = unifiedDiff('a\nb\n', 'a\nc\n', 'a.txt', 'b.txt', 2);
  assert.match(patch, /--- a\.txt/);
  assert.match(patch, /\+\+\+ b\.txt/);
  assert.match(patch, /-b/);
  assert.match(patch, /\+c/);
});
