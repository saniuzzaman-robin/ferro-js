import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { FuzzyIndex, fuzzySearch, initSync } from './pkg/ferro_js_fuzzy_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_fuzzy_web_bg.wasm', import.meta.url)) });

test('fuzzySearch ranks best matches first and returns highlight indices', () => {
  const hits = fuzzySearch('cou', ['Bangladesh', 'Comilla University (CoU)', 'Country'], 2);
  assert.equal(hits.length, 2);
  assert.ok(hits[0].score >= hits[1].score);
  assert.ok(Array.isArray(hits[0].indices) && hits[0].indices.length >= 3);
});

test('FuzzyIndex supports repeated queries over a persistent corpus', () => {
  const index = new FuzzyIndex(['React', 'Rust', 'Ruby', 'TypeScript']);
  assert.equal(index.len, 4);
  const hits = index.search('rst', 2);
  assert.equal(hits[0].item, 'Rust');
  index.free();
});
