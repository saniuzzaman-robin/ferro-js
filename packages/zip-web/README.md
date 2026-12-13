# @ferro-js/zip-web

Fast in-browser `.zip` archive creator & extractor with built-in Zip-Slip and Zip-Bomb guards powered by Rust + WebAssembly (`jszip` alternative).

## Usage

```ts
import init, { zipFiles, unzipFiles } from '@ferro-js/zip-web';

await init();
const bytes = zipFiles([{ name: 'hello.txt', data: Array.from(new TextEncoder().encode('Hi!')) }]);
const files = unzipFiles(bytes, { maxTotalBytes: 10 * 1024 * 1024 });
```
