import assert from 'node:assert/strict';
import test from 'node:test';
import { RedisClient } from './index.js';

test('RedisClient validates pool options and creates lazy pool', () => {
  const client = RedisClient.connect('redis://127.0.0.1:6379', { maxSize: 8 });
  assert.ok(client);
  assert.throws(
    () => RedisClient.connect('redis://127.0.0.1:6379', { maxSize: 0 }),
    /maxSize must be > 0/,
  );
});

test('RedisClient rejects empty command args cleanly', async () => {
  const client = RedisClient.connect('redis://127.0.0.1:6379');
  await assert.rejects(() => client.command([]), /cannot be empty/);
});
