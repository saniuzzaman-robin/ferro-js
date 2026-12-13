# @ferro-js/sanitize

[![npm](https://img.shields.io/npm/v/@ferro-js/sanitize)](https://www.npmjs.com/package/@ferro-js/sanitize) ![license](https://img.shields.io/npm/l/@ferro-js/sanitize) ![node](https://img.shields.io/node/v/@ferro-js/sanitize)

Zero-`jsdom` HTML sanitizer for Node.js powered by Rust (`ammonia`).

## Install

```bash
npm install @ferro-js/sanitize
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { sanitizeHtml, HtmlSanitizer } from '@ferro-js/sanitize';

sanitizeHtml('<p onclick="x()">Hi <script>alert(1)</script><a href="javascript:evil()">link</a></p>');
// '<p>Hi <a rel="noopener noreferrer">link</a></p>'
```

Sanitizing is allow-list based (the `ammonia` crate): anything not explicitly allowed, including scripts, event handlers and `javascript:` URLs, is removed. No DOM or `jsdom` is involved.

### Options

```js
sanitizeHtml(html, {
  allowedTags: ['b', 'i', 'a'],                    // replace the default tag allow-list
  addTags: ['details', 'summary'],                 // or add to the defaults
  allowedAttributes: { a: ['href', 'title'] },     // per-tag attribute allow-list
  genericAttributes: ['class', 'id'],              // allowed on every tag
  allowedUrlSchemes: ['https', 'mailto'],
  stripComments: true,
  linkRel: 'noopener noreferrer nofollow',         // '' to leave rel alone
});
```

Option combinations the sanitizer cannot honour, such as allowing `rel` while also setting `linkRel`, throw an error.

### Reusing a configuration

Construct an `HtmlSanitizer` once when the same options are used for many calls; the options are validated in the constructor:

```js
const cleaner = new HtmlSanitizer({ allowedTags: ['b', 'i', 'em', 'strong'] });
cleaner.clean(userHtml);
```

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface SanitizeOptions {
  /** Replace the default allowed HTML tags allowlist completely. */
  allowedTags?: Array<string>
  /** Add extra HTML tags on top of ammonia's safe defaults. */
  addTags?: Array<string>
  /** Replace allowed attributes per tag (e.g. `{ a: ["href", "title"] }`). */
  allowedAttributes?: Record<string, Array<string>>
  /** Add allowed attributes on any tag (e.g. `["class", "id"]`). */
  genericAttributes?: Array<string>
  /** Allowed URL schemes (defaults to http, https, mailto, etc.). */
  allowedUrlSchemes?: Array<string>
  /** Strip HTML comments (default: true). */
  stripComments?: boolean
  /** Value for `rel` attribute on links (e.g. `"noopener noreferrer"`). Pass `""` to omit. */
  linkRel?: string
}
/** Sanitize untrusted HTML with zero `jsdom` overhead using Rust's `ammonia`. */
export declare function sanitizeHtml(input: string, options?: SanitizeOptions | undefined | null): string
/** Reusable HTML sanitizer that stores its configuration in Rust for repeated calls. */
export declare class HtmlSanitizer {
  constructor(options?: SanitizeOptions | undefined | null)
  clean(input: string): string
}
```

## Behaviour changes in 0.3.0

- Option combinations that the underlying sanitizer cannot honour (for example allowing the `rel` attribute together with `linkRel`, or adding a tag that is also a cleaned content tag) now throw an error instead of aborting the process.

## License

MIT
