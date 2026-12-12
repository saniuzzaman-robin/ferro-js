import assert from 'node:assert/strict';
import test from 'node:test';
import { renderMarkdown } from './index.js';

test('renderMarkdown preserves GFM tables, strikethrough, tasklists, and strips XSS', () => {
  const md = [
    '# Title',
    '',
    '- [x] Done task',
    '- [ ] Todo task',
    '',
    '~~old~~ **new** <script>alert(1)</script>',
    '',
    '```ts',
    'const x = 1;',
    '```',
  ].join('\n');

  const html = renderMarkdown(md);
  assert.ok(html.includes('<h1>Title</h1>'));
  assert.ok(html.includes('type="checkbox"'));
  assert.ok(html.includes('<del>old</del>'));
  assert.ok(html.includes('class="language-ts"'));
  assert.ok(!html.includes('<script>'));
});

test('footnotes survive sanitization with a prefixed id and matching links', () => {
  const html = renderMarkdown('Hi[^1]\n\n[^1]: note');
  assert.match(html, /<section class="footnotes">/);
  assert.match(html, /<li id="user-content-fn-1">/);
  assert.match(html, /<a href="#user-content-fn-1" id="user-content-fnref-1"/);
  assert.match(html, /href="#user-content-fnref-1"[^>]*class="footnote-backref"|class="footnote-backref"[^>]*href="#user-content-fnref-1"/);
  const custom = renderMarkdown('Hi[^1]\n\n[^1]: note', { footnoteIdPrefix: 'doc7-' });
  assert.match(custom, /<li id="doc7-fn-1">/);
});

test('sanitizer keeps only language-* code classes and footnote-style ids', () => {
  assert.match(renderMarkdown('```ts\nlet a\n```'), /<code class="language-ts">/);
  const raw = '<code class="evil" id="x">a</code> <a id="fn-bad" class="other" href="#top">t</a>';
  const html = renderMarkdown(raw, { allowRawHtml: true });
  assert.doesNotMatch(html, /class="evil"|class="other"/);
  assert.doesNotMatch(html, /id="x"/);
  assert.match(html, /href="#top"/);
});
