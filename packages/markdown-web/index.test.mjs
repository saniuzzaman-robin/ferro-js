import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { initSync, renderMarkdown } from './pkg/ferro_js_markdown_web.js';

initSync({
  module: readFileSync(new URL('./pkg/ferro_js_markdown_web_bg.wasm', import.meta.url)),
});

test('renderMarkdown renders GFM and sanitizes scripts by default', () => {
  const html = renderMarkdown('# Hi\n\n~~old~~ **new**\n\n<script>alert(1)</script>', {
    unsafeHtml: true,
  });
  assert.match(html, /<h1>Hi<\/h1>/);
  assert.match(html, /<del>old<\/del>/);
  assert.match(html, /<strong>new<\/strong>/);
  assert.ok(!html.includes('<script>'));
});
