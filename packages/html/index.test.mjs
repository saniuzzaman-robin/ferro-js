import assert from 'node:assert/strict';
import test from 'node:test';
import { extractMetadata, extractText, querySelectorAll, rewriteHtml } from './index.js';

const sampleHtml = `
<!doctype html>
<html>
  <head>
    <title>Ferro JS</title>
    <meta name="description" content="Fast Rust libs for Node">
    <meta property="og:title" content="Ferro JS OG">
    <meta name="twitter:card" content="summary_large_image">
    <link rel="canonical" href="https://example.com/ferro">
  </head>
  <body>
    <h1>Hello</h1>
    <a class="nav" href="/docs">Docs</a>
    <script>bad()</script>
  </body>
</html>
`;

test('querySelectorAll and extractText parse HTML with CSS selectors', () => {
  const links = querySelectorAll(sampleHtml, 'a.nav');
  assert.equal(links.length, 1);
  assert.equal(links[0].tag, 'a');
  assert.equal(links[0].text, 'Docs');
  assert.equal(links[0].attrs.href, '/docs');
  assert.equal(extractText(sampleHtml, 'h1'), 'Hello');
  assert.equal(extractText('<p>Hello</p><p>World</p>', undefined, true), 'Hello World');
});

test('extractMetadata pulls title, description, canonical, og, and twitter tags', () => {
  const meta = extractMetadata(sampleHtml);
  assert.equal(meta.title, 'Ferro JS');
  assert.equal(meta.description, 'Fast Rust libs for Node');
  assert.equal(meta.canonical, 'https://example.com/ferro');
  assert.equal(meta.og.title, 'Ferro JS OG');
  assert.equal(meta.twitter.card, 'summary_large_image');
});

test('rewriteHtml removes elements and updates attributes safely', () => {
  const out = rewriteHtml(sampleHtml, [
    { selector: 'script', remove: true },
    { selector: 'a.nav', setAttrs: { rel: 'noopener' }, setInnerText: 'Read Docs' },
  ]);
  assert.ok(!out.includes('<script>'));
  assert.ok(out.includes('rel="noopener"'));
  assert.ok(out.includes('Read Docs'));
});

test('rewriteHtml rejects invalid CSS selector without panicking', () => {
  assert.throws(() => rewriteHtml('<div></div>', [{ selector: 'div[[[' }]), /Invalid CSS selector/);
});
