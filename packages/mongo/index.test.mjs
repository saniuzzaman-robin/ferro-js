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

test('connect validates resultFormat; bad inputs reject before touching the server', async () => {
  await assert.rejects(MongoClient.connect('mongodb://127.0.0.1:27017', { resultFormat: 'bson' }), /Invalid resultFormat/);
  const client = await MongoClient.connect('mongodb://127.0.0.1:1', { serverSelectionTimeoutMs: 300 });
  const users = client.collection('db', 'users');
  await assert.rejects(users.find(5), (e) => e.code === 'MONGO_INVALID_ARGUMENT' && /must be an object/.test(e.message));
  await assert.rejects(users.find({}, { skip: -1 }), (e) => e.code === 'MONGO_INVALID_ARGUMENT');
  await assert.rejects(users.updateOne({}, 'nope'), (e) => e.code === 'MONGO_INVALID_ARGUMENT');
  await assert.rejects(users.bulkWrite([{ insertOne: {} }]), /needs `document`/);
  await assert.rejects(users.bulkWrite([{ nope: {} }]), /unknown operation/);
  await assert.rejects(users.bulkWrite([{ insertOne: { document: {} }, deleteOne: { filter: {} } }]), /exactly one/);
  await assert.rejects(users.findOneAndUpdate({}, { $set: { a: 1 } }, { returnDocument: 'later' }), /returnDocument/);
  // Reaches the network layer, which fails fast with a MONGO_* code.
  await assert.rejects(client.ping('db'), (e) => e.code === 'MONGO_SERVER_SELECTION');
  await client.close();
});

// --- integration tests: FERRO_MONGO_URL=mongodb://host:port (transactions need a replica set) ---
const url = process.env.FERRO_MONGO_URL;
const live = { skip: url ? false : 'set FERRO_MONGO_URL to run the MongoDB integration tests' };
const DB = `ferro_test_${process.pid}`;

async function withClient(options, fn) {
  const client = await MongoClient.connect(url, { serverSelectionTimeoutMs: 5000, ...options });
  try {
    return await fn(client);
  } finally {
    await client.collection(DB, 'x').aggregate([{ $limit: 0 }]).catch(() => {});
    await client.close();
  }
}

test('duplicate keys reject with numeric code 11000, codeName and index', live, () =>
  withClient({}, async (client) => {
    const c = client.collection(DB, 'dups');
    try {
      await c.createIndex({ email: 1 }, { unique: true });
      await c.insertOne({ email: 'a@x.io' });
      await assert.rejects(c.insertOne({ email: 'a@x.io' }), (e) => e.code === 11000 && e.codeName === 'DuplicateKey' && /E11000/.test(e.message));
      await assert.rejects(c.insertMany([{ email: 'b@x.io' }, { email: 'a@x.io' }]), (e) => e.code === 11000 && e.index === '1');
      await assert.rejects(client.updateOne(DB, 'dups', { email: 'b@x.io' }, { $set: { email: 'a@x.io' } }), (e) => e.code === 11000);
      await assert.rejects(c.aggregate([{ $nope: {} }]), (e) => typeof e.code === 'number' && e.code !== 11000);
    } finally {
      await client.collection(DB, 'dups').deleteMany({});
    }
  }));

