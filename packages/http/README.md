# @ferro-js/http

High-throughput, multi-threaded HTTP/1.1 + HTTP/2 client & parallel batch requester for Node.js powered by Rust (`reqwest` + `tokio` + `rustls`).

## Install

```bash
npm install @ferro-js/http
```

## Usage

```js
import { HttpClient } from '@ferro-js/http';

const client = new HttpClient({
  baseUrl: 'https://api.example.com',
  timeoutMs: 10_000,
});

const res = await client.get('/users');
console.log(res.status, res.body.toString('utf8'));

// Multi-threaded parallel fan-out off Node's event loop:
const batch = await client.requestBatch(
  [{ url: '/users/1' }, { url: '/users/2' }, { url: '/users/3' }],
  { concurrency: 32 },
);
```

## Behaviour changes in 0.3.0

- `maxResponseBytes` defaults to 50 MB; `0` means unlimited (it used to be an error).
- POST/PATCH are no longer retried after a timeout or a 429/502/503/504 unless `retryNonIdempotent: true`; connect failures are still retried. `Retry-After` (seconds) is honoured up to `maxRetryDelayMs` (30s).
- Headers that differ only by case are merged; true duplicates throw `HTTP_INVALID_HEADER`.
- `requestJson` returns `data: null` for empty and 204 bodies; a parse failure rejects `HTTP_JSON_PARSE` with `.status`.
- Error messages contain only `scheme://host/path`, never credentials, query or fragment.
- Non-UTF-8 header values are decoded as Latin-1 instead of dropped.
- Bad input rejects (never throws synchronously); `BatchItemResult.code` carries the error code.
- New: `signal` (AbortSignal), `query`, `proxy`, `ca`, `useSystemCerts`, `restrictToBaseOrigin`, and Buffer bodies for `post`/`put`/`patch`.
- A very long-lived `AbortSignal` shared by many requests accumulates one small listener per request.
