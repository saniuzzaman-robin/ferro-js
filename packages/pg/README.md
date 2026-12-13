# @ferro-js/pg

High-throughput, multi-threaded pooled PostgreSQL client with prepared-statement caching & parallel batch execution for Node.js powered by Rust (`tokio-postgres` + `deadpool-postgres`).

## Install

```bash
npm install @ferro-js/pg
```

## Usage

```js
import { PgPool } from '@ferro-js/pg';

const db = PgPool.connect('postgres://user:pass@127.0.0.1:5432/mydb', { maxSize: 16 });
const { rows } = await db.query('SELECT id, email FROM users WHERE active = $1 LIMIT $2', [true, 20]);

// Run multiple queries concurrently across pooled connections on Tokio:
const [users, stats] = await db.queryBatch([
  { sql: 'SELECT count(*) FROM users' },
  { sql: 'SELECT count(*) FROM events' },
]);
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
