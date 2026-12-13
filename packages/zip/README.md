# @ferro-js/zip

[![npm](https://img.shields.io/npm/v/@ferro-js/zip)](https://www.npmjs.com/package/@ferro-js/zip) ![license](https://img.shields.io/npm/l/@ferro-js/zip) ![node](https://img.shields.io/node/v/@ferro-js/zip)

Fast, Zip-Slip & Zip-Bomb safe ZIP archive reader/writer for Node.js powered by Rust.

## Install

```bash
npm install @ferro-js/zip
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { zipFiles, listZip, unzipFiles } from '@ferro-js/zip';

const archive = zipFiles(
  [
    { name: 'hello.txt', data: Buffer.from('hello') },
    { name: 'docs/readme.md', data: Buffer.from('# Hi'), mtime: '2025-03-01T12:00:00', mode: 0o644 },
  ],
  { level: 6 },
);

listZip(archive);
// [{ name: 'hello.txt', compressedSize, uncompressedSize, isDir: false, mtime, mode }, ...]

for (const entry of unzipFiles(archive)) console.log(entry.name, entry.data.length);
```

### Safety

Archives are checked on both sides:

- **Zip Slip:** names that are absolute, contain `..`, backslashes or `:`, are Windows reserved names (`CON`, `NUL`, ...) or end with a dot or space are rejected when packing and unpacking.
- **Zip bombs:** `unzipFiles(buffer, { maxTotalBytes, maxFiles })` stops at 100 MB of output and 10,000 entries by default. Lower them for untrusted uploads.

```js
unzipFiles(upload, { maxTotalBytes: 10 * 1024 * 1024, maxFiles: 200 });
```

### Details

- `level` is 0 (stored) to 9; the default is 6.
- Deflate, deflate64, bzip2 and zstd entries can be read; archives are always written with deflate.
- `mtime` is local time as `YYYY-MM-DDTHH:MM:SS` (ZIP has no zone, range 1980-2107). `mode` holds unix permission bits when the archive records them. Entries packed without an `mtime` are stamped `1980-01-01T00:00:00` (the ZIP epoch), so output is reproducible.
- `zipFilesAsync` and `unzipFilesAsync` run on the libuv thread pool.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface ZipEntry {
  name: string
  data: Buffer
  /**
   * Modification time as `YYYY-MM-DDTHH:MM:SS` (ZIP stores local time without a zone, 1980-2107).
   * Optional when zipping; filled in when unzipping if the archive has one.
   */
  mtime?: string
  /**
   * Unix permission bits (e.g. `0o644`). Optional when zipping; filled in when unzipping
   * if the archive records them.
   */
  mode?: number
}
export interface ZipFileInfo {
  name: string
  compressedSize: number
  uncompressedSize: number
  isDir: boolean
  /** Modification time as `YYYY-MM-DDTHH:MM:SS` (no zone), if the entry has a valid one. */
  mtime?: string
  /** Unix permission bits, if the archive records them. */
  mode?: number
}
export interface ZipOptions {
  /** Deflate compression level 0..=9 (0 = stored/no compression, default: 6). */
  level?: number
}
export interface UnzipOptions {
  /** Maximum total uncompressed bytes allowed (default: 100 MB). Protects against Zip Bombs. */
  maxTotalBytes?: number
  /** Maximum number of files allowed in the archive (default: 10,000). */
  maxFiles?: number
}
/** Create a ZIP archive buffer from an array of `{ name, data }` entries. */
export declare function zipFiles(entries: Array<ZipEntry>, options?: ZipOptions | undefined | null): Buffer
/** List entries in a ZIP buffer without decompressing file contents. */
export declare function listZip(buffer: Buffer): Array<ZipFileInfo>
/** Extract all non-directory files from a ZIP buffer with Zip-Slip and Zip-Bomb protection. */
export declare function unzipFiles(buffer: Buffer, options?: UnzipOptions | undefined | null): Array<ZipEntry>
/** Async twin of `zipFiles`: compresses on the libuv thread pool. */
export declare function zipFilesAsync(entries: Array<ZipEntry>, options?: ZipOptions | undefined | null): Promise<Buffer>
/** Async twin of `unzipFiles`: decompresses on the libuv thread pool. */
export declare function unzipFilesAsync(buffer: Buffer, options?: UnzipOptions | undefined | null): Promise<Array<ZipEntry>>
```

## Behaviour changes in 0.3.0

- Entry names containing `:`, Windows reserved names (`CON`, `NUL`, ...) and names with trailing dots or spaces are rejected, on top of the existing Zip Slip checks.
- `mtime` and `mode` (unix permission bits) are exposed by `zipFiles`, `listZip` and `unzipFiles`.
- Archives using deflate64, bzip2 or zstd entries can be read.
- New `zipFilesAsync` / `unzipFilesAsync`.

## License

MIT
