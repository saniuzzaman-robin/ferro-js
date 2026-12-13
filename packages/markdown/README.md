# @ferro-js/markdown

[![npm](https://img.shields.io/npm/v/@ferro-js/markdown)](https://www.npmjs.com/package/@ferro-js/markdown) ![license](https://img.shields.io/npm/l/@ferro-js/markdown) ![node](https://img.shields.io/node/v/@ferro-js/markdown)

GFM Markdown to sanitized HTML in a single native pass powered by Rust (`comrak` + `ammonia`).

## Install

```bash
npm install @ferro-js/markdown
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { renderMarkdown } from '@ferro-js/markdown';

renderMarkdown('# Hello\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~old~~ **new**');
// <h1>Hello</h1> <table>...</table> <p><del>old</del> <strong>new</strong></p>
```

The default is GitHub Flavored Markdown (tables, strikethrough, task lists, autolinks, footnotes) rendered through CommonMark and then **sanitized**, so the output is safe to put in a page even when the Markdown comes from users.

### Options

| Option | Default | Effect |
| --- | --- | --- |
| `sanitize` | `true` | Run the HTML through the sanitizer. Turn off only for trusted input. |
| `gfm` | `true` | GitHub extensions (tables, strikethrough, task lists, autolinks, footnotes). |
| `hardbreaks` | `false` | Render single newlines as `<br>`. |
| `allowRawHtml` | `false` | Pass raw HTML in the Markdown through (it is still sanitized unless `sanitize: false`). |
| `footnoteIdPrefix` | `user-content-` | Prefix for footnote ids, to avoid collisions with ids on your page. |

```js
renderMarkdown('line one\nline two', { hardbreaks: true });
renderMarkdown('<b>x</b><script>y</script>', { allowRawHtml: true });   // '<b>x</b>' (script removed by the sanitizer)
```

Fenced code blocks keep their `language-*` class (for highlighters such as Prism or highlight.js); other classes are removed.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface MarkdownOptions {
  /** Sanitize output HTML with `ammonia` to prevent XSS (default: true). */
  sanitize?: boolean
  /** Enable GitHub Flavored Markdown extensions: tables, strikethrough, autolink, tasklists, footnotes (default: true). */
  gfm?: boolean
  /** Render soft line breaks as `<br>` (default: false). */
  hardbreaks?: boolean
  /** Allow raw HTML blocks/inlines to pass through `comrak` before optional sanitization (default: false). */
  allowRawHtml?: boolean
  /** Prefix for footnote ids and their `#` links in sanitized GFM output (default: `"user-content-"`). */
  footnoteIdPrefix?: string
}
/**
 * Render Markdown to HTML using `comrak`, optionally sanitized in the same native pass via `ammonia`
 * while safely preserving GFM tasklist checkboxes and fenced code-block language classes.
 */
export declare function renderMarkdown(input: string, options?: MarkdownOptions | undefined | null): string
```

## Behaviour changes in 0.3.0

- With footnotes enabled, footnote ids are prefixed with `user-content-` (`footnoteIdPrefix`) and `section`, `id` on `li` and `a` survive sanitizing.
- Only `language-*` classes survive on code blocks.

## License

MIT
