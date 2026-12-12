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
