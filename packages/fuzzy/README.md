# @ferro-js/fuzzy

Native Node.js fuzzy search powered by Rust (`nucleo-matcher`).

## Install

```bash
npm install @ferro-js/fuzzy
```

## Usage

```js
import { fuzzySearch } from '@ferro-js/fuzzy';

const matches = fuzzySearch(
  'alumni',
  ['alpha-service', 'cou-alumni-api', 'changeloom-db', 'alumni-directory'],
  { limit: 5 },
);
// => [{ index: 3, score: ..., value: 'alumni-directory' }, ...]
```

## Behaviour changes in 0.3.0

- Match indices are UTF-16 offsets, so they work with `String.prototype.slice` on non-ASCII text.
- New `literal` option turns off pattern syntax (`^`, `$`, `!`, `'`).
