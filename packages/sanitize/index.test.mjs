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

test('allowing rel while linkRel is active throws instead of aborting the process', () => {
  const msg = /'rel' cannot be an allowed attribute while linkRel is active/;
  assert.throws(() => sanitizeHtml('<a rel="x">x</a>', { allowedAttributes: { a: ['href', 'rel'] } }), msg);
  assert.throws(() => sanitizeHtml('<a rel="x">x</a>', { genericAttributes: ['rel'] }), msg);
  assert.throws(() => new HtmlSanitizer({ allowedAttributes: { a: ['rel'] }, linkRel: 'nofollow' }), msg);
  // linkRel: '' turns link_rel off, so author rel values may be allowed.
  assert.equal(
    sanitizeHtml('<a href="https://x.dev" rel="me">x</a>', { allowedAttributes: { a: ['href', 'rel'] }, linkRel: '' }),
    '<a href="https://x.dev" rel="me">x</a>',
  );
});

test('explicitly allowing style/script tags does not abort the process', () => {
  assert.equal(sanitizeHtml('<style>p{color:red}</style><p>x</p>', { addTags: ['style'] }), '<style>p{color:red}</style><p>x</p>');
  assert.equal(sanitizeHtml('<style>p{}</style>', { allowedTags: ['style'] }), '<style>p{}</style>');
  assert.equal(new HtmlSanitizer({ allowedAttributes: { style: ['media'] } }).clean('<b>ok</b>'), '<b>ok</b>');
  // Default config still drops script content entirely.
  assert.equal(sanitizeHtml('<script>alert(1)</script>ok'), 'ok');
});
