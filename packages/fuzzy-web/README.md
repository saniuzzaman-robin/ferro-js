# @ferro-js/fuzzy-web

Instant Helix-grade fuzzy search & persistent `FuzzyIndex` for browsers powered by Rust + WebAssembly (`fuse.js` alternative).

## Usage

```ts
import init, { fuzzySearch, FuzzyIndex } from '@ferro-js/fuzzy-web';

await init();
const index = new FuzzyIndex(['Comilla University', 'Dhaka University', 'BUET']);
const hits = index.search('com uni', 5);
index.free();
```