test('Date, BigInt, Buffer and Extended JSON inputs round-trip in every resultFormat', live, async () => {
  const when = new Date('2026-12-25T10:30:00.123Z');
  const bin = Buffer.from([0, 255, 7]);
  const oid = '507f1f77bcf86cd799439011';
  const input = { _id: { $oid: oid }, when, big: 2n ** 60n, small: 5, ratio: 1.5, bin, nested: { list: [1, 'a', null] } };

  await withClient({}, async (extended) => {
    await extended.deleteMany(DB, 'types', {});
    await extended.insertOne(DB, 'types', input);
    const [doc] = await extended.find(DB, 'types', { _id: { $oid: oid } });
    assert.deepEqual(doc._id, { $oid: oid });
    assert.deepEqual(doc.when, { $date: { $numberLong: String(when.getTime()) } });
    assert.equal(doc.small, 5);
    assert.deepEqual(doc.nested, { list: [1, 'a', null] });
    // Filtering by a real Date and a BigInt works.
    assert.equal(await extended.countDocuments(DB, 'types', { when }), 1);
    assert.equal(await extended.countDocuments(DB, 'types', { big: 2n ** 60n }), 1);
    assert.equal(await extended.countDocuments(DB, 'types', { when: { $gt: new Date(0) } }), 1);
  });
  await withClient({ resultFormat: 'relaxed' }, async (client) => {
    const doc = await client.findOne(DB, 'types', { small: 5 });
    assert.deepEqual(doc.when, { $date: '2026-12-25T10:30:00.123Z' });
    assert.equal(doc.small, 5);
  });
  await withClient({ resultFormat: 'native' }, async (client) => {
    const doc = await client.findOne(DB, 'types', { small: 5 });
    assert.equal(doc._id, oid);
    assert.ok(doc.when instanceof Date);
    assert.equal(doc.when.getTime(), when.getTime());
    assert.equal(doc.big, 2n ** 60n);
    assert.equal(typeof doc.small, 'number');
    assert.ok(Buffer.isBuffer(doc.bin));
    assert.deepEqual([...doc.bin], [0, 255, 7]);
    assert.equal(await client.findOne(DB, 'types', { small: 999 }), null);
    await client.deleteMany(DB, 'types', {});
  });
});

test('find options, findOne sort/projection and insertMany ids', live, () =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const c = client.collection(DB, 'items');
    try {
      const res = await c.insertMany(Array.from({ length: 10 }, (_, i) => ({ n: i, tag: i % 2 ? 'odd' : 'even' })));
      assert.equal(res.insertedCount, 10);
      assert.equal(res.insertedIds.length, 10);
      assert.ok(res.insertedIds.every((id) => /^[0-9a-f]{24}$/.test(id)));
      assert.deepEqual(await c.insertMany([]), { insertedCount: 0, insertedIds: [] });

      const page = await c.find({}, { sort: { n: -1 }, skip: 2, limit: 3, projection: { _id: 0, n: 1 }, batchSize: 2, maxTimeMs: 5000 });
      assert.deepEqual(page, [{ n: 7 }, { n: 6 }, { n: 5 }]);
      assert.deepEqual(await c.findOne({ tag: 'odd' }, { sort: { n: -1 }, projection: { _id: 0, n: 1 } }), { n: 9 });
      assert.deepEqual(await client.findOne(DB, 'items', {}, { sort: { n: 1 }, skip: 1, projection: { _id: 0, n: 1 } }), { n: 1 });
      assert.equal(await c.countDocuments({ tag: 'even' }), 5);
      const agg = await c.aggregate([{ $group: { _id: '$tag', total: { $sum: '$n' } } }, { $sort: { _id: 1 } }], { allowDiskUse: true, batchSize: 1 });
      assert.deepEqual(agg, [{ _id: 'even', total: 20 }, { _id: 'odd', total: 25 }]);
    } finally {
      await c.deleteMany({});
    }
  }));

