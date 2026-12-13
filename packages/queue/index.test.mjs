import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import net from 'node:net';
import test from 'node:test';
import { Queue, QueueWorker, nextCronTimestamp } from './index.js';

// ---------------------------------------------------------------------------
// Offline unit tests (always run, no Redis required)
// ---------------------------------------------------------------------------

test('nextCronTimestamp: every minute & strictly after boundary', () => {
  const base = Date.UTC(2026, 0, 1, 10, 0, 0, 0); // 2026-01-01T10:00:00.000Z
  assert.equal(nextCronTimestamp('* * * * *', base), Date.UTC(2026, 0, 1, 10, 1, 0, 0));

  const subSecond = Date.UTC(2026, 0, 1, 10, 0, 59, 999);
  assert.equal(nextCronTimestamp('* * * * *', subSecond), Date.UTC(2026, 0, 1, 10, 1, 0, 0));
});

test('nextCronTimestamp: steps, ranges, lists, and weekdays', () => {
  const base = Date.UTC(2026, 0, 1, 10, 2, 0); // Thursday
  assert.equal(nextCronTimestamp('*/15 * * * *', base), Date.UTC(2026, 0, 1, 10, 15, 0));
  assert.equal(nextCronTimestamp('15,45 10 * * *', base), Date.UTC(2026, 0, 1, 10, 15, 0));

  // Friday evening -> next Monday 09:00 UTC
  const friEvening = Date.UTC(2026, 0, 2, 18, 0, 0); // 2026-01-02 is Friday
  assert.equal(nextCronTimestamp('0 9-17 * * 1-5', friEvening), Date.UTC(2026, 0, 5, 9, 0, 0));

  // Sunday represented as 7 equals 0
  assert.equal(
    nextCronTimestamp('0 0 * * 7', friEvening),
    nextCronTimestamp('0 0 * * 0', friEvening),
  );
  assert.equal(nextCronTimestamp('0 0 * * 7', friEvening), Date.UTC(2026, 0, 4, 0, 0, 0));
});

test('nextCronTimestamp: timezone offset (UTC+6 Dhaka) and leap year', () => {
  // 09:00 UTC+6 == 03:00 UTC
  const before = Date.UTC(2026, 0, 1, 2, 30, 0);
  assert.equal(nextCronTimestamp('0 9 * * *', before, 360), Date.UTC(2026, 0, 1, 3, 0, 0));

  // Leap day: 2026 -> 2028-02-29T00:00:00Z
  const in2026 = Date.UTC(2026, 0, 1, 0, 0, 0);
  assert.equal(nextCronTimestamp('0 0 29 2 *', in2026), Date.UTC(2028, 1, 29, 0, 0, 0));
});

test('nextCronTimestamp: rejects invalid expressions and timezone offsets', () => {
  assert.throws(() => nextCronTimestamp('* * * *'), /5 fields/);
  assert.throws(() => nextCronTimestamp('*/0 * * * *'), /> 0/);
  assert.throws(() => nextCronTimestamp('60 * * * *'), /out of bounds/);
  assert.throws(() => nextCronTimestamp('5-2 * * * *'), /start > end/);
  assert.throws(() => nextCronTimestamp('0 0 31 2 *'), /no upcoming fire time/);
  assert.throws(() => nextCronTimestamp('* * * * *', Date.now(), 900), /tzOffsetMinutes/);
  assert.throws(() => nextCronTimestamp('* * * * *', Date.now(), -800), /tzOffsetMinutes/);
});

test('Queue & QueueWorker input validation', async () => {
  assert.throws(() => Queue.connect('redis://127.0.0.1:6379', '   '), /queueName cannot be empty/);
  assert.throws(
    () => Queue.connect('redis://127.0.0.1:6379', 'jobs', { prefix: '' }),
    /prefix cannot be empty/,
  );
  assert.throws(
    () => QueueWorker.start('redis://127.0.0.1:6379', '', () => {}),
    /queueName cannot be empty/,
  );

  const q = Queue.connect('redis://127.0.0.1:6379', 'validation-test');
  await assert.rejects(
    () => q.upsertSchedule('s1', 'job', {}, { everyMs: 50 }),
    /everyMs must be >= 100/,
  );
  await assert.rejects(
    () => q.upsertSchedule('s1', 'job', {}, {}),
    /exactly one of everyMs or cron/,
  );
  await assert.rejects(
    () => q.upsertSchedule('s1', 'job', {}, { everyMs: 1000, cron: '* * * * *' }),
    /exactly one of everyMs or cron/,
  );
  await assert.rejects(
    () => q.upsertSchedule('s1', 'job', {}, { cron: 'bad cron' }),
    /Invalid cron/,
  );
  q.close();
});

// ---------------------------------------------------------------------------
// Live Redis integration tests (auto-spawns ephemeral redis-server if present)
// ---------------------------------------------------------------------------

async function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      srv.close(() => resolve(addr.port));
    });
    srv.on('error', reject);
  });
}

