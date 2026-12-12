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
