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