async function startEphemeralRedis() {
  if (process.env.REDIS_URL) {
    return { url: process.env.REDIS_URL, stop: async () => {} };
  }
  const port = await getFreePort();
  const proc = spawn(
    'redis-server',
    ['--port', String(port), '--save', '', '--appendonly', 'no', '--loglevel', 'warning'],
    { stdio: 'ignore' },
  );

  const ready = await new Promise((resolve) => {
    let settled = false;
    proc.on('error', () => {
      if (!settled) {
        settled = true;
        resolve(false);
      }
    });
    const deadline = Date.now() + 3000;
    const poll = () => {
      if (settled) return;
      const sock = net.connect(port, '127.0.0.1');
      sock.once('connect', () => {
        sock.destroy();
        settled = true;
        resolve(true);
      });
      sock.once('error', () => {
        sock.destroy();
        if (Date.now() > deadline) {
          settled = true;
          resolve(false);
        } else {
          setTimeout(poll, 50);
        }
      });
    };
    setTimeout(poll, 50);
  });

  if (!ready) {
    proc.kill('SIGKILL');
    return null;
  }

  return {
    url: `redis://127.0.0.1:${port}`,
    stop: async () => {
      proc.kill('SIGTERM');
      await new Promise((r) => proc.once('exit', r));
    },
  };
}

async function waitFor(fn, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await fn()) return;
    await new Promise((r) => setTimeout(r, 30));
  }
  throw new Error(`Timed out waiting for condition after ${timeoutMs}ms`);
}

test('End-to-end Redis queue lifecycle', async (t) => {
  const redis = await startEphemeralRedis();
  if (!redis) {
    t.skip('No local redis-server or REDIS_URL available');
    return;
  }

  const prefix = `ferroq_test_${Date.now()}`;
  const queue = Queue.connect(redis.url, 'emails', {
    prefix,
    defaultAttempts: 3,
    defaultBackoffMs: 50,
  });

  let worker = null;
  try {
    // 1. Ping
    assert.equal(await queue.ping(), 'PONG');

    // 2. Enqueue batch on cold Redis (tests NOSCRIPT auto-load recovery)
    const batchIds = await queue.enqueueBatch([
      { name: 'batch', data: { idx: 1 } },
      { name: 'batch', data: { idx: 2 } },
      { name: 'batch', data: { idx: 3 }, options: { jobId: 'dedup-1' } },
      // Duplicate jobId is ignored atomically
      { name: 'batch', data: { idx: 999 }, options: { jobId: 'dedup-1' } },
    ]);
    assert.equal(batchIds.length, 4);
    assert.equal((await queue.getCounts()).waiting, 3);

    // 3. Process batch + non-void return values + sync handler
    const seen = [];
    worker = QueueWorker.start(
      redis.url,
      'emails',
      async (job) => {
        if (job.name === 'batch') {
          seen.push(job.data.idx);
          return { processed: true }; // non-undefined return value must work
        }
        if (job.name === 'flaky') {
          if (job.attemptsMade < 3) {
            throw new Error(`boom-${job.attemptsMade}`);
          }
          seen.push('flaky-ok');
          return;
        }
        if (job.name === 'always-fail') {
          throw new Error('permanent failure');
        }
        if (job.name === 'slow') {
          await new Promise((r) => setTimeout(r, 1300));
          seen.push('slow-done');
          return;
        }
        if (job.name === 'tick') {
          seen.push('tick');
          return;
        }
      },
      { prefix, concurrency: 4, lockDurationMs: 1000, pollIntervalMs: 30 },
    );

    await waitFor(() => seen.filter((x) => typeof x === 'number').length === 3);
    assert.deepEqual(
      seen.filter((x) => typeof x === 'number').sort(),
      [1, 2, 3],
    );

    // 4. Delayed job + exponential backoff retry
    await queue.enqueue('flaky', { n: 1 }, { delayMs: 80, attempts: 3, backoffMs: 50 });
    await waitFor(() => seen.includes('flaky-ok'), 5000);

    // 5. Failed job inspection & manual retry
    const failId = await queue.enqueue('always-fail', { reason: 'test' }, { attempts: 1 });
    await waitFor(async () => (await queue.getCounts()).failed === 1);
    const failed = await queue.getFailed(10);
    assert.equal(failed.length, 1);
    assert.equal(failed[0].id, failId);
    assert.equal(failed[0].name, 'always-fail');
    assert.match(failed[0].error, /permanent failure/);
    assert.equal(failed[0].attemptsMade, 1);

    // Retry the failed job (will fail again since handler throws, verifying retryFailed resets state)
    assert.equal(await queue.retryFailed(failId), true);
    assert.equal(await queue.retryFailed('non-existent-id'), false);
    await waitFor(async () => (await queue.getCounts()).failed === 1);

    // 6. Repeatable schedule (`everyMs`) + removeSchedule
    await queue.upsertSchedule('heartbeat', 'tick', { ok: true }, { everyMs: 150 });
    await waitFor(() => seen.filter((x) => x === 'tick').length >= 1, 4000);
    assert.equal(await queue.removeSchedule('heartbeat'), true);
    assert.equal(await queue.removeSchedule('heartbeat'), false);

    // 7. Long-running job exceeds lockDurationMs (1000ms) -> lock renewal keeps it from stalling
    await queue.enqueue('slow', {});
    await waitFor(() => seen.includes('slow-done'), 4000);
    assert.equal(
      seen.filter((x) => x === 'slow-done').length,
      1,
      'slow job must execute exactly once thanks to lock renewal',
    );

    // 8. Graceful shutdown (idempotent double close)
    await worker.close();
    await worker.close();

    // 9. Drain waiting & delayed jobs
    await queue.enqueue('drained-1', {});
    await queue.enqueue('drained-2', {}, { delayMs: 60_000 });
    assert.equal(await queue.drain(), 2);
    const finalCounts = await queue.getCounts();
    assert.equal(finalCounts.waiting, 0);
    assert.equal(finalCounts.delayed, 0);

    // 10. Synchronous processor returning a value and throwing synchronously
    const syncQueue = Queue.connect(redis.url, 'sync-jobs', { prefix });
    const syncSeen = [];
    const syncWorker = QueueWorker.start(
      redis.url,
      'sync-jobs',
      (job) => {
        if (job.name === 'sync-fail') {
          throw new Error('sync boom');
        }
        syncSeen.push(job.data.v);
        return 42;
      },
      { prefix, pollIntervalMs: 30 },
    );
    try {
      await syncQueue.enqueue('sync-ok', { v: 'hello' });
      await syncQueue.enqueue('sync-fail', {}, { attempts: 1 });
      await waitFor(() => syncSeen.includes('hello'));
      await waitFor(async () => (await syncQueue.getCounts()).failed === 1);
      const syncFailed = await syncQueue.getFailed(5);
      assert.equal(syncFailed.length, 1);
      assert.match(syncFailed[0].error, /sync boom/);
    } finally {
      await syncWorker.close();
      syncQueue.close();
    }
  } finally {
    if (worker) {
      await worker.close();
    }
    queue.close();
    await redis.stop();
  }
});