test('upsert, replaceOne, pipeline updates, findOneAndUpdate and findOneAndDelete', live, () =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const c = client.collection(DB, 'docs');
    try {
      const up = await c.updateOne({ key: 'k1' }, { $set: { v: 1 } }, { upsert: true });
      assert.deepEqual([up.matchedCount, up.modifiedCount], [0, 0]);
      assert.match(up.upsertedId, /^[0-9a-f]{24}$/);
      const again = await c.updateOne({ key: 'k1' }, { $inc: { v: 1 } }, { upsert: true });
      assert.deepEqual([again.matchedCount, again.modifiedCount, again.upsertedId], [1, 1, undefined]);

      const replaced = await c.replaceOne({ key: 'k1' }, { key: 'k1', replaced: true });
      assert.equal(replaced.modifiedCount, 1);
      assert.deepEqual(await c.findOne({ key: 'k1' }, { projection: { _id: 0 } }), { key: 'k1', replaced: true });
      assert.ok((await c.replaceOne({ key: 'zz' }, { key: 'zz' }, { upsert: true })).upsertedId);

      await c.updateMany({}, [{ $set: { marker: { $concat: ['m-', '$key'] } } }]);
      assert.deepEqual((await c.find({}, { sort: { key: 1 }, projection: { _id: 0, marker: 1 } })).map((d) => d.marker), ['m-k1', 'm-zz']);

      await c.insertOne({ key: 'arr', items: [{ x: 1 }, { x: 5 }] });
      await c.updateOne({ key: 'arr' }, { $set: { 'items.$[big].flag': true } }, { arrayFilters: [{ 'big.x': { $gt: 3 } }] });
      assert.deepEqual((await c.findOne({ key: 'arr' })).items, [{ x: 1 }, { x: 5, flag: true }]);

      const before = await c.findOneAndUpdate({ key: 'k1' }, { $set: { n: 1 } });
      assert.equal(before.n, undefined);
      const after = await c.findOneAndUpdate({ key: 'k1' }, { $set: { n: 2 } }, { returnDocument: 'after', projection: { _id: 0, n: 1 } });
      assert.deepEqual(after, { n: 2 });
      assert.equal(await c.findOneAndUpdate({ key: 'nope' }, { $set: { n: 1 } }), null);
      const created = await c.findOneAndUpdate({ key: 'new' }, { $set: { n: 9 } }, { upsert: true, returnDocument: 'after', projection: { _id: 0 } });
      assert.deepEqual(created, { key: 'new', n: 9 });

      assert.equal((await c.findOneAndDelete({ key: 'new' }, { projection: { _id: 0, n: 1 } })).n, 9);
      assert.equal(await c.findOneAndDelete({ key: 'new' }), null);
      assert.equal(await c.deleteOne({ key: 'zz' }), 1);
      assert.equal(await client.deleteMany(DB, 'docs', {}), 2);
    } finally {
      await c.deleteMany({});
    }
  }));

test('bulkWrite runs mixed operations in order and reports failures with their index (MongoDB 8+)', live, (t) =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const c = client.collection(DB, 'bulk');
    try {
      const probe = await c.bulkWrite([{ insertOne: { document: { probe: true } } }]).catch((e) => e);
      if (probe instanceof Error) {
        assert.equal(probe.code, 'MONGO_UNSUPPORTED_SERVER', 'older servers must report a clear error');
        assert.match(probe.message, /8\.0/);
        t.skip('server is older than MongoDB 8.0');
        return;
      }
      await c.deleteMany({});
      await c.createIndex({ k: 1 }, { unique: true, name: 'k_unique' });
      const res = await c.bulkWrite([
        { insertOne: { document: { k: 1, v: 'a' } } },
        { insertOne: { document: { k: 2, v: 'b', when: new Date(0) } } },
        { updateOne: { filter: { k: 1 }, update: { $set: { v: 'a2' } } } },
        { updateOne: { filter: { k: 3 }, update: { $set: { v: 'c' } }, upsert: true } },
        { updateMany: { filter: { k: { $lte: 2 } }, update: { $set: { seen: true } } } },
        { replaceOne: { filter: { k: 2 }, replacement: { k: 2, v: 'b2' } } },
        { deleteOne: { filter: { k: 3 } } },
      ]);
      assert.deepEqual(
        [res.insertedCount, res.matchedCount, res.modifiedCount, res.deletedCount, res.upsertedCount],
        [2, 4, 4, 1, 1],
      );
      assert.deepEqual(Object.keys(res.upsertedIds), ['3']);
      assert.deepEqual((await c.find({}, { sort: { k: 1 }, projection: { _id: 0 } })).map((d) => [d.k, d.v, d.seen]), [[1, 'a2', true], [2, 'b2', undefined]]);

      await assert.rejects(
        c.bulkWrite([{ insertOne: { document: { k: 10 } } }, { insertOne: { document: { k: 1 } } }, { insertOne: { document: { k: 11 } } }]),
        (e) => e.code === 11000 && e.index === '1',
      );
      assert.equal(await c.countDocuments({ k: 10 }), 1);
      assert.equal(await c.countDocuments({ k: 11 }), 0); // ordered: stopped at the failure
      const unordered = c.bulkWrite([{ insertOne: { document: { k: 1 } } }, { insertOne: { document: { k: 12 } } }], { ordered: false });
      await assert.rejects(unordered, (e) => e.code === 11000);
      assert.equal(await c.countDocuments({ k: 12 }), 1);

      // bulkWrite also runs inside a transaction and rolls back with it.
      const session = await client.startSession();
      await session.startTransaction();
      await session.collection(DB, 'bulk').bulkWrite([{ insertOne: { document: { k: 99 } } }]);
      assert.equal(await c.countDocuments({ k: 99 }), 0);
      await session.abortTransaction();
      assert.equal(await c.countDocuments({ k: 99 }), 0);

      const names = (await c.listIndexes()).map((i) => i.name);
      assert.ok(names.includes('k_unique') && names.includes('_id_'));
    } finally {
      await c.deleteMany({});
    }
  }));

