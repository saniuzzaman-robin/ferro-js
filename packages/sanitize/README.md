# @ferro-js/sanitize

Zero-`jsdom` HTML sanitizer for Node.js powered by Rust (`ammonia`).

## Install

```bash
npm install @ferro-js/sanitize
```

## Usage

```js
import { sanitizeHtml } from '@ferro-js/sanitize';

const clean = sanitizeHtml('<p>Hello <script>alert(1)</script><b>world</b></p>');
// => '<p>Hello <b>world</b></p>'

const strict = sanitizeHtml('<div><p>hi</p><b>bold</b></div>', {
  allowedTags: ['b'],
});
// => 'hi<b>bold</b>'
```

## Behaviour changes in 0.3.0

- Option combinations that the underlying sanitizer cannot honour (for example allowing the `rel` attribute together with `linkRel`, or adding a tag that is also a cleaned content tag) now throw an error instead of aborting the process.
