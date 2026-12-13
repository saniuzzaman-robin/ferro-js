# @ferro-js/fuzzy

[![npm](https://img.shields.io/npm/v/@ferro-js/fuzzy)](https://www.npmjs.com/package/@ferro-js/fuzzy) ![license](https://img.shields.io/npm/l/@ferro-js/fuzzy) ![node](https://img.shields.io/node/v/@ferro-js/fuzzy)

Native Node.js fuzzy search powered by Rust (`nucleo-matcher`).

## Install

```bash
npm install @ferro-js/fuzzy
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { fuzzySearch, FuzzyIndex } from '@ferro-js/fuzzy';

const items = ['alpha-service', 'cou-alumni-api', 'changeloom-db', 'alumni-directory'];

fuzzySearch('alumni', items, { limit: 5 });
// [{ index: 3, score: ..., value: 'alumni-directory' }, { index: 1, score: ..., value: 'cou-alumni-api' }]
```

Results are sorted best first. `index` points back into the array you passed in.

### Reusing a list

`FuzzyIndex` keeps the items in native memory, so repeated searches (typeahead, command palettes) do not copy the list into Rust every time:

```js
const index = new FuzzyIndex(items);
index.search('alm', { limit: 10 });
```

### Highlighting

```js
const [hit] = fuzzySearch('alm', items, { includeIndices: true });
// hit.indices are UTF-16 offsets into hit.value, safe to use with String#slice
```

### Query syntax

The matcher is the one from the Helix editor. Whitespace separates words that are matched independently, and by default `^prefix`, `suffix$`, `!negated` and `'exact` act as operators. Pass `{ literal: true }` to treat the query as plain text, for example when it comes straight from a search box. Matching is "smart case" unless `caseSensitive: true`.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface FuzzyMatch {
  index: number
  score: number
  value: string
  /**
   * Matched positions as UTF-16 code-unit offsets into `value`, i.e. usable with
   * `value.slice()` / `value[i]` (when `includeIndices: true`).
   */
  indices?: Array<number>
}
export interface FuzzyOptions {
  /** Maximum number of results to return. */
  limit?: number
  /** Match case strictly (default: false -> smart case). */
  caseSensitive?: boolean
  /** Include matched character positions for UI highlighting (default: false). */
  includeIndices?: boolean
  /**
   * Treat the query as plain text: `^`, `$`, `!` and `'` are matched literally instead of acting
   * as operators. Whitespace still separates words, which are matched independently
   * (default: false).
   */
  literal?: boolean
}
/** Fuzzy-search a list of strings using Helix's `nucleo-matcher`, sorted by descending score. */
export declare function fuzzySearch(query: string, items: Array<string>, options?: FuzzyOptions | undefined | null): Array<FuzzyMatch>
/**
 * Pre-indexed fuzzy corpus held in native Rust memory for sub-millisecond repeated searches
 * without re-transferring or re-decoding the dataset across V8 on every keystroke.
 */
export declare class FuzzyIndex {
  constructor(items: Array<string>)
  get length(): number
  search(query: string, options?: FuzzyOptions | undefined | null): Array<FuzzyMatch>
}
```

## Behaviour changes in 0.3.0

- Match indices are UTF-16 offsets, so they work with `String.prototype.slice` on non-ASCII text.
- New `literal` option turns off pattern syntax (`^`, `$`, `!`, `'`).

## License

MIT
