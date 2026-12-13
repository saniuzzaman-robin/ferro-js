# @ferro-js/diff

[![npm](https://img.shields.io/npm/v/@ferro-js/diff)](https://www.npmjs.com/package/@ferro-js/diff) ![license](https://img.shields.io/npm/l/@ferro-js/diff) ![node](https://img.shields.io/node/v/@ferro-js/diff)

Fast line, word, char & unified diff engine for Node.js powered by Rust (`similar`).

## Install

```bash
npm install @ferro-js/diff
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { diffLines, diffWords, diffChars, diffStats, unifiedDiff } from '@ferro-js/diff';

const chunks = diffLines('a\nb\nc\n', 'a\nB\nc\n');
// [{ tag: 'equal', value: 'a\n' }, { tag: 'delete', value: 'b\n' },
//  { tag: 'insert', value: 'B\n' }, { tag: 'equal', value: 'c\n' }]

diffWords('the quick fox', 'the slow fox');
diffChars('kitten', 'sitting');

diffStats('a\nb\n', 'a\nc\n');
// { insertions: 1, deletions: 1, equal: 1, similarity: 0.5 }

console.log(unifiedDiff('a\nb\n', 'a\nc\n', { oldHeader: 'old.txt', newHeader: 'new.txt', contextRadius: 3 }));
```

`tag` is `"equal"`, `"insert"` or `"delete"`, and joining the `equal` and `insert` values rebuilds the new text.

### Algorithms and limits

| `algorithm` | Notes |
| --- | --- |
| `"myers"` (default) | Fast, minimal edit script for most inputs. |
| `"patience"` | Anchors on unique lines; reads better for source code. |
| `"lcs"` | O(N x M) memory, so it is refused for very large inputs. |

```js
diffLines(a, b, { algorithm: 'patience', timeoutMs: 200 });
```

`timeoutMs` bounds the work: when it expires you get a valid but possibly larger diff instead of waiting. Without it there is no limit.

### Large inputs

`diffLinesAsync`, `diffWordsAsync`, `diffCharsAsync`, `diffStatsAsync` and `unifiedDiffAsync` run on the libuv thread pool and return promises.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface DiffChunk {
  /** `"equal" | "insert" | "delete"` */
  tag: string
  value: string
}
export interface DiffOptions {
  /**
   * Diff algorithm: `"myers"` (default), `"patience"`, or `"lcs"`.
   * `"lcs"` is O(N*M) in memory and is refused for very large inputs.
   */
  algorithm?: string
  /**
   * Give up after this many milliseconds and return an approximate
   * (still valid, but possibly larger) diff. Default: no limit.
   */
  timeoutMs?: number
}
export interface UnifiedDiffOptions {
  /** Header for the old file (default: `"a"`). */
  oldHeader?: string
  /** Header for the new file (default: `"b"`). */
  newHeader?: string
  /** Context lines around each hunk (default: 3). */
  contextRadius?: number
  /**
   * Diff algorithm: `"myers"` (default), `"patience"`, or `"lcs"`.
   * `"lcs"` is O(N*M) in memory and is refused for very large inputs.
   */
  algorithm?: string
  /**
   * Give up after this many milliseconds and return an approximate
   * (still valid, but possibly larger) diff. Default: no limit.
   */
  timeoutMs?: number
}
export interface DiffStats {
  insertions: number
  deletions: number
  equal: number
  /** Similarity ratio between 0.0 and 1.0. */
  similarity: number
}
/** Compute a line-by-line diff between two strings. */
export declare function diffLines(oldText: string, newText: string, options?: DiffOptions | undefined | null): Array<DiffChunk>
/** Compute a word-by-word diff between two strings. */
export declare function diffWords(oldText: string, newText: string, options?: DiffOptions | undefined | null): Array<DiffChunk>
/** Compute a character-by-character diff between two strings. */
export declare function diffChars(oldText: string, newText: string, options?: DiffOptions | undefined | null): Array<DiffChunk>
/** Compute line-level diff statistics (insertions, deletions, unchanged lines, and similarity 0..1). */
export declare function diffStats(oldText: string, newText: string, options?: DiffOptions | undefined | null): DiffStats
/** Generate a standard unified diff string (like `diff -u`). */
export declare function unifiedDiff(oldText: string, newText: string, options?: UnifiedDiffOptions | undefined | null): string
/** Async twin of `diffLines`: diffs on the libuv thread pool. */
export declare function diffLinesAsync(oldText: string, newText: string, options?: DiffOptions | undefined | null): Promise<Array<DiffChunk>>
/** Async twin of `diffWords`: diffs on the libuv thread pool. */
export declare function diffWordsAsync(oldText: string, newText: string, options?: DiffOptions | undefined | null): Promise<Array<DiffChunk>>
/** Async twin of `diffChars`: diffs on the libuv thread pool. */
export declare function diffCharsAsync(oldText: string, newText: string, options?: DiffOptions | undefined | null): Promise<Array<DiffChunk>>
/** Async twin of `diffStats`: diffs on the libuv thread pool. */
export declare function diffStatsAsync(oldText: string, newText: string, options?: DiffOptions | undefined | null): Promise<DiffStats>
/** Async twin of `unifiedDiff`: diffs on the libuv thread pool. */
export declare function unifiedDiffAsync(oldText: string, newText: string, options?: UnifiedDiffOptions | undefined | null): Promise<string>
```

## Behaviour changes in 0.3.0

- New `timeoutMs`: when it expires the diff is approximate (still valid, possibly larger) instead of running on.
- `algorithm: 'lcs'` is refused for inputs where N x M is too large; use `myers` or `patience`.
- New `*Async` variants for large inputs.

## License

MIT
