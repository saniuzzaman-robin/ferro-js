# @ferro-js/pg

[![npm](https://img.shields.io/npm/v/@ferro-js/pg)](https://www.npmjs.com/package/@ferro-js/pg) ![license](https://img.shields.io/npm/l/@ferro-js/pg) ![node](https://img.shields.io/node/v/@ferro-js/pg)

High-throughput, multi-threaded pooled PostgreSQL client with prepared-statement caching & parallel batch execution for Node.js powered by Rust (`tokio-postgres` + `deadpool-postgres`).

## Install

```bash
npm install @ferro-js/pg
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { PgPool } from '@ferro-js/pg';

const db = PgPool.connect('postgres://user:pass@127.0.0.1:5432/mydb', { maxSize: 16 });

const { rows, rowCount } = await db.query(
  'SELECT id, email FROM users WHERE active = $1 LIMIT $2',
  [true, 20],
);

const deleted = await db.execute('DELETE FROM sessions WHERE expires_at < now()'); // affected rows

db.close();
```

Queries use the binary protocol and a per-connection prepared-statement cache (`statementCacheSize`, default 512). Parameters are bound, never interpolated, so use `$1`, `$2`, ... for every value.

### Transactions

Run a fixed list of statements atomically:

```js
await db.transaction([
  { sql: 'UPDATE accounts SET balance = balance - $1 WHERE id = $2', params: [50, 1] },
  { sql: 'UPDATE accounts SET balance = balance + $1 WHERE id = $2', params: [50, 2] },
]);
```

Or hold one connection and decide as you go with `begin()`:

```js
const tx = await db.begin();
try {
  const { rows } = await tx.query('SELECT balance FROM accounts WHERE id = $1 FOR UPDATE', [1]);
  if (rows[0].balance < 50) throw new Error('insufficient funds');
  await tx.execute('UPDATE accounts SET balance = balance - 50 WHERE id = $1', [1]);
  await tx.commit();
} catch (e) {
  await tx.rollback();
  throw e;
}
```

A transaction that is neither committed nor rolled back discards its connection instead of returning it to the pool.

### Running queries in parallel

```js
const [users, events] = await db.queryBatch(
  [{ sql: 'SELECT count(*) AS n FROM users' }, { sql: 'SELECT count(*) AS n FROM events' }],
  { concurrency: 8 },
);
```

If a query fails the call rejects and the error names which one.

### Multi-statement SQL

`batchExecute(sql)` runs a script (migrations, `CREATE TABLE ...; CREATE INDEX ...`) with the simple protocol and no parameters. `simpleQuery(sql)` does the same and returns one result per statement.

### Types

| PostgreSQL | JavaScript |
| --- | --- |
| `bool`, `int2`, `int4`, `oid`, `float4`, `float8` | `boolean` / `number` (`NaN` and `Infinity` come back as strings) |
| `int8` | `number`, or see `bigintMode` below |
| `numeric` | `string` (exact, no rounding); send a string or a number |
| `text`, `varchar`, `char`, enums | `string` |
| `uuid`, `inet`, `cidr` | `string` |
| `json`, `jsonb` | parsed value |
| `bytea` | `Buffer` |
| `timestamp` | `'YYYY-MM-DDTHH:MM:SS[.fff]'` string (no zone) |
| `timestamptz` | ISO-8601 string with offset |
| `date`, `time` | `'YYYY-MM-DD'`, `'HH:MM:SS[.fff]'` |
| `interval` | ISO-8601 duration string, e.g. `'P1Y2M3DT4H5M6.5S'` |
| arrays of bool/int/float/numeric/uuid/text | arrays, `null` elements preserved |

Other column types reject with `PG_DECODE`; cast them to `text` in the query (`SELECT my_col::text`). Parameters accept the same shapes: strings for `numeric`, `uuid`, `inet`, `time`, `interval`, enums and timestamps, `Buffer` for `bytea`, arrays for array columns, and plain objects for `json(b)`.

**Large integers.** `int8` values outside +-(2^53 - 1) cannot be a JavaScript number, so by default they reject with `PG_DECODE` rather than losing precision. Pick `bigintMode: 'string'` or `'bigint'` when your ids can be that large. `BigInt` parameters always work.

### TLS

`tls: true` (or `sslmode=require|verify-ca|verify-full` in the URL) requires TLS and always verifies the certificate chain and host name. Trust a private CA with `ca` (PEM, added to the bundled roots) or the operating system store with `useSystemCerts: true`.

### Timeouts

`connectTimeoutMs` (10 s), `poolTimeoutMs` (30 s) and `recycleTimeoutMs` (5 s) bound pool operations; `statementTimeoutMs` sets the server-side `statement_timeout` on every connection. `0` disables a timeout.

### Errors

```js
try {
  await db.execute('INSERT INTO users (email) VALUES ($1)', ['a@example.com']);
} catch (e) {
  if (e.code === '23505') console.log('duplicate:', e.constraint, e.detail);
}
```

Database errors carry the SQLSTATE as `.code` plus `detail`, `constraint`, `table`, ... when the server provides them. Client-side failures use `PG_*` codes such as `PG_POOL_TIMEOUT`, `PG_PARAM` and `PG_DECODE`.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface PgPoolOptions {
  /** Maximum number of pooled PostgreSQL connections (default: 16). */
  maxSize?: number
  /**
   * Use TLS (rustls) and refuse to connect without it. Also enabled by `sslmode=require`,
   * `verify-ca` or `verify-full` in the URL; the certificate chain and host name are always verified.
   */
  tls?: boolean
  /** PEM-encoded CA certificate(s) to trust in addition to the bundled Mozilla roots. */
  ca?: string
  /** Also trust the operating system's certificate store (default: false). */
  useSystemCerts?: boolean
  /** Give up opening a new connection after this many ms (default: 10000; 0 disables). */
  connectTimeoutMs?: number
  /** Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables). */
  poolTimeoutMs?: number
  /** Give up health-checking a recycled connection after this many ms (default: 5000; 0 disables). */
  recycleTimeoutMs?: number
  /** Server-side `statement_timeout` for every connection, in ms (default: server setting). */
  statementTimeoutMs?: number
  /**
   * Prepared statements cached per connection; the cache is cleared when it grows past this
   * (default: 512).
   */
  statementCacheSize?: number
  /**
   * How `int8` / `bigint` columns are returned: `"number"` (default; throws for values outside
   * +-(2^53 - 1)), `"string"` or `"bigint"`.
   */
  bigintMode?: 'number' | 'string' | 'bigint'
}
export interface PgQueryResult {
  rows: Array<Record<string, any>>
  /** Rows returned, or rows affected for `INSERT` / `UPDATE` / `DELETE` without `RETURNING`. */
  rowCount: number
}
export interface PgBatchQuery {
  sql: string
  params?: any[]
}
export interface PgBatchOptions {
  /** Max concurrent queries across pooled connections (default: 16, maximum: 256). */
  concurrency?: number
}
/**
 * Multi-threaded pooled PostgreSQL client backed by `tokio-postgres` + `deadpool-postgres`
 * with rustls TLS, automatic prepared-statement caching, exact binary-type parameter coercion,
 * atomic transactions, and parallel batch execution.
 *
 * Failed calls reject with an `Error` whose `.code` is the SQLSTATE (e.g. `"23505"`) for database
 * errors, or a `PG_*` code (`PG_POOL_TIMEOUT`, `PG_CLIENT`, `PG_PARAM`, `PG_DECODE`, ...), plus
 * `detail` / `constraint` / `table` / ... when the server provides them.
 */
export declare class PgPool {
  /** Create a PostgreSQL connection pool from a `postgres://` URL. */
  static connect(url: string, options?: PgPoolOptions | undefined | null): PgPool
  ping(): Promise<boolean>
  query(sql: string, params?: any[] | undefined | null): Promise<PgQueryResult>
  /** Run a statement and return the number of affected rows. */
  execute(sql: string, params?: any[] | undefined | null): Promise<number>
  /**
   * Execute a list of SQL statements atomically inside a single database transaction
   * (`BEGIN` ... `COMMIT`, with automatic `ROLLBACK` on any error). The error names the
   * failing statement (`queryIndex`).
   */
  transaction(queries: Array<PgBatchQuery>): Promise<Array<PgQueryResult>>
  /**
   * Execute multiple read/independent queries concurrently across pooled connections on Tokio.
   * The error names the first failing query (`queryIndex`).
   */
  queryBatch(queries: Array<PgBatchQuery>, options?: PgBatchOptions | undefined | null): Promise<Array<PgQueryResult>>
  /**
   * Run SQL through the simple query protocol: no parameters, multiple `;`-separated statements
   * allowed, and every value comes back as a string (or `null`). Returns one result per statement.
   */
  simpleQuery(sql: string): Promise<Array<PgQueryResult>>
  /** Run one or more `;`-separated statements (migrations, DDL) without parameters or results. */
  batchExecute(sql: string): Promise<void>
  /**
   * Start an interactive transaction on a dedicated connection. Call `commit()` or `rollback()`
   * when done; a transaction that is garbage-collected unfinished discards its connection (the
   * server rolls it back) instead of returning it to the pool.
   */
  begin(): Promise<PgTransaction>
  /** Close the connection pool and release idle connections. */
  close(): void
}
/** An open transaction pinned to one pooled connection (see `PgPool.begin()`). */
export declare class PgTransaction {
  query(sql: string, params?: any[] | undefined | null): Promise<PgQueryResult>
  /** Run a statement inside the transaction and return the number of affected rows. */
  execute(sql: string, params?: any[] | undefined | null): Promise<number>
  commit(): Promise<void>
  rollback(): Promise<void>
}
```

## Behaviour changes in 0.3.0

- Errors carry `.code`: the SQLSTATE (`23505`, ...) or a `PG_*` code for client-side failures; messages include detail and constraint.
- `rowCount` is the number of affected rows for `INSERT`/`UPDATE`/`DELETE`.
- `int8` values outside +-(2^53-1) throw `PG_DECODE` unless `bigintMode` is `'string'` or `'bigint'`. BigInt parameters work.
- Unsupported column types throw instead of returning `null` (cast to `text`).
- `NUMERIC` is a string; `TIMESTAMP` is `YYYY-MM-DDTHH:MM:SS[.f]`; `interval` is an ISO-8601 duration; `bytea` is a `Buffer`; `NaN`/`Infinity` floats come back as strings; `null` elements in text arrays stay `null`.
- `tls: true` requires TLS; `sslmode=verify-ca|verify-full` parse (the chain and host name are always verified). New `ca` / `useSystemCerts`.
- New defaults: `maxSize` 16, connect timeout 10s, pool wait 30s, recycle 5s, statement cache 512 (`statementCacheSize`).
- New `simpleQuery`, `batchExecute`, and `begin()` (a `PgTransaction` on one held connection; an unfinished one discards its connection).

## License

MIT
