# @ferro-js/queue

High-throughput, low-RAM Redis job queue & multi-threaded Tokio worker engine for Node.js (BullMQ alternative).

## Features
- Atomic Redis Lua scripts for enqueue, deduplication (`jobId`), pipelined `enqueueBatch`, claim, completion, exponential-backoff retries, delayed promotion, drain, and stalled-job recovery.
- Automatic background lock renewal while long-running jobs execute so legitimate slow jobs are never falsely marked stalled.
- Built-in zero-dependency 5-field cron & fixed-interval repeatable job scheduler (`upsertSchedule`, `nextCronTimestamp`).
- TLS (`rediss://`) via `rustls` (zero OpenSSL system dependencies).
- All polling, scheduling, lock renewal, and stall recovery run off Node's event loop on Tokio worker threads.

## Install

```bash
npm install @ferro-js/queue
```

## Usage

```js
import { Queue, QueueWorker } from '@ferro-js/queue';

const queue = Queue.connect('redis://127.0.0.1:6379', 'emails');

const worker = QueueWorker.start(
  'redis://127.0.0.1:6379',
  'emails',
  async (job) => {
    console.log('Processing', job.name, job.data);
  },
  { concurrency: 5 },
);

await queue.enqueue('welcome', { to: 'alice@example.com' }, { attempts: 5, backoffMs: 2000 });
await queue.upsertSchedule('daily-digest', 'digest', {}, { cron: '0 8 * * *', tzOffsetMinutes: 360 });
```

## Behaviour changes in 0.3.0

- **Breaking for existing data:** keys now use the hash-tag layout `{prefix:queue}:...` (Redis Cluster ready). Jobs enqueued by an older version live under `prefix:queue:...` and are invisible to this version. Drain old queues before upgrading, or run both versions until the old one is empty.
- Errors carry `.code` (the Redis error code or `QUEUE_*`).
- Claims stamp a lock token: a worker that lost its lock can no longer complete, fail or update a job another worker owns (`lockLost` event, `QUEUE_LOCK_LOST`).
- Promoting, stall recovery and schedules run in their own task, so a saturated worker keeps maintaining the queue. Redis failures go to `onError` (throttled), not silently treated as an empty queue.
- `upsertSchedule` keeps the pending fire time unless the interval, cron or time zone changed; schedules advance from their previous fire time.
- `getCounts().waiting` includes prioritized jobs; new `paused` flag. `drain` also removes prioritized jobs.
- Finished-job history is trimmed (`keepCompleted` / `keepFailed`, default 1000). With `removeOnComplete`, `completed` stays 0.
- Default retry backoff has +-20% jitter and a 1h cap (`backoffJitter`, `maxBackoffMs`).
- `close()` is bounded by `closeTimeoutMs` (30s); running jobs are then recovered as stalled. `jobTimeoutMs` fails the attempt but cannot stop the JS handler (its late result is discarded).
- `*`-prefixed day-of-month/day-of-week cron fields count as wildcards; new IANA `timezone` (`tzOffsetMinutes` still works but excludes it).
- `enqueue`/`enqueueBatch` still return ids (a duplicate `jobId` keeps its id); `enqueueJob`/`enqueueBatchJobs` report `{ id, created }` and per-item errors.
- New: `QueueEvent` callback, `getJob`, `remove`, `pause`/`resume`/`isPaused`, priorities (1..100), `job.updateProgress()`, `limiter`, `jobTimeoutMs`.
- The pool is not a cluster client; the hash tags only prepare for Cluster. Workers poll (`pollIntervalMs`) instead of blocking.
