import assert from 'node:assert/strict';
import test from 'node:test';
import { MongoClient } from './index.js';

test('MongoClient rejects invalid URIs and creates lazy client for valid URIs', async () => {
  await assert.rejects(() => MongoClient.connect('not-a-mongo-uri'), /Invalid MongoDB URI/);

  const client = await MongoClient.connect('mongodb://127.0.0.1:27017', {
    appName: 'ferro-js-test',
    maxPoolSize: 8,
  });
  assert.ok(client);
});
