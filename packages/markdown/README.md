# @ferro-js/markdown

GFM Markdown to sanitized HTML in a single native pass powered by Rust (`comrak` + `ammonia`).

## Install

```bash
npm install @ferro-js/markdown
```

## Usage

```js
import { renderMarkdown } from '@ferro-js/markdown';

const html = renderMarkdown('# Hello\n\n- [x] Fast\n- [x] Safe <script>alert(1)</script>');
```

## Behaviour changes in 0.3.0

- With footnotes enabled, footnote ids are prefixed with `user-content-` (`footnoteIdPrefix`) and `section`, `id` on `li` and `a` survive sanitizing.
- Only `language-*` classes survive on code blocks.
