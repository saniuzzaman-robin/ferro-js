# @ferro-js/html

Fast HTML querying, OpenGraph/metadata extraction & streaming rewriting for Node.js powered by Rust (`scraper` + `lol_html`).

## Install

```bash
npm install @ferro-js/html
```

## Usage

```js
import { querySelectorAll, extractMetadata, rewriteHtml } from '@ferro-js/html';

const links = querySelectorAll('<a href="/about">About</a>', 'a');
const meta = extractMetadata('<html><head><title>Hi</title><meta property="og:title" content="Hi"></head></html>');
const rewritten = rewriteHtml('<a href="/x">link</a>', [
  { selector: 'a', setAttrs: { rel: 'noopener noreferrer' } },
]);
```
