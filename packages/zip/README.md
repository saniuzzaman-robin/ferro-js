# @ferro-js/zip

Fast, Zip-Slip & Zip-Bomb safe ZIP archive reader/writer for Node.js powered by Rust.

## Install

```bash
npm install @ferro-js/zip
```

## Usage

```js
import { zipFiles, listZip, unzipFiles } from '@ferro-js/zip';

const archive = zipFiles([
  { name: 'hello.txt', data: Buffer.from('Hello from Rust!') },
]);

const info = listZip(archive);
const files = unzipFiles(archive, { maxTotalBytes: 50 * 1024 * 1024 });
```

## Behaviour changes in 0.3.0

- Entry names containing `:`, Windows reserved names (`CON`, `NUL`, ...) and names with trailing dots or spaces are rejected, on top of the existing Zip Slip checks.
- `mtime` and `mode` (unix permission bits) are exposed by `zipFiles`, `listZip` and `unzipFiles`.
- Archives using deflate64, bzip2 or zstd entries can be read.
- New `zipFilesAsync` / `unzipFilesAsync`.
