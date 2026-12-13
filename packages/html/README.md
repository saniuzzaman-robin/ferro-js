# @ferro-js/html

[![npm](https://img.shields.io/npm/v/@ferro-js/html)](https://www.npmjs.com/package/@ferro-js/html) ![license](https://img.shields.io/npm/l/@ferro-js/html) ![node](https://img.shields.io/node/v/@ferro-js/html)

Fast HTML querying, OpenGraph/metadata extraction & streaming rewriting for Node.js powered by Rust (`scraper` + `lol_html`).

## Install

```bash
npm install @ferro-js/html
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { querySelectorAll, extractText, extractMetadata, rewriteHtml } from '@ferro-js/html';

const html = `<html lang="en"><head>
  <title>Hello</title>
  <meta property="og:title" content="Hello OG">
  <meta property="og:image" content="/a.png"><meta property="og:image" content="/b.png">
</head><body><h1>Hi</h1><p class="lead">Some <b>text</b></p><script>track()</script></body></html>`;

querySelectorAll(html, 'p.lead');
// [{ tag: 'p', text: 'Some text', html: 'Some <b>text</b>', attrs: { class: 'lead' } }]

extractText(html);          // visible text only (script, style, noscript and template are skipped), one block per line
extractText(html, 'h1');    // 'Hi'

extractMetadata(html);
// { title: 'Hello', lang: 'en', og: { title: 'Hello OG', image: '/a.png' },
//   ogImages: ['/a.png', '/b.png'], twitter: {} }
```

- `extractText(html, selector?, normalizeWhitespace?)` puts a line break between block elements. Pass `true` as the third argument to collapse all whitespace (including those breaks) into single spaces; the default is `false`.
- `extractMetadata` returns `title`, `description`, `canonical`, `lang`, `favicon`, the `og:*` and `twitter:*` tags (first value wins) and every `og:image` in `ogImages`. Canonical `rel` matching is case-insensitive.

### Rewriting

`rewriteHtml` streams the document through Cloudflare's `lol_html` and applies rules in order, without building a DOM:

```js
rewriteHtml(html, [
  { selector: 'script', remove: true },
  { selector: 'a', setAttrs: { rel: 'noopener', target: '_blank' } },
  { selector: 'img', removeAttrs: ['onerror'] },
  { selector: 'h1', setInnerText: '<Replaced>' }, // escaped to &lt;Replaced&gt;
  { selector: '.slot', setInnerHtml: '<em>raw</em>' }, // inserted as-is, sanitize it first
]);
```

Do not use `rewriteHtml` as a security filter for untrusted markup; use `@ferro-js/sanitize` for that.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface HtmlElement {
  tag: string
  text: string
  html: string
  attrs: Record<string, string>
}
export interface PageMetadata {
  title?: string
  description?: string
  canonical?: string
  lang?: string
  favicon?: string
  /** `og:*` tags by name (first occurrence wins). */
  og: Record<string, string>
  /** Every `og:image` value in document order (pages may declare several). */
  ogImages: Array<string>
  twitter: Record<string, string>
}
export interface RewriteRule {
  selector: string
  remove?: boolean
  setAttrs?: Record<string, string>
  removeAttrs?: Array<string>
  setInnerText?: string
  setInnerHtml?: string
}
/** Query elements matching a CSS selector and return their tag, text, inner HTML, and attributes. */
export declare function querySelectorAll(html: string, selector: string): Array<HtmlElement>
/**
 * Extract text from the document or from elements matching an optional CSS selector.
 * Collapses whitespace cleanly between text nodes when `normalizeWhitespace` is true (default: false).
 */
export declare function extractText(html: string, selector?: string | undefined | null, normalizeWhitespace?: boolean | undefined | null): string
/** Extract `<title>`, `<meta name="description">`, canonical link, `lang`, favicon, OpenGraph (`og:*`), and Twitter Card tags. */
export declare function extractMetadata(html: string): PageMetadata
/** Stream-rewrite HTML using Cloudflare's `lol_html` engine with declarative CSS selector rules. */
export declare function rewriteHtml(html: string, rules: Array<RewriteRule>): string
```

## Behaviour changes in 0.3.0

- `extractText` skips `script`, `style`, `noscript` and `template`, and puts a break between block elements.
- `og` / `twitter` metadata keep the first value of a repeated tag; all `og:image` values are in the new `ogImages`.
- Canonical link matching is case-insensitive.

## License

MIT
