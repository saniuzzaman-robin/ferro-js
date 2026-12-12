import assert from 'node:assert/strict';
import test from 'node:test';
import { FuzzyIndex, fuzzySearch } from './index.js';

test('fuzzySearch ranks best matches first and respects limit', () => {
  const items = ['alpha-service', 'cou-alumni-api', 'changeloom-db', 'alumni-directory'];
  const results = fuzzySearch('alumni', items, { limit: 2 });

  assert.equal(results.length, 2);
  assert.ok(results.every((r) => r.value.includes('alumni')));
  assert.ok(results[0].score >= results[1].score);
});

test('FuzzyIndex supports repeated searches over pre-indexed corpus', () => {
  const index = new FuzzyIndex(['Rust', 'TypeScript', 'JavaScript', 'Python']);
  assert.equal(index.length, 4);

  const hits = index.search('script', { limit: 2 });
  assert.equal(hits.length, 2);
  assert.deepEqual(
    hits.map((h) => h.value).sort(),
    ['JavaScript', 'TypeScript'],
  );

  assert.deepEqual(index.search(''), []);
});