// ---------------------------------------------------------------------------
// Phase 6: correctness, scheduling and features
// ---------------------------------------------------------------------------

test('nextCronTimestamp: a field starting with * counts as a wildcard (Vixie AND rule)', () => {
  const base = Date.UTC(2026, 0, 1, 0, 0, 0); // Thursday
  // dom `*/2` is "unrestricted", so the Monday restriction applies: Monday Jan 5 (odd day), not Jan 3.
  assert.equal(nextCronTimestamp('0 0 */2 * 1', base), Date.UTC(2026, 0, 5, 0, 0, 0));
  // Both restricted (no leading *): either matches. Jan 3 is day 3 (listed), so it fires first.
  assert.equal(nextCronTimestamp('0 0 3,10 * 1', base), Date.UTC(2026, 0, 3, 0, 0, 0));
});

test('nextCronTimestamp: IANA time zones follow DST', () => {
  // Asia/Dhaka is UTC+6 all year.
  assert.equal(
    nextCronTimestamp('0 9 * * *', Date.UTC(2026, 0, 1, 2, 30), undefined, 'Asia/Dhaka'),
    Date.UTC(2026, 0, 1, 3, 0),
  );
  // New York: 09:00 is 14:00Z in winter and 13:00Z in summer.
  assert.equal(nextCronTimestamp('0 9 * * *', Date.UTC(2026, 0, 14, 20), undefined, 'America/New_York'), Date.UTC(2026, 0, 15, 14, 0));
  assert.equal(nextCronTimestamp('0 9 * * *', Date.UTC(2026, 6, 14, 20), undefined, 'America/New_York'), Date.UTC(2026, 6, 15, 13, 0));
  // Spring forward 2026-03-08: 02:30 never exists, so that day is skipped (next: Mar 9, 02:30 EDT = 06:30Z).
  assert.equal(nextCronTimestamp('30 2 * * *', Date.UTC(2026, 2, 7, 12), undefined, 'America/New_York'), Date.UTC(2026, 2, 9, 6, 30));
  // Fall back 2026-11-01: 01:30 happens twice but fires once (first: 01:30 EDT = 05:30Z, then next day).
  const first = nextCronTimestamp('30 1 * * *', Date.UTC(2026, 9, 31, 12), undefined, 'America/New_York');
  assert.equal(first, Date.UTC(2026, 10, 1, 5, 30));
  assert.equal(nextCronTimestamp('30 1 * * *', first, undefined, 'America/New_York'), Date.UTC(2026, 10, 2, 6, 30));
  assert.throws(() => nextCronTimestamp('* * * * *', 0, 60, 'Asia/Dhaka'), /either timezone or tzOffsetMinutes/);
  assert.throws(() => nextCronTimestamp('* * * * *', 0, undefined, 'Mars/Olympus'), /Unknown IANA time zone/);
});

