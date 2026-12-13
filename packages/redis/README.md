# @ferro-js/redis

[![npm](https://img.shields.io/npm/v/@ferro-js/redis)](https://www.npmjs.com/package/@ferro-js/redis) ![license](https://img.shields.io/npm/l/@ferro-js/redis) ![node](https://img.shields.io/node/v/@ferro-js/redis)

High-throughput, pooled async Redis client & native pipeline engine for Node.js powered by Rust (`deadpool-redis` + `tokio`).

## Install

```bash
npm install @ferro-js/redis
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { RedisClient } from '@ferro-js/redis';

const redis = RedisClient.connect('redis://127.0.0.1:6379', { maxSize: 16 });

await redis.set('session:1', 'alice', 3600);        // optional TTL in seconds
await redis.get('session:1');                       // 'alice' (null when missing)
await redis.incrBy('visits', 1);
await redis.mget(['a', 'b']);                       // [string | null, ...]
await redis.hgetall('user:1');                      // { field: value }
await redis.del(['session:1']);                    // number of keys removed

redis.close();
```

Connections come from a pool shared by all calls, so you can issue many commands concurrently without queueing them yourself. `rediss://` URLs use TLS (`rustls`).

### Any command

```js
await redis.command(['LPUSH', 'queue', 'a', 'b']);
await redis.command(['ZRANGE', 'scores', '0', '-1', 'WITHSCORES']);
```

Replies map naturally to JavaScript (RESP2 and RESP3): integers become numbers (a `BigInt` beyond 2^53), maps become objects, and nested arrays stay arrays. Commands that need a dedicated connection (`SELECT`, `MULTI`/`EXEC`/`WATCH`, `MONITOR`, `SUBSCRIBE`, `AUTH`, `HELLO`, `CLIENT SETNAME`, ...) are rejected with `REDIS_BLOCKED_COMMAND`: use `pipeline({ atomic: true })` and `subscribe()` instead, and put the database number in the URL (`redis://host/2`).

### Pipelines

```js
const [, count, value] = await redis.pipeline([
  ['SET', 'a', '1'],
  ['INCRBY', 'a', '5'],
  ['GET', 'a'],
]);

await redis.pipeline(commands, { atomic: true });        // MULTI/EXEC: all or nothing
const mixed = await redis.pipeline(commands, { ignoreErrors: true }); // failed entries are Error objects
```

By default a failing command rejects the whole call with `commandIndex` of the first failure.

### Rate limiting

```js
const { allowed, count, remaining, resetInSeconds } = await redis.rateLimit(`rl:${ip}`, 100, 60);
if (!allowed) throw new Error(`Try again in ${resetInSeconds}s`);
```

A fixed window of `limit` requests per `windowSeconds`, counted atomically in one Lua script (`EVALSHA`). A key that lost its TTL is given one again.

### Binary data

`getBuffer`, `setBuffer` and `commandBuffer` use `Buffer`s instead of strings. Replies that are not valid UTF-8 make the string methods (`get`, `command`) reject; read those keys with `getBuffer` / `commandBuffer`.

### Scanning keys

```js
const scanner = redis.scan({ pattern: 'user:*', count: 500, keyType: 'hash' });
for (let batch = await scanner.next(); batch; batch = await scanner.next()) {
  console.log(batch);                                  // string[] per SCAN step
}
```

### Pub/Sub

```js
const sub = redis.subscribe(['news'], (err, message) => {
  if (err) return console.error(err);
  console.log(message.channel, message.payload);      // message.pattern for pattern subscriptions
}, ['events:*']);
await sub.ready();                                     // resolves once the subscription is active
await redis.command(['PUBLISH', 'news', 'hello']);
sub.close();
```

A subscription uses its own connection outside the pool.

### Timeouts and TLS

`connectTimeoutMs` (10 s), `responseTimeoutMs` (30 s) and `poolTimeoutMs` (30 s) are all configurable; `0` disables one. Raise or disable `responseTimeoutMs` for blocking commands (`BLPOP`, `XREAD BLOCK`). For `rediss://`, `ca` replaces the bundled roots with your PEM bundle and `useSystemCerts: true` trusts the operating system store (both together trust both).

### Errors

Rejections carry `.code`: the server's error prefix (`WRONGTYPE`, `NOSCRIPT`, ...) or a `REDIS_*` code for client-side problems (`REDIS_TIMEOUT`, `REDIS_CONNECTION`, `REDIS_POOL_TIMEOUT`, `REDIS_BLOCKED_COMMAND`, `REDIS_BINARY`, ...).

### Not supported

Redis Cluster and Sentinel are not supported yet; the client talks to a single endpoint.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface RedisPoolOptions {
  /** Maximum number of pooled connections (default: 16). */
  maxSize?: number
  /** Give up opening a connection after this many ms (default: 10000; 0 disables). */
  connectTimeoutMs?: number
  /**
   * Give up waiting for a reply after this many ms (default: 30000; 0 disables). Raise or
   * disable it for blocking commands such as `BLPOP` / `XREAD BLOCK`.
   */
  responseTimeoutMs?: number
  /** Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables). */
  poolTimeoutMs?: number
  /** PEM-encoded CA certificate(s) for `rediss://`. Replaces the built-in Mozilla roots. */
  ca?: string
  /**
   * For `rediss://`, trust the operating system's certificate store instead of the built-in
   * Mozilla roots (default: false). Combined with `ca`, both are trusted.
   */
  useSystemCerts?: boolean
}
export interface RateLimitResult {
  allowed: boolean
  count: number
  remaining: number
  resetInSeconds: number
}
export interface RedisPipelineOptions {
  /** Run the commands inside `MULTI` / `EXEC` (all or nothing, no interleaving) (default: false). */
  atomic?: boolean
  /**
   * Return a per-command `Error` (with `.code`) in the result array instead of rejecting the
   * whole call when a command fails (default: false).
   */
  ignoreErrors?: boolean
}
export interface RedisScanOptions {
  /** Glob-style `MATCH` pattern (default: all keys). */
  pattern?: string
  /** `COUNT` hint: roughly how many keys the server examines per step (default: 100). */
  count?: number
  /** Only return keys of this type (`string`, `hash`, `list`, `set`, `zset`, `stream`). */
  keyType?: string
}
export interface RedisMessage {
  channel: string
  /** The matching pattern, for `patterns` subscriptions. */
  pattern?: string
  payload: string
}
/**
 * Multi-threaded pooled async Redis client (`redis://` & TLS `rediss://`) backed by a
 * `deadpool` pool of multiplexed `tokio` connections, with native pipelining and atomic Lua rate
 * limiting. Add `?protocol=resp3` to the URL for RESP3 replies (maps, sets, doubles, booleans).
 *
 * Failed calls reject with an `Error` whose `.code` is the Redis error code (`WRONGTYPE`,
 * `NOAUTH`, `BUSY`, ...) or a `REDIS_*` code (`REDIS_TIMEOUT`, `REDIS_POOL_TIMEOUT`,
 * `REDIS_CONNECTION`, `REDIS_BLOCKED_COMMAND`, `REDIS_BINARY`, ...).
 */
export declare class RedisClient {
  /** Create a pooled Redis client from a `redis://` or `rediss://` URL. */
  static connect(url: string, options?: RedisPoolOptions | undefined | null): RedisClient
  ping(): Promise<string>
  get(key: string): Promise<string | null>
  /** Like `get`, but returns the raw bytes (for binary or non-UTF-8 values). */
  getBuffer(key: string): Promise<Buffer | null>
  set(key: string, value: string, ttlSeconds?: number | undefined | null): Promise<void>
  /** Like `set`, but stores raw bytes. */
  setBuffer(key: string, value: Buffer, ttlSeconds?: number | undefined | null): Promise<void>
  del(keys: Array<string>): Promise<number>
  exists(key: string): Promise<boolean>
  expire(key: string, seconds: number): Promise<boolean>
  ttl(key: string): Promise<number>
  mget(keys: Array<string>): Promise<Array<string | null>>
  incrBy(key: string, delta: number): Promise<number>
  hgetall(key: string): Promise<Record<string, string>>
  /**
   * Atomic single-round-trip fixed-window rate limiter implemented via Lua in Redis (cached
   * on the server with `EVALSHA`).
   */
  rateLimit(key: string, limit: number, windowSeconds: number): Promise<RateLimitResult>
  /**
   * Execute any raw Redis command (e.g. `["HSET", "user:1", "name", "Alice"]`). Commands that
   * change per-connection state (`SELECT`, `MULTI`, `WATCH`, `SUBSCRIBE`, `MONITOR`, `AUTH`,
   * `CLIENT SETNAME`, ...) are rejected with `REDIS_BLOCKED_COMMAND`. Values that are not valid
   * UTF-8 reject with `REDIS_BINARY`; use `commandBuffer` for those.
   */
  command(args: Array<string>): Promise<any>
  /** Like `command`, but arguments may be Buffers and string replies come back as Buffers. */
  commandBuffer(args: Array<string | Buffer>): Promise<any>
  /**
   * Execute a batch of commands in a single network round trip. By default the first failing
   * command rejects the call (`commandIndex` tells which); with `ignoreErrors` failures appear
   * as `Error` objects in the result array. With `atomic` the batch runs in `MULTI`/`EXEC`.
   */
  pipeline(commands: Array<Array<string>>, options?: RedisPipelineOptions | undefined | null): Promise<any[]>
  /**
   * Iterate keys with `SCAN` without loading them all at once: call `next()` until it resolves
   * to `null`. Batches may be empty and may repeat a key (SCAN guarantees).
   */
  scan(options?: RedisScanOptions | undefined | null): RedisScanner
  /**
   * Subscribe to channels (and optionally glob `patterns`) on a dedicated connection. The
   * callback gets `(err, message)`; an `err` means the subscription connection was lost and no
   * more messages will arrive. `await subscription.ready()` to know SUBSCRIBE was confirmed, and
   * call `subscription.close()` to stop (the process stays alive while a subscription is open).
   */
  subscribe(channels: Array<string>, callback: (err: Error | null, message: RedisMessage) => void, patterns?: Array<string> | undefined | null): RedisSubscription
  /** Close the connection pool and release idle connections. */
  close(): void
}
/** An active pub/sub subscription (see `RedisClient.subscribe`). */
export declare class RedisSubscription {
  /** Resolves once the server confirmed every SUBSCRIBE / PSUBSCRIBE; rejects if it failed. */
  ready(): Promise<void>
  /** Stop the subscription and release its connection. */
  close(): void
}
/** Cursor over `SCAN` results (see `RedisClient.scan`). */
export declare class RedisScanner {
  /** The next batch of keys, or `null` when the scan is complete. */
  next(): Promise<string[] | null>
}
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

## License

MIT