test('findCursor streams with next() / toArray() / close()', live, () =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const c = client.collection(DB, 'stream');
    try {
      await c.insertMany(Array.from({ length: 25 }, (_, i) => ({ n: i })));
      const cursor = await c.findCursor({}, { sort: { n: 1 }, batchSize: 4, projection: { _id: 0 } });
      assert.deepEqual(await cursor.next(), { n: 0 });
      assert.deepEqual(await cursor.next(), { n: 1 });
      assert.deepEqual(await cursor.toArray(3), [{ n: 2 }, { n: 3 }, { n: 4 }]);
      assert.equal((await cursor.toArray()).length, 20);
      assert.equal(await cursor.next(), null);
      const other = await c.findCursor({});
      await other.close();
      assert.equal(await other.next(), null);
      assert.deepEqual(await other.toArray(), []);
    } finally {
      await c.deleteMany({});
    }
  }));

test('TTL and partial indexes are accepted', live, () =>
  withClient({}, async (client) => {
    const c = client.collection(DB, 'indexes');
    try {
      assert.equal(await c.createIndex({ at: 1 }, { expireAfterSeconds: 3600 }), 'at_1');
      assert.equal(await c.createIndex({ a: 1, b: -1 }, { name: 'ab', partialFilterExpression: { a: { $exists: true } } }), 'ab');
      const byName = Object.fromEntries((await c.listIndexes()).map((i) => [i.name, i]));
      assert.equal(byName.at_1.expireAfterSeconds, 3600);
      assert.deepEqual(byName.ab.partialFilterExpression, { a: { $exists: true } });
    } finally {
      await c.deleteMany({});
    }
  }));

