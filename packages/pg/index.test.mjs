import assert from 'node:assert/strict';
import test from 'node:test';
import { PgPool } from './index.js';

test('PgPool validates pool options and creates lazy pool', () => {
  const pool = PgPool.connect('postgres://postgres:postgres@127.0.0.1:5432/postgres', {
    maxSize: 8,
  });
  assert.ok(pool);
  assert.throws(
    () => PgPool.connect('postgres://postgres:postgres@127.0.0.1:5432/postgres', { maxSize: 0 }),
    /maxSize must be > 0/,
  );
});

test('PgPool validates option values', () => {
  const url = 'postgres://postgres:postgres@127.0.0.1:5432/postgres';
  assert.throws(() => PgPool.connect(url, { bigintMode: 'nope' }), /Invalid bigintMode/);
  assert.throws(() => PgPool.connect(url, { tls: true, ca: 'not a pem' }), /no PEM certificates/);
});

// --- integration tests: run against a real server with FERRO_PG_URL=postgres://user:pass@host:port/db ---
const url = process.env.FERRO_PG_URL;
const live = { skip: url ? false : 'set FERRO_PG_URL to run the Postgres integration tests' };

test('errors carry the SQLSTATE as .code plus detail and constraint', live, async () => {
  const pool = PgPool.connect(url);
  try {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_err; CREATE TABLE ferro_err (id int PRIMARY KEY)');
    await pool.execute('INSERT INTO ferro_err VALUES ($1)', [1]);
    await assert.rejects(pool.execute('INSERT INTO ferro_err VALUES ($1)', [1]), (e) => {
      assert.equal(e.code, '23505');
      assert.match(e.message, /duplicate key value violates unique constraint/);
      assert.equal(e.constraint, 'ferro_err_pkey');
      assert.match(e.detail, /already exists/);
      return true;
    });
    await assert.rejects(pool.query('SELECT * FROM ferro_missing'), (e) => e.code === '42P01');
    await assert.rejects(pool.query('SELECT $1::int', ['abc']), (e) => e.code === 'PG_PARAM');
  } finally {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_err');
    pool.close();
  }
});

test('column types round-trip', live, async () => {
  const pool = PgPool.connect(url, { bigintMode: 'string' });
  try {
    await pool.batchExecute(`
      DROP TABLE IF EXISTS ferro_types; DROP TYPE IF EXISTS ferro_mood;
      CREATE TYPE ferro_mood AS ENUM ('sad', 'happy');
      CREATE TABLE ferro_types (
        n numeric, t time, i interval, ip inet, net cidr, mood ferro_mood, o oid, ts timestamp, tstz timestamptz,
        bools bool[], f4 float4[], f8 float8[], uuids uuid[], txt text[], ints int8[], b bytea, j jsonb, big int8)`);
    const uuid = '123e4567-e89b-12d3-a456-426614174000';
    await pool.execute(
      `INSERT INTO ferro_types VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)`,
      [
        '12345678901234567890.123456789', '10:11:12.5', 'P1Y2M3DT4H5M6.5S', '10.0.0.1', '10.0.0.0/8', 'happy', 42,
        '2026-12-25T10:30:00.25', '2026-12-25T10:30:00Z',
        [true, null, false], [1.5, null], [2.5, 3], [uuid, null], ['a', null, 'null'], [1, '9007199254740993', null],
        Buffer.from([1, 2, 255]), { a: [1, 2] }, 9007199254740993n,
      ],
    );
    const [row] = (await pool.query('SELECT * FROM ferro_types')).rows;
    assert.equal(row.n, '12345678901234567890.123456789');
    assert.equal(row.t, '10:11:12.500');
    assert.equal(row.i, 'P1Y2M3DT4H5M6.5S');
    assert.equal(row.ip, '10.0.0.1');
    assert.equal(row.net, '10.0.0.0/8');
    assert.equal(row.mood, 'happy');
    assert.equal(row.o, 42);
    assert.equal(row.ts, '2026-12-25T10:30:00.250');
    assert.equal(new Date(row.tstz).toISOString(), '2026-12-25T10:30:00.000Z');
    assert.deepEqual(row.bools, [true, null, false]);
    assert.deepEqual(row.f4, [1.5, null]);
    assert.deepEqual(row.f8, [2.5, 3]);
    assert.deepEqual(row.uuids, [uuid, null]);
    assert.deepEqual(row.txt, ['a', null, 'null']);
    assert.deepEqual(row.ints, ['1', '9007199254740993', null]);
    assert.ok(Buffer.isBuffer(row.b));
    assert.deepEqual([...row.b], [1, 2, 255]);
    assert.deepEqual(row.j, { a: [1, 2] });
    assert.equal(row.big, '9007199254740993');
  } finally {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_types; DROP TYPE IF EXISTS ferro_mood');
    pool.close();
  }
});

