# @ferro-js/ua

[![npm](https://img.shields.io/npm/v/@ferro-js/ua)](https://www.npmjs.com/package/@ferro-js/ua) ![license](https://img.shields.io/npm/l/@ferro-js/ua) ![node](https://img.shields.io/node/v/@ferro-js/ua)

Fast `User-Agent` parser & bot detector for Node.js powered by Rust (custom zero-dependency implementation).

## Install

```bash
npm install @ferro-js/ua
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { parseUserAgent, isBot } from '@ferro-js/ua';

parseUserAgent('Mozilla/5.0 (iPhone; CPU iPhone OS 17_2 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.2 Mobile/15E148 Safari/604.1');
// { browser: 'Safari', browserVersion: '17.2', os: 'iOS', osVersion: '17.2',
//   deviceType: 'mobile', isBot: false, botName: undefined }

isBot('Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)');   // true
```

`deviceType` is `desktop`, `mobile`, `tablet`, `bot` or `unknown` (command-line clients such as `curl` are `unknown`). For bots, `browser` and `botName` hold the recognised crawler and `os` is `Unknown`.

### Notes

- Parsing is a fixed set of string checks with no regular-expression database, so it is fast and the 346 KB binary has no data files.
- User agents are self-reported and easy to fake. Use bot detection for analytics and rate-limit hints, not for security decisions.
- Safari user agents without a `Version/` token report no `browserVersion`. Brave sends a Chrome user agent and is reported as Chrome.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface ParsedUserAgent {
  browser: string
  browserVersion?: string
  os: string
  osVersion?: string
  /** `"desktop" | "mobile" | "tablet" | "bot" | "unknown"` */
  deviceType: string
  isBot: boolean
  botName?: string
}
/** Zero-dependency, zero-regex HTTP `User-Agent` parser & modern bot/AI-crawler detector. */
export declare function parseUserAgent(ua: string): ParsedUserAgent
/** Fast zero-allocation check for whether a `User-Agent` belongs to a search engine or AI crawler/bot. */
export declare function isBot(ua: string): boolean
```

## Behaviour changes in 0.3.0

- Safari without a `Version/` token has no version (the old WebKit fallback gave wrong numbers).
- The unreachable Brave branch was removed; Brave identifies as Chrome, as it does in its own user agent.

## License

MIT
