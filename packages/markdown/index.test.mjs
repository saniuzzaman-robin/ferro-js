import assert from 'node:assert/strict';
import test from 'node:test';
import { renderMarkdown } from './index.js';

test('renderMarkdown supports GFM tables, strikethrough, and sanitizes XSS by default', () => {
  const md = [
    '# Title',
    '',
    '~~old~~ **new** <script>alert(1)</script>',
    '',
    '| A | B |',
    '| - | - |',
    '| 1 | 2 |',
  ].join('\n');

  const html = renderMarkdown(md);
  assert.ok(html.includes('<h1>Title</h1>'));
  assert.ok(html.includes('<del>old</del>'));
  assert.ok(html.includes('<strong>new</strong>'));
  assert.ok(html.includes('<table>'));
  assert.ok(!html.includes('<script>'));
});

test('renderMarkdown sanitizes raw HTML even when allowRawHtml is true', () => {
  const html = renderMarkdown('<div onclick="evil()"><b>safe</b><script>bad()</script></div>', {
    allowRawHtml: true,
    sanitize: true,
  });
  assert.ok(html.includes('<b>safe</b>'));
  assert.ok(!html.includes('onclick'));
  assert.ok(!html.includes('<script>'));
});
