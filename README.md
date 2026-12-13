# ferro-js

A Cargo + pnpm (`napi-rs` + `wasm-pack` + TypeScript) monorepo of 30 high-performance, low-memory native Node.js and browser WebAssembly libraries powered by Rust, targeting underserved gaps in the npm ecosystem.

## Packages

| Package | Underlying Rust Crate(s) | Replaces in Node.js | Key Strengths |
| :--- | :--- | :--- | :--- |
| [`@ferro-js/xlsx`](./packages/xlsx) | `calamine` + `rust_xlsxwriter` | `exceljs`, `xlsx` (SheetJS) | Fast read+write `.xlsx`, sheet-level reads, Excel limit validation, MIT license |
| [`@ferro-js/csv`](./packages/csv) | `csv` | `papaparse`, `csv-parse`, `fast-csv` | High-throughput RFC 4180 CSV parse/stringify with zero V8 GC churn |
| [`@ferro-js/sanitize`](./packages/sanitize) | `ammonia` | `DOMPurify` + `jsdom`, `sanitize-html` | Zero `jsdom` overhead (saves ~80–150 MB RAM), reusable `HtmlSanitizer` |
| [`@ferro-js/markdown`](./packages/markdown) | `comrak` + `ammonia` | `marked`, `markdown-it`, `remark` | GFM Markdown → sanitized HTML in a single native pass |
| [`@ferro-js/zip`](./packages/zip) | `zip` (deflate) | `jszip`, `adm-zip`, `archiver` | Built-in Zip-Slip path validation & Zip-Bomb byte/file limits |
| [`@ferro-js/html`](./packages/html) | `scraper` + `lol_html` | `cheerio`, `jsdom` | CSS querying, OpenGraph metadata extraction & Cloudflare streaming HTML rewriter |
| [`@ferro-js/fuzzy`](./packages/fuzzy) | `nucleo-matcher` | `fuse.js`, `minisearch` | Native Helix fuzzy matcher + persistent `FuzzyIndex` in Rust memory |
| [`@ferro-js/json-validate`](./packages/json-validate) | `jsonschema` + `serde_json` | `ajv` / `zod` on large JSON | Compiled Rust validator + raw JSON string validation before V8 allocation |
| [`@ferro-js/diff`](./packages/diff) | `similar` | `diff`, `jsdiff` | Myers / Patience / LCS line, word, char & unified diffs |
| [`@ferro-js/qr`](./packages/qr) | `fast_qr` + `rqrr` | `qrcode`, `jsqr` | Microsecond SVG/PNG generation + native QR decoding |
| [`@ferro-js/geoip`](./packages/geoip) | `maxminddb` | `maxmind` | Zero-V8-heap `.mmdb` Country/City/ASN lookups |
| [`@ferro-js/phone`](./packages/phone) | `phonenumber` | `libphonenumber-js` | Fast E.164 / international phone parsing & validation |
| [`@ferro-js/ua`](./packages/ua) | Custom zero-dep Rust | `ua-parser-js` | High-speed `User-Agent` parsing & bot detection (346 KB binary) |
| [`@ferro-js/totp`](./packages/totp) | `hmac` + `sha1`/`sha2` + `subtle` | `otplib`, `speakeasy` | Constant-time RFC 4226/6238 TOTP generation, skew verification & `otpauth://` URIs |
| [`@ferro-js/ical`](./packages/ical) | Custom zero-dep Rust | `ical-generator`, `node-ical` | RFC 5545 `.ics` calendar generation & parsing (362 KB binary) |
| [`@ferro-js/http`](./packages/http) | `reqwest` + `tokio` + `rustls` | `axios`, `got` | Multi-threaded HTTP/2 pool, brotli/zstd, parallel `requestBatch` off Node's event loop |
| [`@ferro-js/redis`](./packages/redis) | `deadpool-redis` + `tokio` | `ioredis`, `node-redis` | Multi-threaded pooled async Redis + native single-round-trip `pipeline` |
| [`@ferro-js/pg`](./packages/pg) | `tokio-postgres` + `deadpool-postgres` | `pg` | Binary-protocol Postgres pool, prepared-statement cache, transactions & concurrent `queryBatch` |
| [`@ferro-js/mongo`](./packages/mongo) | `mongodb` + `tokio` | `mongodb`, `mongoose` | Native Rust BSON/Extended JSON decoding & multi-threaded connection pool |
| [`@ferro-js/queue`](./packages/queue) | `deadpool-redis` + `tokio` + Lua | `bullmq`, `bee-queue` | Atomic Redis job queue, Tokio worker, auto lock renewal, retries, delayed jobs & 5-field cron |
| [`@ferro-js/ws`](./packages/ws) | `tokio-tungstenite` + `tokio` + `redis` | `socket.io`, `ws` | RFC 6455 WebSocket server with rooms, metadata, heartbeats, CSWSH protection & Redis Pub/Sub scaling |

## Frontend & WebAssembly Packages

| Package | Runtime | Replaces in Browsers | Key Strengths |
| :--- | :--- | :--- | :--- |
| [`@ferro-js/ws-client`](./packages/ws-client) | Pure TS (~2 KB, 0 deps) | `socket.io-client` | Typed `{ event, data }` WS client, ticket auth, backoff reconnect, `resync`, room subscriptions & `/react` hooks |
| [`@ferro-js/xlsx-web`](./packages/xlsx-web) | Rust → WASM | `xlsx` (SheetJS), `exceljs` | Fast in-browser `.xlsx` read/write (`calamine` + `rust_xlsxwriter`) |
| [`@ferro-js/csv-web`](./packages/csv-web) | Rust → WASM | `papaparse` | High-speed RFC 4180 CSV parse/stringify with BOM & CRLF support |
| [`@ferro-js/fuzzy-web`](./packages/fuzzy-web) | Rust → WASM | `fuse.js`, `minisearch` | Instant Helix fuzzy search & persistent `FuzzyIndex` for command palettes |
| [`@ferro-js/markdown-web`](./packages/markdown-web) | Rust → WASM | `marked` + `DOMPurify` | GFM Markdown → sanitized HTML in one WASM pass (`comrak` + `ammonia`) |
| [`@ferro-js/sanitize-web`](./packages/sanitize-web) | Rust → WASM | `DOMPurify` | Strict HTML5 XSS sanitizer (`ammonia`) |
| [`@ferro-js/diff-web`](./packages/diff-web) | Rust → WASM | `diff`, `jsdiff` | Myers/Patience line, word, char, stats & unified diffs (`similar`) |
| [`@ferro-js/zip-web`](./packages/zip-web) | Rust → WASM | `jszip` | In-browser `.zip` create/extract with Zip-Slip & Zip-Bomb limits |
| [`@ferro-js/qr-web`](./packages/qr-web) | Rust → WASM | `qrcode`, `jsqr` | Fast QR SVG/PNG generation & PNG/JPEG/WebP QR decoding |

## Build & Test

```bash
pnpm install
pnpm build
pnpm test
```
