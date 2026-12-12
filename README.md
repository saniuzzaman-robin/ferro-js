# ferro-js

A Cargo + pnpm (`napi-rs`) monorepo of high-performance, low-memory native Node.js libraries powered by Rust, targeting underserved gaps in the npm ecosystem.

## Packages

| Package | Underlying Rust Crate(s) | Replaces in Node.js | Why |
| :--- | :--- | :--- | :--- |
| [`@ferro-js/xlsx`](./packages/xlsx) | `calamine` + `rust_xlsxwriter` | `exceljs`, `xlsx` (SheetJS) | Unified fast read+write `.xlsx` with low RAM and MIT license |
| [`@ferro-js/sanitize`](./packages/sanitize) | `ammonia` | `DOMPurify` + `jsdom`, `sanitize-html` | Zero `jsdom` overhead (saves ~80–150 MB RAM on servers) |
| [`@ferro-js/fuzzy`](./packages/fuzzy) | `nucleo-matcher` | `fuse.js`, `minisearch` | Native Helix fuzzy matcher (npm only had WASM wrappers) |
| [`@ferro-js/json-validate`](./packages/json-validate) | `jsonschema` + `serde_json` | `ajv` / `zod` on large JSON payloads | Compiled Rust validator that can validate raw JSON strings before V8 allocates objects |

> Skipped `mrml` (already published as `mrml@2.0.0` on npm) and `typst` (already has `typst-node` / `@mdpdf/mdpdf`).

## Prerequisites

1. **Install Rust** (if not installed yet):
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
2. **Install Node dependencies:**
   ```bash
   pnpm install
   ```

## Build all native addons

```bash
pnpm build
```
