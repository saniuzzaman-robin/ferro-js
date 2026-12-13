# @ferro-js/markdown-web

GFM Markdown → sanitized HTML renderer for browsers powered by Rust (`comrak` + `ammonia`) + WebAssembly (`marked` + `DOMPurify` alternative).

## Usage

```ts
import init, { renderMarkdown } from '@ferro-js/markdown-web';

await init();
const html = renderMarkdown('# Hello\n\n- [x] **Fast** & safe');
```
