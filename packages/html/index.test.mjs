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

test('extractText skips script/style/noscript/template and separates block elements', () => {
  const html = `<html><head><style>.a{color:red}</style><script>var x = 1;</script></head><body>
    <h1>Title</h1><p>First</p><div>Second</div><ul><li>One</li><li>Two</li></ul>
    <table><tr><td>A</td><td>B</td></tr></table>
    <noscript>no js</noscript><template><b>tmpl</b></template>x<br>y</body></html>`;
  assert.equal(extractText(html, undefined, true), 'Title First Second One Two A B x y');
  const raw = extractText(html);
  assert.doesNotMatch(raw, /var x|color:red|no js|tmpl/);
  assert.match(raw, /Title\nFirst\nSecond\nOne\nTwo/);
  assert.equal(extractText('<p>a</p><p>b</p>', 'p', true), 'a b');
});

test('extractMetadata collects repeated og:image, keeps first og value, matches rel case-insensitively', () => {
  const m = extractMetadata(`<html><head>
    <meta property="og:image" content="https://x/1.png"><meta property="og:image" content="https://x/2.png">
    <meta property="og:title" content="First"><meta property="og:title" content="Second">
    <link rel="Canonical" href="https://x/page"><link rel="Shortcut ICON" href="/f.ico">
  </head></html>`);
  assert.deepEqual(m.ogImages, ['https://x/1.png', 'https://x/2.png']);
  assert.equal(m.og.image, 'https://x/1.png');
  assert.equal(m.og.title, 'First');
  assert.equal(m.canonical, 'https://x/page');
  assert.equal(m.favicon, '/f.ico');
});
