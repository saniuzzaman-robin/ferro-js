# @ferro-js/diff

Fast line, word, char & unified diff engine for Node.js powered by Rust (`similar`).

## Install

```bash
npm install @ferro-js/diff
```

## Usage

```js
import { diffLines, diffWords, unifiedDiff } from '@ferro-js/diff';

const chunks = diffLines('a\nb\n', 'a\nc\n');
const patch = unifiedDiff('a\nb\n', 'a\nc\n', { oldHeader: 'old.txt', newHeader: 'new.txt' });
```

## Behaviour changes in 0.3.0

- New `timeoutMs`: when it expires the diff is approximate (still valid, possibly larger) instead of running on.
- `algorithm: 'lcs'` is refused for inputs where N x M is too large; use `myers` or `patience`.
- New `*Async` variants for large inputs.
