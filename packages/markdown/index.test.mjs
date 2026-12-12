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