test('transactions: withTransaction commits, aborts and re-throws; manual sessions isolate writes', live, () =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const accounts = client.collection(DB, 'accounts');
    try {
      await accounts.insertMany([{ name: 'a', balance: 100 }, { name: 'b', balance: 0 }]);
      // The collection must exist before transactional use on some server versions.
      const result = await client.withTransaction(async (session) => {
        const tx = session.collection(DB, 'accounts');
        await tx.updateOne({ name: 'a' }, { $inc: { balance: -30 } });
        await tx.updateOne({ name: 'b' }, { $inc: { balance: 30 } });
        // Not visible outside the transaction yet.
        assert.equal((await accounts.findOne({ name: 'b' })).balance, 0);
        assert.equal((await tx.findOne({ name: 'b' })).balance, 30);
        return { moved: 30 };
      });
      assert.deepEqual(result, { moved: 30 });
      assert.equal((await accounts.findOne({ name: 'a' })).balance, 70);
      assert.equal((await accounts.findOne({ name: 'b' })).balance, 30);

      const boom = new Error('boom');
      await assert.rejects(
        client.withTransaction(async (session) => {
          await session.collection(DB, 'accounts').updateOne({ name: 'a' }, { $set: { balance: 0 } });
          throw boom;
        }),
        (e) => e.message === 'boom',
      );
      assert.equal((await accounts.findOne({ name: 'a' })).balance, 70); // rolled back

      const session = await client.startSession();
      await session.startTransaction();
      const tx = session.collection(DB, 'accounts');
      await tx.insertOne({ name: 'c', balance: 1 });
      assert.equal(await accounts.countDocuments({ name: 'c' }), 0);
      assert.equal(await tx.countDocuments({ name: 'c' }), 1);
      await session.abortTransaction();
      assert.equal(await accounts.countDocuments({ name: 'c' }), 0);

      await session.startTransaction();
      await tx.insertOne({ name: 'd', balance: 1 });
      await tx.updateOne({ name: 'd' }, { $set: { balance: 2 } });
      assert.equal((await tx.aggregate([{ $match: { name: 'd' } }]))[0].balance, 2);
      await session.commitTransaction();
      assert.equal((await accounts.findOne({ name: 'd' })).balance, 2);
      await assert.rejects(tx.findCursor({}), (e) => e.code === 'MONGO_UNSUPPORTED');
    } finally {
      await accounts.deleteMany({});
    }
  }));

test('withTransaction re-runs the callback on a TransientTransactionError and keeps error code and labels', live, () =>
  withClient({ resultFormat: 'native' }, async (client) => {
    const accounts = client.collection(DB, 'accounts');
    try {
      await accounts.insertMany([{ _id: 'fixed', name: 'a', balance: 100 }]);
      // A competing transaction holds a write lock on the document, so the first attempt hits a
      // WriteConflict (labelled TransientTransactionError); it commits before the second attempt.
      const other = await client.startSession();
      await other.startTransaction();
      await other.collection(DB, 'accounts').updateOne({ name: 'a' }, { $set: { balance: 1 } });
      let calls = 0;
      const result = await client.withTransaction(async (session) => {
        calls += 1;
        try {
          await session.collection(DB, 'accounts').updateOne({ name: 'a' }, { $inc: { balance: 10 } });
        } catch (err) {
          assert.match(String(err.errorLabels), /TransientTransactionError/);
          await other.commitTransaction();
          throw err;
        }
        return calls;
      });
      assert.equal(result, 2);
      assert.equal((await accounts.findOne({ name: 'a' })).balance, 11);

      // Non-transient failures are not retried and keep `.code`.
      calls = 0;
      await assert.rejects(
        client.withTransaction(async (session) => {
          calls += 1;
          await session.collection(DB, 'accounts').insertOne({ _id: 'fixed' });
        }),
        (e) => e.code === 11000 && /duplicate key/i.test(e.message),
      );
      assert.equal(calls, 1);
    } finally {
      await accounts.deleteMany({});
    }
  }));

test('withTransaction survives sync throws, non-promise returns and unserializable results; close() never blocks on live sessions', live, async () => {
  const client = await MongoClient.connect(url, { serverSelectionTimeoutMs: 5000 });
  await assert.rejects(client.withTransaction(() => { throw new Error('sync boom'); }), (e) => e.message === 'sync boom');
  assert.equal(await client.withTransaction(() => 42), 42);
  assert.equal(await client.withTransaction(async () => undefined), null);
  const cyclic = {};
  cyclic.self = cyclic;
  await assert.rejects(client.withTransaction(async () => cyclic), /Cyclic reference/);
  // Open session + cursor objects are still referenced from JS here; close() must not wait for them.
  const session = await client.startSession();
  const cursor = await client.collection(DB, 'never').findCursor({});
  await client.close();
  void session;
  void cursor;
});
