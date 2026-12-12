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
