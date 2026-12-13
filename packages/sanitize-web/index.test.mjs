import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { initSync, sanitizeHtml } from './pkg/ferro_js_sanitize_web.js';

initSync({
  module: readFileSync(new URL('./pkg/ferro_js_sanitize_web_bg.wasm', import.meta.url)),
});

test('sanitizeHtml strips scripts and event handlers', () => {
  const clean = sanitizeHtml('<p onclick="evil()">Safe<script>alert(1)</script></p>');
  assert.equal(clean, '<p>Safe</p>');
});

test('sanitizeHtml respects custom allowedTags and allowedAttributes', () => {
  const clean = sanitizeHtml('<a href="https://example.com" title="ok" target="_blank"><b>Hi</b></a>', {
    allowedTags: ['a'],
    allowedAttributes: { a: ['href'] },
    genericAttributes: [],
  });
  assert.match(clean, /^<a href="https:\/\/example\.com"/);
  assert.ok(!clean.includes('<b>'));
  assert.ok(!clean.includes('title='));
  assert.ok(!clean.includes('target='));
});
