# @ferro-js/ua

Fast `User-Agent` parser & bot detector for Node.js powered by Rust (custom zero-dependency implementation).

## Install

```bash
npm install @ferro-js/ua
```

## Usage

```js
import { parseUserAgent, isBot } from '@ferro-js/ua';

const ua = parseUserAgent('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36');
isBot('Googlebot/2.1 (+http://www.google.com/bot.html)'); // => true
```

## Behaviour changes in 0.3.0

- Safari without a `Version/` token has no version (the old WebKit fallback gave wrong numbers).
- The unreachable Brave branch was removed; Brave identifies as Chrome, as it does in its own user agent.
