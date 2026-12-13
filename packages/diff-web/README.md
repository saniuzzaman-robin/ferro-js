# @ferro-js/diff-web

Fast Myers/Patience line, word, character, and unified diffs for browsers powered by Rust + WebAssembly (`diff` / `jsdiff` alternative).

## Usage

```ts
import init, { diffLines, diffWords, diffStats, unifiedDiff } from '@ferro-js/diff-web';

await init();
const changes = diffLines('hello\nworld\n', 'hello\nferro\n');
const patch = unifiedDiff('a\n', 'b\n', 'old.txt', 'new.txt', 3);
```
