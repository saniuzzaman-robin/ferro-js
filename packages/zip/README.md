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
