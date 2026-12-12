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
