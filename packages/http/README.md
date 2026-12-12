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
