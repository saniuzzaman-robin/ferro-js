import assert from 'node:assert/strict';
import test from 'node:test';
import { sanitizeHtml } from './index.js';

test('sanitizeHtml strips scripts and dangerous attributes', () => {
  const dirty = '<p>Hello <script>alert(1)</script><a href="javascript:evil()">bad</a><b>ok</b></p>';
  const clean = sanitizeHtml(dirty);
  assert.equal(clean, '<p>Hello <a rel="noopener noreferrer">bad</a><b>ok</b></p>');
});

test('sanitizeHtml respects custom allowedTags', () => {
  const clean = sanitizeHtml('<div><p>hi</p><b>bold</b></div>', {
    allowedTags: ['b'],
  });
  assert.equal(clean, 'hi<b>bold</b>');
});