test('bigintMode controls int8 results and unsupported types throw instead of returning null', live, async () => {
  const sql = 'SELECT 9007199254740993::int8 AS big, 5::int8 AS small';
  const asNumber = PgPool.connect(url);
  const asBigint = PgPool.connect(url, { bigintMode: 'bigint' });
  try {
    await assert.rejects(asNumber.query(sql), (e) => e.code === 'PG_DECODE' && /bigintMode/.test(e.message));
    assert.deepEqual((await asNumber.query('SELECT 5::int8 AS small')).rows, [{ small: 5 }]);
    assert.deepEqual((await asBigint.query(sql)).rows, [{ big: 9007199254740993n, small: 5n }]);
    // A bigint fetched in 'bigint' mode can be fed straight back in as a parameter.
    assert.deepEqual((await asBigint.query('SELECT $1::int8 AS v', [9007199254740993n])).rows, [{ v: 9007199254740993n }]);
    await assert.rejects(asNumber.query('SELECT point(1,2) AS p'), (e) => e.code === 'PG_DECODE' && /::text/.test(e.message));
    assert.deepEqual((await asNumber.query('SELECT point(1,2)::text AS p')).rows, [{ p: '(1,2)' }]);
  } finally {
    asNumber.close();
    asBigint.close();
  }
});

test('rowCount is the affected row count for DML and params accept whole floats', live, async () => {
  const pool = PgPool.connect(url);
  try {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_rc; CREATE TABLE ferro_rc (id int8, tag text)');
    const ins = await pool.query('INSERT INTO ferro_rc SELECT g, NULL FROM generate_series(1, 3) g');
    assert.deepEqual([ins.rows.length, ins.rowCount], [0, 3]);
    const upd = await pool.query('UPDATE ferro_rc SET tag = $1 WHERE id >= $2', [null, 2.0]);
    assert.equal(upd.rowCount, 2);
    assert.equal(await pool.execute('DELETE FROM ferro_rc'), 3);
    assert.equal((await pool.query('SELECT 1 AS x UNION ALL SELECT 2')).rowCount, 2);
  } finally {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_rc');
    pool.close();
  }
});

test('simpleQuery returns one result per statement; batchExecute runs multi-statement SQL', live, async () => {
  const pool = PgPool.connect(url);
  try {
    const results = await pool.simpleQuery("SELECT 1 AS a, NULL AS b; SELECT 'x' AS c UNION ALL SELECT 'y'");
    assert.deepEqual(results.map((r) => r.rows), [[{ a: '1', b: null }], [{ c: 'x' }, { c: 'y' }]]);
    assert.deepEqual(results.map((r) => r.rowCount), [1, 2]);
    await assert.rejects(pool.batchExecute('SELECT 1; SELEKT 2'), (e) => e.code === '42601');
  } finally {
    pool.close();
  }
});

test('interactive transactions commit, roll back, and discard unfinished connections', live, async () => {
  const pool = PgPool.connect(url, { maxSize: 2 });
  try {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_tx; CREATE TABLE ferro_tx (id int)');
    const tx = await pool.begin();
    await tx.execute('INSERT INTO ferro_tx VALUES ($1)', [1]);
    assert.equal((await pool.query('SELECT * FROM ferro_tx')).rows.length, 0); // not visible outside
    assert.equal((await tx.query('SELECT * FROM ferro_tx')).rows.length, 1);
    await tx.commit();
    assert.equal((await pool.query('SELECT * FROM ferro_tx')).rows.length, 1);
    await assert.rejects(tx.query('SELECT 1'), (e) => e.code === 'PG_TX_FINISHED');

    const tx2 = await pool.begin();
    await tx2.execute('INSERT INTO ferro_tx VALUES (2)');
    await tx2.rollback();
    assert.equal((await pool.query('SELECT * FROM ferro_tx')).rows.length, 1);

    // The pool (maxSize 2) keeps working and never hands out a connection stuck in a transaction.
    for (let i = 0; i < 4; i++) {
      assert.equal((await pool.query('SELECT txid_current_if_assigned() AS x')).rows[0].x, null);
    }
  } finally {
    await pool.batchExecute('DROP TABLE IF EXISTS ferro_tx');
    pool.close();
  }
});

test('transaction() and queryBatch() name the failing query', live, async () => {
  const pool = PgPool.connect(url);
  try {
    await assert.rejects(
      pool.transaction([{ sql: 'SELECT 1' }, { sql: 'SELECT * FROM ferro_nope' }]),
      (e) => e.code === '42P01' && e.queryIndex === '1' && /Query 1 failed/.test(e.message),
    );
    await assert.rejects(
      pool.queryBatch([{ sql: 'SELECT 1' }, { sql: 'SELECT 2' }, { sql: 'SELEKT 3' }]),
      (e) => e.code === '42601' && e.queryIndex === '2',
    );
    const ok = await pool.queryBatch([{ sql: 'SELECT $1::int AS v', params: [1] }, { sql: 'SELECT 2 AS v' }]);
    assert.deepEqual(ok.map((r) => r.rows[0].v), [1, 2]);
  } finally {
    pool.close();
  }
});

test('pool wait timeout rejects with PG_POOL_TIMEOUT', live, async () => {
  const pool = PgPool.connect(url, { maxSize: 1, poolTimeoutMs: 200 });
  try {
    const tx = await pool.begin(); // holds the only connection
    await assert.rejects(pool.query('SELECT 1'), (e) => e.code === 'PG_POOL_TIMEOUT');
    await tx.rollback();
    assert.equal((await pool.query('SELECT 1 AS x')).rows[0].x, 1);
  } finally {
    pool.close();
  }
});

test('statementTimeoutMs sets a server-side statement timeout', live, async () => {
  const pool = PgPool.connect(url, { statementTimeoutMs: 150 });
  try {
    await assert.rejects(pool.query('SELECT pg_sleep(2)'), (e) => e.code === '57014');
  } finally {
    pool.close();
  }
});
