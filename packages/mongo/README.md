# @ferro-js/mongo

High-throughput, multi-threaded MongoDB client with native Rust BSON decoding for Node.js (`mongodb` + `tokio`).

## Install

```bash
npm install @ferro-js/mongo
```

## Usage

```js
import { MongoClient } from '@ferro-js/mongo';

const mongo = await MongoClient.connect('mongodb://127.0.0.1:27017', { maxPoolSize: 32 });
await mongo.insertOne('mydb', 'users', { name: 'Alice', role: 'admin' });
const users = await mongo.find('mydb', 'users', { role: 'admin' }, { limit: 10 });
```

## Behaviour changes in 0.3.0

- Server errors carry a numeric `.code` (`err.code === 11000`, like the Node driver) plus `codeName`, `errorLabels` and `index`; client-side failures use `MONGO_*` string codes.
- `Date`, `BigInt` and `Buffer` filters and documents work (a BigInt used to abort the process); Extended JSON input still works.
- New `resultFormat`: `extended` (default, unchanged shape), `relaxed` or `native`.
- `insertMany` returns `{ insertedCount, insertedIds }` instead of a number.
- `updateOne`/`updateMany` accept `{ upsert, arrayFilters }` and pipeline updates and return `upsertedId`; `findOne` takes `{ sort, projection, skip }`; `find`/`aggregate` take `batchSize` and `maxTimeMs`.
- New: `collection()`, `findCursor`, `replaceOne`, `findOneAndUpdate`/`findOneAndDelete`, `bulkWrite` (MongoDB 8.0+; older servers reject with `MONGO_UNSUPPORTED_SERVER`), `createIndex`/`listIndexes`, `startSession`/`withTransaction`, `close()`, and the connect options `minPoolSize`, `connectTimeoutMs`, `serverSelectionTimeoutMs`.
- `withTransaction` commits when the callback resolves and aborts when it rejects; it does not re-run the callback on `TransientTransactionError` (check `errorLabels`). `findCursor` is not available on session-bound collections.
- `close()` shuts down immediately; `close({ waitForResources: true })` waits for live sessions and cursors.
