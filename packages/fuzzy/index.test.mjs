import assert from 'node:assert/strict';
import test from 'node:test';
import { FuzzyIndex, fuzzySearch } from './index.js';

test('fuzzySearch ranks best matches first, respects limit, and returns indices', () => {
  const items = ['alpha-service', 'cou-alumni-api', 'changeloom-db', 'alumni-directory'];
  const results = fuzzySearch('alumni', items, { limit: 2, includeIndices: true });

  assert.equal(results.length, 2);
  assert.ok(results.every((r) => r.value.includes('alumni')));
  assert.ok(results[0].score >= results[1].score);
  assert.ok(Array.isArray(results[0].indices) && results[0].indices.length === 6);
});

test('FuzzyIndex supports top-K selection over pre-indexed corpus', () => {
  const index = new FuzzyIndex(['Rust', 'TypeScript', 'JavaScript', 'Python', 'CoffeeScript']);
  assert.equal(index.length, 5);

  const hits = index.search('script', { limit: 2, includeIndices: true });
  assert.equal(hits.length, 2);
  assert.ok(hits[0].score >= hits[1].score);
  assert.ok(Array.isArray(hits[0].indices));
});

test('indices are UTF-16 offsets that line up with String.slice for astral characters', () => {
  const value = '😀 alumni';
  const [m] = fuzzySearch('alm', [value], { includeIndices: true });
  assert.deepEqual(m.indices.map((i) => value[i]), ['a', 'l', 'm']);
  const idx = new FuzzyIndex([value]);
  assert.deepEqual(idx.search('alm', { includeIndices: true })[0].indices, m.indices);
});

test('literal disables pattern operators', () => {
  const items = ['^start', 'start', 'a!b', 'ab'];
  // As syntax, `^start` anchors to the beginning, so '^start' (with caret) does not match.
  assert.deepEqual(fuzzySearch('^start', items).map((r) => r.value), ['start']);
  assert.ok(fuzzySearch('^start', items, { literal: true }).some((r) => r.value === '^start'));
  assert.deepEqual(fuzzySearch('!b', items, { literal: true }).map((r) => r.value), ['a!b']);
});
