# @ferro-js/sanitize-web

Strict HTML5 XSS sanitizer for browsers powered by Rust (`ammonia`) + WebAssembly (`DOMPurify` alternative).

## Usage

```ts
import init, { sanitizeHtml } from '@ferro-js/sanitize-web';

await init();
const safe = sanitizeHtml('<p onclick="alert(1)">Hello <script>x()</script></p>');
```