/** Minimal RESP2 client for poking at Redis state the public API can't reach. */
function rawRedis(url) {
  const { port } = new URL(url);
  const encode = (args) => `*${args.length}\r\n${args.map((a) => `$${Buffer.byteLength(String(a))}\r\n${a}\r\n`).join('')}`;
  const parse = (buf, at = 0) => {
    const line = (from) => {
      const end = buf.indexOf('\r\n', from);
      return end === -1 ? null : { text: buf.toString('utf8', from, end), next: end + 2 };
    };
    const head = line(at + 1);
    if (!head) return null;
    switch (String.fromCharCode(buf[at])) {
      case '+': return { value: head.text, next: head.next };
      case '-': return { value: new Error(head.text), next: head.next };
      case ':': return { value: Number(head.text), next: head.next };
      case '$': {
        const len = Number(head.text);
        if (len === -1) return { value: null, next: head.next };
        if (buf.length < head.next + len + 2) return null;
        return { value: buf.toString('utf8', head.next, head.next + len), next: head.next + len + 2 };
      }
      case '*': {
        const count = Number(head.text);
        const items = [];
        let next = head.next;
        for (let i = 0; i < count; i++) {
          const item = parse(buf, next);
          if (!item) return null;
          items.push(item.value);
          next = item.next;
        }
        return { value: items, next };
      }
      default: throw new Error('bad RESP');
    }
  };
  return (...args) =>
    new Promise((resolve, reject) => {
      const sock = net.connect(Number(port), '127.0.0.1');
      let data = Buffer.alloc(0);
      sock.on('data', (chunk) => {
        data = Buffer.concat([data, chunk]);
        const reply = parse(data);
        if (reply) {
          sock.destroy();
          reply.value instanceof Error ? reject(reply.value) : resolve(reply.value);
        }
      });
      sock.on('error', reject);
      sock.write(encode(args));
    });
}

