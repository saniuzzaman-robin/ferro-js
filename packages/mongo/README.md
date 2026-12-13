# @ferro-js/mongo

[![npm](https://img.shields.io/npm/v/@ferro-js/mongo)](https://www.npmjs.com/package/@ferro-js/mongo) ![license](https://img.shields.io/npm/l/@ferro-js/mongo) ![node](https://img.shields.io/node/v/@ferro-js/mongo)

High-throughput, multi-threaded MongoDB client with native Rust BSON decoding for Node.js (`mongodb` + `tokio`).

## Install

```bash
npm install @ferro-js/mongo
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { MongoClient } from '@ferro-js/mongo';

const mongo = await MongoClient.connect('mongodb://127.0.0.1:27017', { maxPoolSize: 32 });

await mongo.insertOne('mydb', 'users', { name: 'Alice', role: 'admin', createdAt: new Date() });
const admins = await mongo.find('mydb', 'users', { role: 'admin' }, { sort: { name: 1 }, limit: 10 });
await mongo.updateOne('mydb', 'users', { name: 'Alice' }, { $set: { role: 'owner' } });
await mongo.deleteMany('mydb', 'users', { role: 'guest' });

await mongo.close();
```

Every method takes the database and collection name first. To avoid repeating them, take a handle:

```js
const users = mongo.collection('mydb', 'users');
await users.findOne({ name: 'Alice' }, { projection: { _id: 0, name: 1 } });
await users.countDocuments({ role: 'admin' });
```

The handle has the same methods without the first two arguments, and adds the ones below.

### Values and result formats

`Date`, `BigInt`, `Buffer` and [MongoDB Extended JSON](https://www.mongodb.com/docs/manual/reference/mongodb-extended-json/) (`{ $oid: '...' }`, `{ $date: ... }`) are accepted in filters and documents. Documents come back in the format you choose when connecting:

| `resultFormat` | `ObjectId` | `Date` | Binary |
| --- | --- | --- | --- |
| `'extended'` (default) | `{ $oid: '...' }` | `{ $date: { $numberLong: '...' } }` | array of byte values |
| `'relaxed'` | `{ $oid: '...' }` | `{ $date: '2026-01-01T00:00:00Z' }` | `{ $binary: { base64, subType } }` |
| `'native'` | hex `string` | `Date` | `Buffer` |

In every format 64-bit integers are numbers, or `BigInt` when they do not fit in 2^53.

```js
const mongo = await MongoClient.connect(uri, { resultFormat: 'native' });
```

### Updates, upserts and atomic find-and-modify

```js
await users.updateOne({ email }, { $setOnInsert: { createdAt: new Date() }, $inc: { logins: 1 } }, { upsert: true });
await users.updateMany({}, [{ $set: { name: { $toLower: '$name' } } }]);           // pipeline update
await users.replaceOne({ _id }, { name: 'New' });
const before = await users.findOneAndUpdate({ _id }, { $inc: { n: 1 } }, { returnDocument: 'after', upsert: true });
await users.findOneAndDelete({ _id }, { sort: { createdAt: 1 } });
```

Update results are `{ matchedCount, modifiedCount, upsertedId? }`; `insertMany` returns `{ insertedCount, insertedIds }`.

### Streaming large results

```js
const cursor = await users.findCursor({}, { sort: { _id: 1 }, batchSize: 500 });
for (let doc = await cursor.next(); doc; doc = await cursor.next()) handle(doc);
await cursor.close();      // or: const firstTen = await cursor.toArray(10)
```

### Bulk writes (MongoDB 8.0+)

```js
const res = await users.bulkWrite(
  [
    { insertOne: { document: { k: 1 } } },
    { updateOne: { filter: { k: 2 }, update: { $set: { v: 1 } }, upsert: true } },
    { deleteMany: { filter: { k: { $gt: 10 } } } },
  ],
  { ordered: false },
);
```

Supported operations are `insertOne`, `updateOne`, `updateMany`, `replaceOne`, `deleteOne` and `deleteMany`. Servers older than 8.0 reject with `MONGO_UNSUPPORTED_SERVER`; use the individual methods there.

### Indexes and aggregation

```js
await users.createIndex({ email: 1 }, { unique: true, name: 'email_unique' });
await users.createIndex({ createdAt: 1 }, { expireAfterSeconds: 86400 });          // TTL index
await users.listIndexes();
await users.aggregate([{ $group: { _id: '$role', n: { $sum: 1 } } }], { maxTimeMs: 5000 });
```

### Transactions

Transactions need a replica set or sharded cluster.

```js
await mongo.withTransaction(async (session) => {
  const accounts = session.collection('bank', 'accounts');
  await accounts.updateOne({ _id: 1 }, { $inc: { balance: -50 } });
  await accounts.updateOne({ _id: 2 }, { $inc: { balance: 50 } });
});   // commits when the callback resolves, aborts and re-throws when it rejects
```

`withTransaction` re-runs the callback when it (or the commit) fails with a `TransientTransactionError`, for up to 120 seconds, like the official drivers, so the callback must be safe to run more than once. When it finally rejects, the error keeps its `.code` and `.errorLabels`. For manual control use `startSession()` with `startTransaction()`, `commitTransaction()` and `abortTransaction()`. Cursors (`findCursor`) are not available on session-bound collections.

### Errors

Server errors carry the numeric code as `.code`, like the official driver (`err.code === 11000` for a duplicate key), plus `codeName`, `errorLabels` (comma separated) and `index` (for bulk writes). Client-side failures use `MONGO_*` string codes such as `MONGO_INVALID_ARGUMENT` and `MONGO_SERVER_SELECTION`.

### Closing

`close()` shuts the client down immediately. Pass `{ waitForResources: true }` to wait for open sessions and cursors first (they are only released when garbage collected, so this can wait for a long time).

Not covered: `mongodb+srv://` and auth mechanisms beyond what the connection string passes to the driver have not been exercised by the test suite.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface MongoFindOptions {
  limit?: number
  skip?: number
  sort?: Record<string, any>
  projection?: Record<string, any>
  /** Documents per network batch (cursor `getMore` size). */
  batchSize?: number
  /** Server-side time limit for the operation, in ms. */
  maxTimeMs?: number
}
export interface MongoFindOneOptions {
  sort?: Record<string, any>
  projection?: Record<string, any>
  skip?: number
  maxTimeMs?: number
}
export interface MongoAggregateOptions {
  batchSize?: number
  maxTimeMs?: number
  /** Let stages spill to disk beyond the 100 MB memory limit. */
  allowDiskUse?: boolean
}
export interface MongoUpdateOptions {
  /** Insert a document when nothing matches (`upsertedId` is then set). */
  upsert?: boolean
  arrayFilters?: Array<Record<string, any>>
}
export interface MongoUpdateResult {
  matchedCount: number
  modifiedCount: number
  /** The `_id` of the inserted document for upserts (in the configured `resultFormat`). */
  upsertedId?: any
}
export interface MongoInsertManyResult {
  insertedCount: number
  /** `_id`s in the order of the input documents. */
  insertedIds: any[]
}
export interface MongoFindOneAndOptions {
  upsert?: boolean
  /** `"before"` (default) or `"after"`: which version of the document to return. */
  returnDocument?: 'before' | 'after'
  sort?: Record<string, any>
  projection?: Record<string, any>
  arrayFilters?: Array<Record<string, any>>
  maxTimeMs?: number
}
export interface MongoBulkWriteOptions {
  /** Stop at the first failing operation (default: true). Requires MongoDB 8.0 or later. */
  ordered?: boolean
}
export interface MongoBulkWriteResult {
  insertedCount: number
  matchedCount: number
  modifiedCount: number
  deletedCount: number
  upsertedCount: number
  /** `{ [operationIndex]: _id }` for upserts. */
  upsertedIds: Record<string, any>
}
export interface MongoIndexOptions {
  name?: string
  unique?: boolean
  sparse?: boolean
  /** TTL index: delete documents this many seconds after the indexed date. */
  expireAfterSeconds?: number
  partialFilterExpression?: Record<string, any>
}
export interface MongoConnectOptions {
  appName?: string
  maxPoolSize?: number
  minPoolSize?: number
  /** Give up opening a connection after this many ms (driver default: 10000). */
  connectTimeoutMs?: number
  /** Give up finding a suitable server after this many ms (driver default: 30000). */
  serverSelectionTimeoutMs?: number
  /**
   * How documents are returned: `"extended"` (default; Extended JSON such as
   * `{ "$oid": "..." }` and `{ "$date": { "$numberLong": "..." } }`), `"relaxed"` (dates as ISO
   * strings) or `"native"` (`ObjectId` as hex string, `Date`, `Buffer`, `BigInt` for large int64).
   */
  resultFormat?: 'extended' | 'relaxed' | 'native'
}
export interface MongoCloseOptions {
  /** Wait until every session and cursor object has been garbage collected or closed (default: false). */
  waitForResources?: boolean
}
/**
 * Multi-threaded native MongoDB client backed by the official Rust `mongodb` driver + `tokio`.
 *
 * Inputs may contain `Date`, `BigInt`, `Buffer` and Extended JSON (`{ "$oid": "..." }`); results
 * follow `resultFormat`. Failed calls reject with an `Error` whose `.code` is the server's
 * numeric code (`11000` = duplicate key) plus `codeName` / `errorLabels`, or a `MONGO_*` string
 * code for client-side failures. Use `collection(db, name)` for the full per-collection API.
 */
export declare class MongoClient {
  /** Connect to a MongoDB cluster using a `mongodb://` or `mongodb+srv://` URI. */
  static connect(uri: string, options?: MongoConnectOptions | undefined | null): Promise<MongoClient>
  ping(dbName?: string | undefined | null): Promise<boolean>
  /** A handle for one collection with the full API (cursors, bulk writes, indexes, ...). */
  collection(dbName: string, collectionName: string): MongoCollection
  find(dbName: string, collectionName: string, filter?: Record<string, any> | undefined | null, options?: MongoFindOptions | undefined | null): Promise<any[]>
  findOne(dbName: string, collectionName: string, filter?: Record<string, any> | undefined | null, options?: MongoFindOneOptions | undefined | null): Promise<any | null>
  /** Insert one document and return its `_id`. */
  insertOne(dbName: string, collectionName: string, document: Record<string, any>): Promise<any>
  insertMany(dbName: string, collectionName: string, documents: Array<Record<string, any>>): Promise<MongoInsertManyResult>
  updateOne(dbName: string, collectionName: string, filter: Record<string, any>, update: Record<string, any> | Array<Record<string, any>>, options?: MongoUpdateOptions | undefined | null): Promise<MongoUpdateResult>
  updateMany(dbName: string, collectionName: string, filter: Record<string, any>, update: Record<string, any> | Array<Record<string, any>>, options?: MongoUpdateOptions | undefined | null): Promise<MongoUpdateResult>
  deleteOne(dbName: string, collectionName: string, filter: Record<string, any>): Promise<number>
  deleteMany(dbName: string, collectionName: string, filter: Record<string, any>): Promise<number>
  countDocuments(dbName: string, collectionName: string, filter?: Record<string, any> | undefined | null): Promise<number>
  aggregate(dbName: string, collectionName: string, pipeline: Array<Record<string, any>>, options?: MongoAggregateOptions | undefined | null): Promise<any[]>
  /**
   * Start a session for causal consistency or multi-document transactions; use
   * `session.collection(db, name)` for operations inside it.
   */
  startSession(): Promise<MongoSession>
  /**
   * Run `callback(session)` inside a transaction: committed when the returned promise resolves
   * (the commit is retried when its outcome is unknown), aborted when it rejects or throws (the
   * error is re-thrown). Like the official drivers' helper, the callback is re-run on a
   * `TransientTransactionError` (also when the commit fails with one) for up to 120 seconds, so
   * it must be safe to run more than once.
   */
  withTransaction(callback: (session: MongoSession) => Promise<any> | any): Promise<any>
  /**
   * Close all connections and stop background monitoring. By default this does **not** wait for
   * open sessions / cursors (JS objects that live until garbage collection, so waiting could
   * block forever): abort or commit transactions and `close()` cursors first. Pass
   * `{ waitForResources: true }` to wait for them to be released instead.
   */
  close(options?: MongoCloseOptions | undefined | null): Promise<void>
}
/** A MongoDB session, optionally with an open transaction (see `MongoClient.startSession`). */
export declare class MongoSession {
  /** A collection handle whose operations run in this session (and its transaction). */
  collection(dbName: string, collectionName: string): MongoCollection
  startTransaction(): Promise<void>
  commitTransaction(): Promise<void>
  abortTransaction(): Promise<void>
}
/** One collection (see `MongoClient.collection` / `MongoSession.collection`). */
export declare class MongoCollection {
  find(filter?: Record<string, any> | undefined | null, options?: MongoFindOptions | undefined | null): Promise<any[]>
  /**
   * Like `find`, but streams: call `next()` on the returned cursor instead of loading every
   * document at once. Not available on session-bound collections.
   */
  findCursor(filter?: Record<string, any> | undefined | null, options?: MongoFindOptions | undefined | null): Promise<MongoCursor>
  findOne(filter?: Record<string, any> | undefined | null, options?: MongoFindOneOptions | undefined | null): Promise<any | null>
  insertOne(document: Record<string, any>): Promise<any>
  insertMany(documents: Array<Record<string, any>>): Promise<MongoInsertManyResult>
  updateOne(filter: Record<string, any>, update: Record<string, any> | Array<Record<string, any>>, options?: MongoUpdateOptions | undefined | null): Promise<MongoUpdateResult>
  updateMany(filter: Record<string, any>, update: Record<string, any> | Array<Record<string, any>>, options?: MongoUpdateOptions | undefined | null): Promise<MongoUpdateResult>
  /** Replace the whole matching document (no update operators allowed in `replacement`). */
  replaceOne(filter: Record<string, any>, replacement: Record<string, any>, options?: MongoUpdateOptions | undefined | null): Promise<MongoUpdateResult>
  /**
   * Atomically update one document and return it (the version before the update unless
   * `returnDocument: "after"`), or `null` when nothing matched.
   */
  findOneAndUpdate(filter: Record<string, any>, update: Record<string, any> | Array<Record<string, any>>, options?: MongoFindOneAndOptions | undefined | null): Promise<any | null>
  findOneAndDelete(filter: Record<string, any>, options?: MongoFindOneOptions | undefined | null): Promise<any | null>
  deleteOne(filter: Record<string, any>): Promise<number>
  deleteMany(filter: Record<string, any>): Promise<number>
  countDocuments(filter?: Record<string, any> | undefined | null): Promise<number>
  aggregate(pipeline: Array<Record<string, any>>, options?: MongoAggregateOptions | undefined | null): Promise<any[]>
  /**
   * Run mixed write operations in order. Each operation is an object with one key:
   * `{ insertOne: { document } }`, `{ updateOne: { filter, update, upsert? } }`,
   * `{ updateMany: ... }`, `{ replaceOne: { filter, replacement, upsert? } }`,
   * `{ deleteOne: { filter } }` or `{ deleteMany: { filter } }`. A failing operation rejects
   * with its server code and `index`; earlier operations stay applied unless inside a transaction.
   */
  bulkWrite(operations: Array<Record<string, any>>, options?: MongoBulkWriteOptions | undefined | null): Promise<MongoBulkWriteResult>
  /** Create an index and return its name. */
  createIndex(keys: Record<string, 1 | -1 | string>, options?: MongoIndexOptions | undefined | null): Promise<string>
  listIndexes(): Promise<any[]>
}
/** A streaming cursor over `find` results (see `MongoCollection.findCursor`). */
export declare class MongoCursor {
  /** The next document, or `null` when the cursor is exhausted (or closed). */
  next(): Promise<any | null>
  /** Read up to `limit` more documents (all remaining ones by default) and exhaust the cursor. */
  toArray(limit?: number | undefined | null): Promise<any[]>
  /** Release the server-side cursor. */
  close(): Promise<void>
}
```

## Behaviour changes in 0.3.0

- Server errors carry a numeric `.code` (`err.code === 11000`, like the Node driver) plus `codeName`, `errorLabels` and `index`; client-side failures use `MONGO_*` string codes.
- `Date`, `BigInt` and `Buffer` filters and documents work (a BigInt used to abort the process); Extended JSON input still works.
- New `resultFormat`: `extended` (default, unchanged shape), `relaxed` or `native`.
- `insertMany` returns `{ insertedCount, insertedIds }` instead of a number.
- `updateOne`/`updateMany` accept `{ upsert, arrayFilters }` and pipeline updates and return `upsertedId`; `findOne` takes `{ sort, projection, skip }`; `find`/`aggregate` take `batchSize` and `maxTimeMs`.
- New: `collection()`, `findCursor`, `replaceOne`, `findOneAndUpdate`/`findOneAndDelete`, `bulkWrite` (MongoDB 8.0+; older servers reject with `MONGO_UNSUPPORTED_SERVER`), `createIndex`/`listIndexes`, `startSession`/`withTransaction`, `close()`, and the connect options `minPoolSize`, `connectTimeoutMs`, `serverSelectionTimeoutMs`.
- `withTransaction` commits when the callback resolves and aborts when it rejects; it re-runs the callback on `TransientTransactionError` for up to 120 seconds. `findCursor` is not available on session-bound collections.
- `close()` shuts down immediately; `close({ waitForResources: true })` waits for live sessions and cursors.

## License

MIT
