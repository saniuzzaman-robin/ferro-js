import assert from 'node:assert/strict';
import test from 'node:test';
import { fuzzySearch } from './index.js';

test('fuzzySearch ranks best matches first and respects limit', () => {
  const items = ['alpha-service', 'cou-alumni-api', 'changeloom-db', 'alumni-directory'];
  const results = fuzzySearch('alumni', items, 2);

  assert.equal(results.length, 2);
  assert.ok(results.every((r) => r.value.includes('alumni')));
  assert.ok(results[0].score >= results[1].score);
});
