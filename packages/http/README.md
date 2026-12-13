# @ferro-js/http

[![npm](https://img.shields.io/npm/v/@ferro-js/http)](https://www.npmjs.com/package/@ferro-js/http) ![license](https://img.shields.io/npm/l/@ferro-js/http) ![node](https://img.shields.io/node/v/@ferro-js/http)

High-throughput, multi-threaded HTTP/1.1 + HTTP/2 client & parallel batch requester for Node.js powered by Rust (`reqwest` + `tokio` + `rustls`).

## Install

```bash
npm install @ferro-js/http
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { HttpClient } from '@ferro-js/http';

const client = new HttpClient({
  baseUrl: 'https://api.example.com',
  timeoutMs: 10_000,
  headers: { authorization: `Bearer ${token}` },
  retries: 2,
});

const res = await client.get('/users');
console.log(res.status, res.ok, res.body.toString('utf8'));

const created = await client.postJson('/users', { name: 'Alice' });
console.log(created.status, created.data);          // data is the parsed JSON
```

Every method returns a promise of `{ status, ok, url, headers, setCookies, body }` (`body` is a `Buffer`); the `*Json` variants return `data` (the parsed body) instead of `body`. `setCookies` keeps every `Set-Cookie` header separately, which a plain header object cannot do.

### Requests

```js
await client.request({
  method: 'PATCH',
  url: '/users/1',
  query: { notify: 'false' },                        // merged into the URL and URL-encoded
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify({ name: 'Bob' }),             // string, or `bodyBuffer: Buffer` for binary
  timeoutMs: 5_000,                                  // per-request override
  maxResponseBytes: 1_000_000,
  retries: 0,
});

await client.post('/upload', fs.readFileSync('photo.png'), { 'content-type': 'image/png' });
```

`get`, `post`, `put`, `patch` and `delete` are shorthands for `request`; `getJson` and `postJson` add JSON encoding and parsing. `requestJson` returns `data: null` for an empty or `204` body and rejects with `HTTP_JSON_PARSE` (and `.status`) when the body is not JSON.

### Parallel batches

`requestBatch` fans requests out across Tokio worker threads, off the Node event loop, and always resolves with one result per request, in order. A failing request does not reject the batch:

```js
const results = await client.requestBatch(urls.map((url) => ({ url })), { concurrency: 64 });
for (const r of results) {
  if (r.response) console.log(r.index, r.response.status);
  else console.error(r.index, r.code, r.error);        // e.g. HTTP_TIMEOUT
}
```

### Cancellation

```js
const controller = new AbortController();
const pending = client.request({ url: '/slow', signal: controller.signal });
controller.abort();
await pending.catch((e) => console.log(e.code));       // 'ABORT_ERR'
```

### Retries

`retries` (default 0) retries network errors and `429/502/503/504` with exponential backoff starting at `retryDelayMs` (200 ms) and capped by `maxRetryDelayMs` (30 s). A `Retry-After` header in seconds is honoured. Only idempotent methods (`GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE`, `TRACE`) are retried once the request may have reached the server; connection failures are always retried. Set `retryNonIdempotent: true` for `POST`/`PATCH` endpoints that use idempotency keys.

### Safety

- Response bodies are limited to 50 MB by default (`maxResponseBytes`; `0` disables the limit).
- `restrictToBaseOrigin: true` rejects absolute URLs on other origins and stops following redirects that leave the base URL, which prevents SSRF through user-supplied paths. It requires `baseUrl`.
- Error messages contain only `scheme://host/path`; credentials, query strings and fragments are redacted.
- TLS uses `rustls` with the bundled Mozilla roots. Add your own with `ca` (PEM) or trust the operating system store with `useSystemCerts: true`. Route traffic through a proxy with `proxy: 'http://proxy:8080'`.

### Errors

Failures reject with an `Error` whose `.code` is one of `HTTP_TIMEOUT`, `HTTP_CONNECT`, `HTTP_REQUEST`, `HTTP_REDIRECT`, `HTTP_MAX_RESPONSE_BYTES`, `HTTP_ORIGIN_RESTRICTED`, `HTTP_JSON_PARSE`, `ABORT_ERR`, or an input error such as `HTTP_INVALID_URL`, `HTTP_INVALID_HEADER`, `HTTP_INVALID_METHOD`, `HTTP_BODY` and `HTTP_PARAM`. Invalid input rejects too; nothing throws synchronously from a request method.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface HttpClientOptions {
  /** Base URL prepended to relative request paths (e.g. `"https://api.example.com"`). */
  baseUrl?: string
  /**
   * Reject absolute request URLs (and stop following redirects) that leave the `baseUrl`
   * origin, so a caller-supplied URL cannot send your default headers elsewhere (default: false).
   * Requires `baseUrl`.
   */
  restrictToBaseOrigin?: boolean
  /** Default request timeout in milliseconds (default: 30000). */
  timeoutMs?: number
  /** TCP + TLS connect timeout in milliseconds (default: 10000). */
  connectTimeoutMs?: number
  /** Default headers sent with every request. */
  headers?: Record<string, string>
  /** Max idle keep-alive connections per host (default: 32). */
  poolMaxIdlePerHost?: number
  /** Follow HTTP redirects (default: true). */
  followRedirects?: boolean
  /** Default User-Agent header. */
  userAgent?: string
  /** Maximum response body size in bytes (default: 52428800 = 50 MB; 0 disables the limit). */
  maxResponseBytes?: number
  /**
   * Default number of automatic retries on network errors or 429/502/503/504 (default: 0).
   * Only idempotent methods (GET, HEAD, OPTIONS, PUT, DELETE, TRACE) are retried after the
   * request may have reached the server unless `retryNonIdempotent` is set; connection
   * failures are always retried.
   */
  retries?: number
  /**
   * Also retry POST/PATCH after a timeout or a 429/502/503/504 response (default: false).
   * Only enable this when the endpoint is idempotent (e.g. uses idempotency keys).
   */
  retryNonIdempotent?: boolean
  /** Base exponential backoff delay in ms between retries (default: 200). */
  retryDelayMs?: number
  /** Upper bound for any retry wait, including a server's `Retry-After` (default: 30000). */
  maxRetryDelayMs?: number
  /** Send all requests through this proxy (`http://`, `https://`; credentials may be embedded). */
  proxy?: string
  /** PEM-encoded CA certificate(s) to trust in addition to the built-in roots. */
  ca?: string
  /** Also trust the operating system's certificate store (default: false). */
  useSystemCerts?: boolean
}
export interface HttpRequestOptions {
  method?: string
  url: string
  /** Query parameters appended to the URL (existing query parameters are kept). */
  query?: Record<string, string>
  headers?: Record<string, string>
  /** Raw string or JSON body. */
  body?: string
  /** Raw binary body (takes precedence over `body` if both are set). */
  bodyBuffer?: Buffer
  /** Per-request timeout override in milliseconds. */
  timeoutMs?: number
  /** Per-request max response body bytes override (0 disables the limit). */
  maxResponseBytes?: number
  /** Per-request retry count override. */
  retries?: number
  /**
   * Cancel the request when this `AbortSignal` aborts; the promise rejects with
   * `code: "ABORT_ERR"`, `name: "AbortError"`.
   */
  signal?: AbortSignal
}
export interface HttpResponse {
  status: number
  ok: boolean
  url: string
  headers: Record<string, string>
  /** Preserves multiple `Set-Cookie` headers without losing values. */
  setCookies: Array<string>
  body: Buffer
}
export interface HttpJsonResponse {
  status: number
  ok: boolean
  url: string
  headers: Record<string, string>
  setCookies: Array<string>
  /** The parsed body, or `null` for an empty body / `204 No Content`. */
  data: any
}
export interface BatchOptions {
  /** Max concurrent in-flight requests across Tokio worker threads (default: 32, max: 1024). */
  concurrency?: number
}
export interface BatchItemResult {
  index: number
  response?: HttpResponse
  error?: string
  /** Error code (`HTTP_TIMEOUT`, `HTTP_CONNECT`, `ABORT_ERR`, ...) when `error` is set. */
  code?: string
}
/**
 * Pooled, multi-threaded HTTP/1.1 + HTTP/2 client backed by `reqwest`, `rustls`, and `tokio`.
 * TLS, compression (gzip/brotli/deflate/zstd), retries, JSON parsing, and connection pooling
 * all execute off Node's event loop across Tokio worker threads.
 *
 * Failed calls reject with an `Error` carrying a `.code`: `HTTP_TIMEOUT`, `HTTP_CONNECT`,
 * `HTTP_REQUEST`, `HTTP_MAX_RESPONSE_BYTES`, `HTTP_JSON_PARSE` (with `.status`),
 * `HTTP_INVALID_URL`, `HTTP_ORIGIN_RESTRICTED`, `ABORT_ERR`, ... URLs in messages never include
 * credentials or query strings. Non-2xx statuses are not errors: check `ok` / `status`.
 */
export declare class HttpClient {
  constructor(options?: HttpClientOptions | undefined | null)
  request(options: HttpRequestOptions): Promise<HttpResponse>
  /**
   * Execute an HTTP request and parse the JSON response directly in Rust off Node's event loop.
   * An empty body or `204` resolves with `data: null`; invalid JSON rejects with
   * `HTTP_JSON_PARSE` and the HTTP status.
   */
  requestJson(options: HttpRequestOptions): Promise<HttpJsonResponse>
  get(url: string, headers?: Record<string, string> | undefined | null): Promise<HttpResponse>
  getJson(url: string, headers?: Record<string, string> | undefined | null): Promise<HttpJsonResponse>
  post(url: string, body?: string | Buffer | undefined | null, headers?: Record<string, string> | undefined | null): Promise<HttpResponse>
  postJson(url: string, body: any, headers?: Record<string, string> | undefined | null): Promise<HttpJsonResponse>
  put(url: string, body?: string | Buffer | undefined | null, headers?: Record<string, string> | undefined | null): Promise<HttpResponse>
  patch(url: string, body?: string | Buffer | undefined | null, headers?: Record<string, string> | undefined | null): Promise<HttpResponse>
  delete(url: string, headers?: Record<string, string> | undefined | null): Promise<HttpResponse>
  /**
   * Execute a batch of HTTP requests in parallel across Tokio's multi-threaded worker pool
   * with bounded concurrency, preserving input order in the returned array. Each item can carry
   * its own `signal`; failures are reported per item (`error`, `code`) and never reject the batch.
   */
  requestBatch(requests: Array<HttpRequestOptions>, options?: BatchOptions | undefined | null): Promise<Array<BatchItemResult>>
}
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

## License

MIT
