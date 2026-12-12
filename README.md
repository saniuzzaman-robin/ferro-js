# ferro-js

A Cargo + pnpm (`napi-rs`) monorepo of 15 high-performance, low-memory native Node.js libraries powered by Rust, targeting underserved gaps in the npm ecosystem.

## Packages

| Package | Underlying Rust Crate(s) | Replaces in Node.js | Key Strengths |
| :--- | :--- | :--- | :--- |
| [`@ferro-js/xlsx`](./packages/xlsx) | `calamine` + `rust_xlsxwriter` | `exceljs`, `xlsx` (SheetJS) | Fast read+write `.xlsx`, sheet-level reads, Excel limit validation, MIT license |
| [`@ferro-js/csv`](./packages/csv) | `csv` | `papaparse`, `csv-parse`, `fast-csv` | High-throughput RFC 4180 CSV parse/stringify with zero V8 GC churn |
| [`@ferro-js/sanitize`](./packages/sanitize) | `ammonia` | `DOMPurify` + `jsdom`, `sanitize-html` | Zero `jsdom` overhead (saves ~80–150 MB RAM), reusable `HtmlSanitizer` |
| [`@ferro-js/markdown`](./packages/markdown) | `comrak` + `ammonia` | `marked`, `markdown-it`, `remark` | GFM Markdown → sanitized HTML in a single native pass |
| [`@ferro-js/zip`](./packages/zip) | `zip` + `flate2` | `jszip`, `adm-zip`, `archiver` | Built-in Zip-Slip path validation & Zip-Bomb byte/file limits |
| [`@ferro-js/html`](./packages/html) | `scraper` + `lol_html` | `cheerio`, `jsdom` | CSS querying, OpenGraph metadata extraction & Cloudflare streaming HTML rewriter |
| [`@ferro-js/fuzzy`](./packages/fuzzy) | `nucleo-matcher` | `fuse.js`, `minisearch` | Native Helix fuzzy matcher + persistent `FuzzyIndex` in Rust memory |
| [`@ferro-js/json-validate`](./packages/json-validate) | `jsonschema` + `serde_json` | `ajv` / `zod` on large JSON | Compiled Rust validator + raw JSON string validation before V8 allocation |
| [`@ferro-js/diff`](./packages/diff) | `similar` | `diff`, `jsdiff` | Myers / Patience / LCS line, word, char & unified diffs |
| [`@ferro-js/qr`](./packages/qr) | `fast_qr` + `rqrr` | `qrcode`, `jsqr` | Microsecond SVG/PNG generation + native QR decoding |
| [`@ferro-js/geoip`](./packages/geoip) | `maxminddb` | `maxmind` | Zero-V8-heap `.mmdb` Country/City/ASN lookups |
| [`@ferro-js/phone`](./packages/phone) | `phonenumber` | `libphonenumber-js` | Fast E.164 / international phone parsing & validation |
| [`@ferro-js/ua`](./packages/ua) | `woothee` | `ua-parser-js` | High-speed `User-Agent` parsing & bot detection |
| [`@ferro-js/totp`](./packages/totp) | `totp-rs` | `otplib`, `speakeasy` | RFC 6238 TOTP generation, skew verification & `otpauth://` URIs |
| [`@ferro-js/ical`](./packages/ical) | `icalendar` | `ical-generator`, `node-ical` | RFC 5545 `.ics` calendar generation & parsing |

## Build & Test

```bash
pnpm install
pnpm build
pnpm test
```
