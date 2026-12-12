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

test('RedisClient validates option values', () => {
  const url = 'redis://127.0.0.1:6379';
  assert.throws(() => RedisClient.connect(url, { ca: 'not a pem' }), /no PEM certificates/);
  assert.throws(() => RedisClient.connect('not a url'), /Invalid Redis URL/);
});

test('command() rejects connection-state commands before touching the pool', async () => {
  const client = RedisClient.connect('redis://127.0.0.1:1'); // nothing listens here: must not connect
  for (const args of [
    ['SELECT', '1'],
    ['select', '2'],
    ['MULTI'],
    ['WATCH', 'k'],
    ['MONITOR'],
    ['SUBSCRIBE', 'c'],
    ['CLIENT', 'SETNAME', 'x'],
    ['AUTH', 'pw'],
  ]) {
    await assert.rejects(client.command(args), (e) => e.code === 'REDIS_BLOCKED_COMMAND', args.join(' '));
  }
  await assert.rejects(client.pipeline([['GET', 'a'], ['MULTI']]), (e) => e.code === 'REDIS_BLOCKED_COMMAND' && e.commandIndex === '1');
  await assert.rejects(client.pipeline([['GET', 'a'], []]), (e) => e.code === 'REDIS_PARAM' && e.commandIndex === '1');
  await assert.rejects(client.command([]), (e) => e.code === 'REDIS_PARAM');
  assert.throws(() => client.subscribe([], () => {}), /at least one channel/);
});

test('connection failures reject with a REDIS_* code and respect connectTimeoutMs', async () => {
  const client = RedisClient.connect('redis://127.0.0.1:1', { connectTimeoutMs: 500 });
  await assert.rejects(client.get('k'), (e) => /^REDIS_/.test(e.code));
  client.close();
  await assert.rejects(client.get('k'), (e) => e.code === 'REDIS_POOL_CLOSED');
});

// --- integration tests: run against a real server with FERRO_REDIS_URL=redis://host:port ---
const url = process.env.FERRO_REDIS_URL;
const live = { skip: url ? false : 'set FERRO_REDIS_URL to run the Redis integration tests' };
const prefix = `ferro:test:${process.pid}:`;

test('server errors carry the Redis error code', live, async () => {
  const client = RedisClient.connect(url);
  try {
    await client.set(`${prefix}str`, 'v');
    await assert.rejects(client.command(['LPUSH', `${prefix}str`, 'x']), (e) => e.code === 'WRONGTYPE');
    await assert.rejects(client.command(['NOSUCHCOMMAND']), (e) => e.code === 'ERR');
    await assert.rejects(client.incrBy(`${prefix}str`, 1), (e) => e.code === 'ERR' || e.code === 'REDIS_CLIENT');
  } finally {
    await client.del([`${prefix}str`]);
    client.close();
  }
});

test('getBuffer / setBuffer / commandBuffer round-trip binary data; string reads reject REDIS_BINARY', live, async () => {
  const client = RedisClient.connect(url);
  const key = `${prefix}bin`;
  const bytes = Buffer.from([0xff, 0xfe, 0x00, 0x80, 0x41]);
  try {
    await client.setBuffer(key, bytes);
    assert.deepEqual(await client.getBuffer(key), bytes);
    assert.equal(await client.getBuffer(`${prefix}missing`), null);
    await assert.rejects(client.get(key), (e) => e.code === 'REDIS_CLIENT' || /UTF-8|utf8|valid/i.test(e.message));
    await assert.rejects(client.command(['GET', key]), (e) => e.code === 'REDIS_BINARY');
    assert.deepEqual(await client.commandBuffer(['GET', key]), bytes);
    await client.commandBuffer(['SET', Buffer.from(`${prefix}bin2`), bytes]);
    assert.deepEqual(await client.commandBuffer(['MGET', key, `${prefix}bin2`]), [bytes, bytes]);
    await client.setBuffer(`${prefix}ttl`, Buffer.from('x'), 60);
    assert.ok((await client.ttl(`${prefix}ttl`)) > 0);
  } finally {
    await client.del([key, `${prefix}bin2`, `${prefix}ttl`]);
    client.close();
  }
});

test('pipeline reports the failing command, supports ignoreErrors and atomic', live, async () => {
  const client = RedisClient.connect(url);
  const [a, s] = [`${prefix}pa`, `${prefix}ps`];
  try {
    await client.set(s, 'str');
    assert.deepEqual(await client.pipeline([['SET', a, '1'], ['INCR', a], ['GET', a]]), ['OK', 2, '2']);
    await assert.rejects(
      client.pipeline([['SET', a, '1'], ['LPUSH', s, 'x'], ['GET', a]]),
      (e) => e.code === 'WRONGTYPE' && e.commandIndex === '1' && /LPUSH/.test(e.message),
    );
    const mixed = await client.pipeline([['GET', a], ['LPUSH', s, 'x'], ['GET', a]], { ignoreErrors: true });
    assert.equal(mixed[0], '1');
    assert.ok(mixed[1] instanceof Error);
    assert.equal(mixed[1].code, 'WRONGTYPE');
    assert.equal(mixed[2], '1');
    assert.deepEqual(await client.pipeline([['INCR', a], ['INCR', a]], { atomic: true }), [2, 3]);
    assert.deepEqual(await client.pipeline([]), []);
  } finally {
    await client.del([a, s]);
    client.close();
  }
});

