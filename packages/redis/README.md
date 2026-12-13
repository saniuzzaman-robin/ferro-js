# @ferro-js/redis

High-throughput, pooled async Redis client & native pipeline engine for Node.js powered by Rust (`deadpool-redis` + `tokio`).

## Install

```bash
npm install @ferro-js/redis
```

## Usage

```js
import { RedisClient } from '@ferro-js/redis';

const redis = RedisClient.connect('redis://127.0.0.1:6379', { maxSize: 16 });
await redis.set('hello', 'world', 60);
const val = await redis.get('hello');

// Execute a batch of commands in one network round-trip:
const results = await redis.pipeline([
  ['SET', 'a', '1'],
  ['INCRBY', 'a', '5'],
  ['GET', 'a'],
]);
```

## Behaviour changes in 0.3.0

- Errors carry `.code`: the server's code (`WRONGTYPE`, ...) or `REDIS_*`.
- `command()` rejects `SELECT`, `MULTI`/`EXEC`/`WATCH`, `MONITOR`, `SUBSCRIBE`, `AUTH`, `HELLO` and `CLIENT SETNAME` (`REDIS_BLOCKED_COMMAND`); they cannot work on a shared pool. Use `subscribe()` and `pipeline({ atomic: true })`.
- `pipeline` rejects with `commandIndex` of the first failing command; `{ ignoreErrors: true }` returns `Error` objects per entry.
- `rateLimit` re-arms a missing TTL and runs through `EVALSHA`.
- New defaults: `maxSize` 16, connect timeout 10s, response timeout 30s (raise or disable it for blocking commands such as `BLPOP`), pool wait 30s.
- `rediss://` used to panic (no TLS crypto provider); it works now. `ca` replaces the built-in roots; add `useSystemCerts` to also trust the OS store.
- Replies that are not UTF-8 reject with `REDIS_BINARY`; use `getBuffer` / `commandBuffer`. `hgetall` returns an unordered map.
- New: `getBuffer`, `setBuffer`, `commandBuffer`, `scan()`, `subscribe()`.
- Not supported (backlog): Redis Cluster and Sentinel.
