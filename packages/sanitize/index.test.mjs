import assert from 'node:assert/strict';
import test from 'node:test';
import { HtmlSanitizer, sanitizeHtml } from './index.js';

test('sanitizeHtml strips scripts and javascript: URLs', () => {
  const dirty = '<p>Hello <script>alert(1)</script><a href="javascript:evil()">bad</a><b>ok</b></p>';
  const clean = sanitizeHtml(dirty);
  assert.equal(clean, '<p>Hello <a rel="noopener noreferrer">bad</a><b>ok</b></p>');
});

test('sanitizeHtml respects custom allowedTags and allowedAttributes', () => {
  const clean = sanitizeHtml('<div data-x="1"><p>hi</p><a href="https://example.com" onclick="evil()">go</a></div>', {
    allowedTags: ['a'],
    allowedAttributes: { a: ['href'] },
    linkRel: 'nofollow',
  });
  assert.equal(clean, 'hi<a href="https://example.com" rel="nofollow">go</a>');
});

test('HtmlSanitizer reusable instance cleans repeatedly with addTags and genericAttributes', () => {
  const sanitizer = new HtmlSanitizer({ allowedTags: ['b'], genericAttributes: ['class'] });
  assert.equal(sanitizer.clean('<b class="hi" onclick="x()">one</b><script>x</script>'), '<b class="hi">one</b>');
  assert.equal(sanitizer.clean('<i>two</i><b>three</b>'), 'two<b>three</b>');
});