async function withRedis(t, fn) {
  const redis = await startEphemeralRedis();
  if (!redis) {
    t.skip('No local redis-server or REDIS_URL available');
    return;
  }
  const prefix = `fq_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
  const toClose = [];
  const ctx = {
    url: redis.url,
    prefix,
    raw: rawRedis(redis.url),
    key: (queue, suffix) => `{${prefix}:${queue}}:${suffix}`,
    queue: (name, options) => {
      const q = Queue.connect(redis.url, name, { prefix, ...options });
      toClose.push(() => q.close());
      return q;
    },
    worker: (name, processor, options) => {
      const w = QueueWorker.start(redis.url, name, processor, { prefix, pollIntervalMs: 20, maintenanceIntervalMs: 100, ...options });
      toClose.push(() => w.close());
      return w;
    },
  };
  try {
    await fn(ctx);
  } finally {
    for (const close of toClose.reverse()) await close();
    await redis.stop();
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

test('keys share one {prefix:queue} hash tag (Redis Cluster ready)', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('tagged');
    await q.enqueue('a', {}, { delayMs: 60_000 });
    await q.enqueue('b', {}, { priority: 3 });
    await q.enqueue('c', {});
    // Scoped to this test's unique prefix so keys of other tests on a shared REDIS_URL don't count.
    const keys = (await r.raw('KEYS', `*${r.prefix}*`)).sort();
    assert.ok(keys.every((k) => k.startsWith(`{${r.prefix}:tagged}:`)), keys.join(', '));
    assert.ok(keys.includes(r.key('tagged', 'wait')) && keys.includes(r.key('tagged', 'prio')) && keys.includes(r.key('tagged', 'delayed')));
  });
});

test('a worker that lost its lock cannot complete the job or touch it (lock token)', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('locks');
    const events = [];
    const errors = [];
    let calls = 0;
    let releaseFirst;
    const firstDone = new Promise((res) => { releaseFirst = res; });
    r.worker(
      'locks',
      async () => {
        calls += 1;
        if (calls === 1) await firstDone; // the "slow" original run
      },
      { concurrency: 2, lockDurationMs: 1000, onEvent: (e) => events.push(e), onError: (e) => errors.push(e) },
    );
    const id = await q.enqueue('job', { v: 1 }, { jobId: 'locked-1' });
    await waitFor(() => calls === 1);
    assert.equal((await q.getJob(id)).state, 'active');

    // Simulate the lock expiring (e.g. a long GC pause): the stall sweep re-queues the job and a
    // second run starts and completes while the first handler is still going.
    await r.raw('ZADD', r.key('locks', 'active'), '1', id);
    await waitFor(() => calls === 2 && events.some((e) => e.type === 'completed'));
    assert.ok(events.some((e) => e.type === 'stalled' && e.jobId === id && e.willRetry === true));
    assert.equal(await q.getJob(id), null);

    // Let the first run's heartbeat tick (every lockDuration / 2 = 500ms): it must notice the lost lock.
    await waitFor(() => errors.some((e) => e.code === 'QUEUE_LOCK_LOST'), 3000);
    // The original handler finally finishes: its completion must be rejected, not applied.
    releaseFirst();
    await waitFor(() => events.some((e) => e.type === 'lockLost' && e.jobId === id));
    assert.equal((await q.getCounts()).failed, 0);
    assert.equal(events.filter((e) => e.type === 'completed').length, 1);
    assert.ok(errors.some((e) => e.code === 'QUEUE_LOCK_LOST'), 'the lost heartbeat is reported');
  });
});

test('maintenance keeps running while every concurrency slot is busy', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('busy');
    let release;
    const gate = new Promise((res) => { release = res; });
    r.worker('busy', () => gate, { concurrency: 1 });
    await q.enqueue('blocker', {});
    await waitFor(async () => (await q.getCounts()).active === 1);

    await q.enqueue('later', {}, { delayMs: 100 });
    await q.upsertSchedule('tick', 'tick', {}, { everyMs: 150 });
    await waitFor(async () => (await q.getCounts()).delayed === 0, 3000); // promoted although the only slot is busy
    await waitFor(async () => (await q.getCounts()).waiting >= 3, 3000); // schedule keeps firing too
    release();
  });
});

test('retryFailed is atomic: concurrent retries re-queue the job exactly once', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('retry');
    const failedJob = await q.enqueue('f', {}, { attempts: 1 });
    const w = r.worker('retry', () => { throw new Error('nope'); });
    await waitFor(async () => (await q.getCounts()).failed === 1);
    await w.close();
    const results = await Promise.all(Array.from({ length: 6 }, () => q.retryFailed(failedJob)));
    assert.equal(results.filter(Boolean).length, 1);
    const counts = await q.getCounts();
    assert.deepEqual([counts.waiting, counts.failed], [1, 0]);
    assert.equal((await q.getJob(failedJob)).state, 'waiting');
  });
});

test('upsertSchedule keeps the pending fire time unless the interval, cron or zone changes', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('sched');
    const score = async () => Number(await r.raw('ZSCORE', r.key('sched', 'sched'), 'nightly'));
    await q.upsertSchedule('nightly', 'job', { v: 1 }, { everyMs: 60_000 });
    const first = await score();
    await sleep(60);
    await q.upsertSchedule('nightly', 'job', { v: 2 }, { everyMs: 60_000, attempts: 5 }); // e.g. a redeploy
    assert.equal(await score(), first);
    assert.equal(JSON.parse(await r.raw('HGET', r.key('sched', 'sched:nightly'), 'data')).v, 2);
    await q.upsertSchedule('nightly', 'job', { v: 2 }, { everyMs: 120_000 });
    assert.ok((await score()) > first);
    const cronFirst = (await q.upsertSchedule('c', 'job', {}, { cron: '0 9 * * *', timezone: 'Asia/Dhaka' }), Number(await r.raw('ZSCORE', r.key('sched', 'sched'), 'c')));
    assert.equal(cronFirst, nextCronTimestamp('0 9 * * *', Date.now(), undefined, 'Asia/Dhaka'));
    await assert.rejects(q.upsertSchedule('c', 'job', {}, { cron: '0 9 * * *', timezone: 'Nope/Zone' }), (e) => e.code === 'QUEUE_PARAM' && /time zone/.test(e.message));
    await assert.rejects(q.upsertSchedule('c', 'job', {}, { cron: '0 9 * * *', timezone: 'Asia/Dhaka', tzOffsetMinutes: 60 }), /either timezone or tzOffsetMinutes/);
  });
});

test('schedules advance from their previous fire time; broken entries cannot block the rest', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('sched2');
    const errors = [];
    const schedKey = r.key('sched2', 'sched');
    const metaKey = (id) => r.key('sched2', `sched:${id}`);
    // 25 due entries that can never fire (no definition / garbage definition) plus one good one.
    for (let i = 0; i < 25; i++) {
      if (i % 2) {
        await r.raw('ZADD', schedKey, '1', `ghost-${i}`);
      } else {
        await r.raw('ZADD', schedKey, '1', `bad-${i}`);
        await r.raw('HSET', metaKey(`bad-${i}`), 'everyMs', 'abc', 'name', 'x', 'data', 'null');
      }
    }
    const origin = Date.now() - 1000;
    await r.raw('ZADD', schedKey, String(origin), 'good');
    await r.raw('HSET', metaKey('good'), 'name', 'tick', 'data', '{}', 'everyMs', '300', 'cron', '', 'maxAttempts', '3', 'backoffMs', '100', 'failedTtlSec', '60');

    r.worker('sched2', () => {}, { concurrency: 1, onError: (e) => errors.push(e) });
    await waitFor(async () => Number(await r.raw('ZSCORE', schedKey, 'good')) > origin, 5000);
    const next = Number(await r.raw('ZSCORE', schedKey, 'good'));
    assert.equal((next - origin) % 300, 0, 'next fire stays on the original 300ms grid (no drift)');
    assert.ok(next > Date.now() - 50);
    assert.equal(await r.raw('ZSCORE', schedKey, 'ghost-1'), null, 'schedules without a definition are dropped');
    assert.ok(Number(await r.raw('ZSCORE', schedKey, 'bad-0')) > Date.now(), 'unusable schedules are pushed forward');
    assert.ok(errors.some((e) => e.code === 'QUEUE_BAD_SCHEDULE'));
  });
});

test('completed and failed history is trimmed (keepCompleted / keepFailed)', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('trim');
    const ids = [];
    for (let i = 0; i < 12; i++) ids.push(await q.enqueue('ok', { i }, { removeOnComplete: false, jobId: `ok-${i}` }));
    const w = r.worker('trim', () => {}, { concurrency: 1, keepCompleted: 5, keepFailed: 2 });
    await waitFor(async () => (await q.getJob('ok-11'))?.state === 'completed');
    await waitFor(async () => (await q.getCounts()).completed <= 5, 3000);
    assert.equal((await q.getCounts()).completed, 5);
    assert.equal(await q.getJob('ok-0'), null, 'trimmed jobs lose their hash too');
    assert.equal((await q.getJob('ok-11')).state, 'completed');
    await w.close();

    const failing = r.worker('trim', () => { throw new Error('x'); }, { concurrency: 1, keepFailed: 2 });
    for (let i = 0; i < 5; i++) await q.enqueue('bad', {}, { attempts: 1, jobId: `bad-${i}` });
    await waitFor(async () => (await q.getCounts()).failed === 5);
    await waitFor(async () => (await q.getCounts()).failed <= 2, 3000);
    assert.equal((await q.getCounts()).failed, 2);
    await failing.close();
  });
});

test('jobTimeoutMs fails a hung attempt; closeTimeoutMs bounds close()', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('timeouts');
    const events = [];
    const errors = [];
    r.worker('timeouts', () => new Promise(() => {}), {
      concurrency: 1,
      jobTimeoutMs: 300,
      closeTimeoutMs: 400,
      onEvent: (e) => events.push(e),
      onError: (e) => errors.push(e),
    });
    await q.enqueue('hang', {}, { attempts: 1 });
    await waitFor(async () => (await q.getCounts()).failed === 1, 3000);
    const [failed] = await q.getFailed(1);
    assert.match(failed.error, /Job timed out after 300 ms/);
    assert.ok(events.some((e) => e.type === 'failed' && e.willRetry === false && /timed out/.test(e.error)));
  });

  await withRedis(t, async (r) => {
    const q = r.queue('closing');
    const errors = [];
    const w = r.worker('closing', () => new Promise(() => {}), { concurrency: 1, closeTimeoutMs: 400, onError: (e) => errors.push(e) });
    await q.enqueue('hang', {});
    await waitFor(async () => (await q.getCounts()).active === 1);
    const t0 = Date.now();
    await w.close();
    assert.ok(Date.now() - t0 < 3000, `close took ${Date.now() - t0}ms`);
    assert.ok(errors.some((e) => e.code === 'QUEUE_CLOSE_TIMEOUT'));
    assert.equal((await q.getCounts()).active, 1, 'the abandoned job stays active until stall recovery picks it up');
  });
});

test('retry backoff is capped and jittered', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('backoff');
    const delayedKey = r.key('backoff', 'delayed');
    r.worker('backoff', () => { throw new Error('again'); }, { concurrency: 1, maxBackoffMs: 300, backoffJitter: 0 });
    await q.enqueue('capped', {}, { attempts: 3, backoffMs: 3_600_000, jobId: 'capped' });
    await waitFor(async () => (await r.raw('ZSCORE', delayedKey, 'capped')) !== null, 3000);
    const wait = Number(await r.raw('ZSCORE', delayedKey, 'capped')) - Date.now();
    assert.ok(wait <= 320, `capped retry delay was ${wait}ms`);
    await waitFor(async () => (await q.getCounts()).failed === 1, 5000);
  });

  await withRedis(t, async (r) => {
    const q = r.queue('jitter');
    const delayedKey = r.key('jitter', 'delayed');
    const delays = [];
    r.worker('jitter', () => { throw new Error('once'); }, { concurrency: 4, backoffJitter: 0.5 });
    for (let i = 0; i < 12; i++) await q.enqueue('j', {}, { attempts: 2, backoffMs: 10_000, jobId: `j${i}` });
    await waitFor(async () => (await q.getCounts()).delayed === 12, 3000);
    for (let i = 0; i < 12; i++) delays.push(Number(await r.raw('ZSCORE', delayedKey, `j${i}`)) - Date.now());
    assert.ok(delays.every((d) => d > 4_000 && d < 15_100), delays.join(','));
    assert.ok(new Set(delays.map((d) => Math.round(d / 250))).size > 2, 'delays are spread out');
  });
});

test('priority jobs run first (lowest number first, FIFO within a level); pause/resume gate claiming', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('prio');
    await q.pause();
    assert.equal(await q.isPaused(), true);
    for (const name of ['n1', 'n2']) await q.enqueue(name, {});
    await q.enqueue('p3', {}, { priority: 3 });
    await q.enqueue('p1a', {}, { priority: 1 });
    await q.enqueue('n3', {});
    await q.enqueue('p1b', {}, { priority: 1 });
    await q.enqueue('p2', {}, { priority: 2 });
    const counts = await q.getCounts();
    assert.deepEqual([counts.waiting, counts.paused], [7, true]);
    await assert.rejects(q.enqueue('bad', {}, { priority: 101 }), (e) => e.code === 'QUEUE_PARAM' && /priority/.test(e.message));

    const order = [];
    r.worker('prio', (job) => { order.push(job.name); }, { concurrency: 1 });
    await sleep(300);
    assert.deepEqual(order, [], 'a paused queue is not claimed');
    await q.resume();
    assert.equal(await q.isPaused(), false);
    await waitFor(() => order.length === 7);
    assert.deepEqual(order, ['p1a', 'p1b', 'p2', 'p3', 'n1', 'n2', 'n3']);
  });
});

test('getJob reports state and progress; remove() deletes idle jobs but not running ones', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('inspect');
    assert.equal(await q.getJob('missing'), null);
    const delayed = await q.enqueue('d', { x: 1 }, { delayMs: 60_000, jobId: 'job-d' });
    const waiting = await q.enqueue('w', {}, { jobId: 'job-w', priority: 5 });
    assert.deepEqual(
      [(await q.getJob(delayed)).state, (await q.getJob(waiting)).state, (await q.getJob(waiting)).priority],
      ['delayed', 'waiting', 5],
    );
    assert.equal(await q.remove(delayed), true);
    assert.equal(await q.remove(delayed), false);
    assert.equal((await q.getCounts()).delayed, 0);
    assert.equal(await q.remove(waiting), true);
    assert.equal((await q.getCounts()).waiting, 0);

    let release;
    const gate = new Promise((res) => { release = res; });
    let seen;
    r.worker('inspect', async (job) => {
      seen = job;
      await job.updateProgress({ pct: 50 });
      await gate;
      await job.updateProgress(100);
    }, { concurrency: 1 });
    await q.enqueue('run', { v: 1 }, { jobId: 'job-run', removeOnComplete: false, attempts: 2 });
    await waitFor(async () => (await q.getJob('job-run'))?.progress?.pct === 50);
    const running = await q.getJob('job-run');
    assert.deepEqual([running.state, running.attemptsMade, running.maxAttempts], ['active', 1, 2]);
    assert.equal(seen.name, 'run');
    await assert.rejects(q.remove('job-run'), (e) => e.code === 'QUEUE_JOB_ACTIVE');
    release();
    await waitFor(async () => (await q.getJob('job-run'))?.state === 'completed');
    const done = await q.getJob('job-run');
    assert.equal(done.progress, 100);
    assert.ok(done.finishedAt >= done.createdAt);
    assert.equal(await q.remove('job-run'), true);
    assert.equal(await q.getJob('job-run'), null);
  });
});

test('limiter caps how many jobs are claimed per window', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('limited');
    const started = [];
    r.worker('limited', (job) => { started.push(Date.now()); }, { concurrency: 6, limiter: { max: 2, durationMs: 800 } });
    for (let i = 0; i < 5; i++) await q.enqueue('l', { i });
    const t0 = Date.now();
    await waitFor(() => started.length >= 2, 2000);
    await sleep(300);
    assert.equal(started.length, 2, 'only `max` jobs start inside one window');
    await waitFor(() => started.length === 5, 5000);
    assert.ok(Date.now() - t0 >= 1500, 'the remaining jobs wait for later windows');
    assert.throws(() => QueueWorker.start('redis://127.0.0.1:6379', 'x', () => {}, { limiter: { max: 0, durationMs: 100 } }), /limiter/);
  });
});

test('events: completed, failed with willRetry, and processor errors never crash the process', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('events');
    const events = [];
    r.worker('events', (job) => { if (job.name === 'bad') throw new Error('kaboom'); }, {
      concurrency: 1,
      onEvent: (e) => { events.push(e); throw new Error('listener bug'); }, // must not take the process down
    });
    await q.enqueue('ok', {}, { jobId: 'e-ok' });
    await q.enqueue('bad', {}, { attempts: 2, backoffMs: 50, jobId: 'e-bad' });
    await waitFor(() => events.filter((e) => e.jobId === 'e-bad').length >= 2, 5000);
    const ok = events.find((e) => e.jobId === 'e-ok');
    assert.deepEqual([ok.type, ok.name, ok.attemptsMade], ['completed', 'ok', 1]);
    assert.ok(ok.durationMs >= 0);
    const bad = events.filter((e) => e.jobId === 'e-bad');
    assert.deepEqual(bad.map((e) => [e.type, e.willRetry, e.attemptsMade]), [['failed', true, 1], ['failed', false, 2]]);
    assert.match(bad[0].error, /kaboom/);
  });
});

test('Redis failures reach onError (and are throttled) instead of looking like an empty queue', async () => {
  const errors = [];
  const worker = QueueWorker.start('redis://127.0.0.1:1', 'dead', () => {}, {
    prefix: 'dead',
    pollIntervalMs: 20,
    maintenanceIntervalMs: 100,
    connectTimeoutMs: 200,
    onError: (e) => errors.push(e),
  });
  await waitFor(() => errors.length >= 1, 5000);
  assert.ok(errors.every((e) => e instanceof Error && /^QUEUE_/.test(e.code)), errors.map((e) => e.code).join(','));
  await sleep(1500);
  assert.ok(errors.length <= 6, `onError is throttled (got ${errors.length})`);
  await worker.close();
  const q = Queue.connect('redis://127.0.0.1:1', 'dead', { connectTimeoutMs: 200 });
  await assert.rejects(q.ping(), (e) => /^QUEUE_/.test(e.code));
  await assert.rejects(q.getCounts(), (e) => /^QUEUE_/.test(e.code));
  q.close();
  await assert.rejects(q.ping(), (e) => e.code === 'QUEUE_CLOSED');
});

test('enqueueJob reports duplicates; enqueueBatchJobs reports partial failure; drain works in chunks', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('bulk');
    assert.deepEqual(await q.enqueueJob('a', {}, { jobId: 'dup' }), { id: 'dup', created: true });
    assert.deepEqual(await q.enqueueJob('a', { other: true }, { jobId: 'dup' }), { id: 'dup', created: false });
    assert.equal(await q.enqueue('a', {}, { jobId: 'dup' }), 'dup', 'enqueue() still returns the id for duplicates');

    const results = await q.enqueueBatchJobs([
      { name: 'ok', data: { n: 1 }, options: { jobId: 'b1' } },
      { name: 'bad', data: {}, options: { priority: 500 } },
      { name: 'dup', data: {}, options: { jobId: 'dup' } },
      { name: 'ok', data: { n: 2 } },
    ]);
    assert.deepEqual(results.map((x) => [x.created, Boolean(x.error)]), [[true, false], [false, true], [false, false], [true, false]]);
    assert.match(results[1].error, /priority/);
    await assert.rejects(q.enqueueBatch([{ name: 'x', data: {} }, { name: 'y', data: {}, options: { priority: 999 } }]), (e) => e.code === 'QUEUE_PARAM' && /item 1/.test(e.message));

    const big = [];
    for (let i = 0; i < 2500; i++) big.push({ name: 'bulk', data: { i } });
    for (let i = 0; i < 700; i++) big.push({ name: 'later', data: { i }, options: { delayMs: 600_000 } });
    for (let i = 0; i < 100; i++) big.push({ name: 'urgent', data: { i }, options: { priority: 1 + (i % 3) } });
    assert.equal((await q.enqueueBatch(big)).length, 3300);
    const before = await q.getCounts();
    // 3 waiting from the earlier calls + the batch item that succeeded before its sibling was rejected
    assert.deepEqual([before.waiting, before.delayed], [2500 + 100 + 4, 700]);
    assert.equal(await q.drain(), 3300 + 4);
    const after = await q.getCounts();
    assert.deepEqual([after.waiting, after.delayed], [0, 0]);
    assert.deepEqual(await r.raw('KEYS', r.key('bulk', 'job:*')), [], 'no orphaned job hashes remain');
  });
});

test('two workers on one queue never process the same job twice', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('shared');
    const seen = new Map(); // job id -> [worker label, ...]
    const handler = (label) => async (job) => {
      seen.set(job.id, [...(seen.get(job.id) ?? []), label]);
      await sleep(5);
    };
    r.worker('shared', handler('a'), { concurrency: 4 });
    r.worker('shared', handler('b'), { concurrency: 4 });

    const total = 200;
    const ids = await q.enqueueBatch(Array.from({ length: total }, (_, i) => ({ name: 'n', data: { i } })));
    await waitFor(async () => seen.size === total && (await q.getCounts()).active === 0, 15000);

    assert.equal(seen.size, total);
    for (const id of ids) assert.equal(seen.get(id)?.length, 1, `job ${id} ran once`);
    const byWorker = [...seen.values()].flat();
    assert.ok(byWorker.includes('a') && byWorker.includes('b'), 'both workers took part');
  });
});

test('a job held by a stuck worker is recovered and finished by the other worker (stall recovery)', async (t) => {
  await withRedis(t, async (r) => {
    const q = r.queue('crash');
    const doneBy = [];
    const events = [];
    // Worker A claims the job and never finishes (as if its process froze).
    // Either worker's maintenance loop may be the one that recovers the job, so both report events.
    r.worker('crash', async () => new Promise(() => {}), { concurrency: 1, lockDurationMs: 1000, onEvent: (e) => events.push(e) });
    const id = await q.enqueue('job', {}, { attempts: 3 });
    await waitFor(async () => (await q.getCounts()).active === 1);

    // Worker B only starts now; the lock of A's job expires, so B's stall sweep takes it over.
    r.worker('crash', async (job) => { doneBy.push(job.id); }, { concurrency: 1, lockDurationMs: 1000, onEvent: (e) => events.push(e) });
    await r.raw('ZADD', r.key('crash', 'active'), '1', id);
    await waitFor(() => doneBy.includes(id), 10000);
    assert.ok(events.some((e) => e.type === 'stalled' && e.jobId === id));
    assert.ok(events.some((e) => e.type === 'completed' && e.jobId === id));
  });
});