test('rateLimit counts, blocks, and re-arms a missing TTL', live, async () => {
  const client = RedisClient.connect(url);
  const key = `${prefix}rl`;
  try {
    const r1 = await client.rateLimit(key, 2, 30);
    assert.deepEqual([r1.allowed, r1.count, r1.remaining], [true, 1, 1]);
    assert.ok(r1.resetInSeconds > 0 && r1.resetInSeconds <= 30);
    await client.rateLimit(key, 2, 30);
    const r3 = await client.rateLimit(key, 2, 30);
    assert.deepEqual([r3.allowed, r3.count, r3.remaining], [false, 3, 0]);
    // A key that lost its TTL (e.g. PERSIST, or a crash between INCR and EXPIRE) must not stay blocked forever.
    await client.command(['PERSIST', key]);
    assert.equal(await client.ttl(key), -1);
    const r4 = await client.rateLimit(key, 2, 30);
    assert.ok(r4.resetInSeconds > 0);
    assert.ok((await client.ttl(key)) > 0);
    await assert.rejects(client.rateLimit(key, 0, 30), (e) => e.code === 'REDIS_PARAM');
  } finally {
    await client.del([key]);
    client.close();
  }
});

test('scan walks keys in batches until null', live, async () => {
  const client = RedisClient.connect(url);
  const keys = Array.from({ length: 25 }, (_, i) => `${prefix}scan:${i}`);
  try {
    await Promise.all(keys.map((k) => client.set(k, '1')));
    const scanner = client.scan({ pattern: `${prefix}scan:*`, count: 5 });
    const seen = new Set();
    let batches = 0;
    for (let batch = await scanner.next(); batch !== null; batch = await scanner.next()) {
      batches++;
      batch.forEach((k) => seen.add(k));
    }
    assert.deepEqual([...seen].sort(), [...keys].sort());
    assert.ok(batches > 1);
    assert.equal(await scanner.next(), null);
  } finally {
    await client.del(keys);
    client.close();
  }
});

test('subscribe delivers channel and pattern messages and stops on close', live, async () => {
  const client = RedisClient.connect(url);
  const channel = `${prefix}chan`;
  const received = [];
  const sub = client.subscribe([channel], (err, msg) => { if (!err) received.push(msg); }, [`${prefix}pat:*`]);
  try {
    await sub.ready();
    await client.command(['PUBLISH', channel, 'héllo']);
    await client.command(['PUBLISH', `${prefix}pat:x`, 'via-pattern']);
    for (let i = 0; i < 50 && received.length < 2; i++) await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(received.find((m) => m.channel === channel), { channel, payload: 'héllo' });
    const pat = received.find((m) => m.channel === `${prefix}pat:x`);
    assert.equal(pat.payload, 'via-pattern');
    assert.equal(pat.pattern, `${prefix}pat:*`);
    sub.close();
    await new Promise((r) => setTimeout(r, 100));
    const before = received.length;
    await client.command(['PUBLISH', channel, 'after-close']);
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(received.length, before);
  } finally {
    sub.close();
    client.close();
  }
});

test('responseTimeoutMs and poolTimeoutMs reject with REDIS_TIMEOUT / REDIS_POOL_TIMEOUT', live, async () => {
  const slow = RedisClient.connect(url, { responseTimeoutMs: 200 });
  const tiny = RedisClient.connect(url, { maxSize: 1, poolTimeoutMs: 150, responseTimeoutMs: 0 });
  try {
    await assert.rejects(slow.command(['BLPOP', `${prefix}never`, '2']), (e) => e.code === 'REDIS_TIMEOUT');
    const blocker = tiny.command(['BLPOP', `${prefix}never2`, '1']); // holds the only connection ~1s
    await new Promise((r) => setTimeout(r, 50));
    await assert.rejects(tiny.get('k'), (e) => e.code === 'REDIS_POOL_TIMEOUT');
    assert.equal(await blocker, null);
  } finally {
    slow.close();
    tiny.close();
  }
});

test('RESP3 replies map to objects, sets and booleans', live, async () => {
  const client = RedisClient.connect(`${url}${url.includes('?') ? '&' : '?'}protocol=resp3`);
  const [h, st] = [`${prefix}h`, `${prefix}set`];
  try {
    await client.command(['HSET', h, 'a', '1', 'b', '2']);
    assert.deepEqual(await client.command(['HGETALL', h]), { a: '1', b: '2' });
    await client.command(['SADD', st, 'x', 'y']);
    assert.deepEqual((await client.command(['SMEMBERS', st])).sort(), ['x', 'y']);
    assert.equal(await client.command(['SISMEMBER', st, 'x']), 1);
    assert.equal(await client.command(['EXISTS', 'nope']), 0);
    assert.equal(await client.command(['GET', 'nope']), null);
  } finally {
    await client.del([h, st]);
    client.close();
  }
});
