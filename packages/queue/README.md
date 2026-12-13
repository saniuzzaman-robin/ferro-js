# @ferro-js/queue

[![npm](https://img.shields.io/npm/v/@ferro-js/queue)](https://www.npmjs.com/package/@ferro-js/queue) ![license](https://img.shields.io/npm/l/@ferro-js/queue) ![node](https://img.shields.io/node/v/@ferro-js/queue)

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

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { Queue, QueueWorker } from '@ferro-js/queue';

const redisUrl = 'redis://127.0.0.1:6379';
const queue = Queue.connect(redisUrl, 'emails');

const worker = QueueWorker.start(
  redisUrl,
  'emails',
  async (job) => {
    console.log('Processing', job.id, job.name, job.data);
    return { sent: true };                        // the return value is ignored; throw to fail the attempt
  },
  { concurrency: 5 },
);

const id = await queue.enqueue('welcome', { to: 'alice@example.com' }, { attempts: 5, backoffMs: 2000 });

// later, on shutdown: stop claiming, wait for running jobs (bounded by closeTimeoutMs)
await worker.close();
queue.close();
```

A `Queue` produces and inspects jobs; a `QueueWorker` consumes them. Both can run in different processes, and any number of workers can serve one queue: a job is claimed by exactly one of them. The `prefix` option (default `ferroq`) must match on both sides.

### Enqueueing

```js
await queue.enqueue('report', { month: '2026-03' }, {
  delayMs: 60_000,            // run in a minute
  attempts: 3,                // total tries (default from the queue's defaultAttempts)
  backoffMs: 1000,            // exponential backoff base between tries
  priority: 1,                // 1 (most urgent) .. 100; omit for plain FIFO
  jobId: 'report-2026-03',    // de-duplication key: nothing is added while this id exists
  removeOnComplete: true,     // default; set false to keep finished jobs (see getCounts().completed)
});

const { id, created } = await queue.enqueueJob('report', data, { jobId: 'x' }); // created=false for duplicates

const ids = await queue.enqueueBatch([{ name: 'a', data: {} }, { name: 'b', data: {}, options: { priority: 5 } }]);
const results = await queue.enqueueBatchJobs(items);   // per item: { id, created, error? }
```

`enqueue`/`enqueueBatch` return job ids (a duplicate `jobId` returns the existing id); `enqueueJob`/`enqueueBatchJobs` also tell you whether the job was new and report failures per item. `enqueueBatch` rejects if any item failed, but the items that succeeded stay enqueued.

### Processing

The handler receives `{ id, name, data, attemptsMade, maxAttempts, updateProgress() }` (plus `progress` once one was reported):

```js
QueueWorker.start(redisUrl, 'video', async (job) => {
  for (let pct = 0; pct <= 100; pct += 25) {
    await transcode(job.data, pct);
    await job.updateProgress(pct);                // visible through queue.getJob(job.id)
  }
}, {
  concurrency: 4,
  lockDurationMs: 30_000,     // locks renew automatically while the handler runs
  jobTimeoutMs: 10 * 60_000,  // fail an attempt that runs too long (the handler itself cannot be stopped)
  limiter: { max: 100, durationMs: 60_000 },   // queue-wide: at most 100 claims per minute across all workers
  keepCompleted: 1000,
  keepFailed: 1000,
  onEvent: (e) => console.log(e.type, e.jobId, e.willRetry),
  onError: (err) => console.error('queue error', err.code, err.message),
});
```

A thrown error (or rejected promise) fails the attempt. The job is retried after an exponential backoff (`backoffMs`, doubled each time, capped at `maxBackoffMs` = 1 h, with +-20% jitter) until `attempts` is used up; then it moves to the failed list (`queue.getFailed()`, kept for `failedTtlSeconds`).

### Events

`onEvent` receives `{ type, jobId, name?, error?, attemptsMade?, willRetry?, durationMs? }` with `type`:

| `type` | When |
| --- | --- |
| `completed` | the handler resolved |
| `failed` | an attempt failed; `willRetry` says whether another will follow |
| `stalled` | a worker stopped renewing its lock (crashed, frozen) and the job was recovered |
| `lockLost` | this worker finished a job it no longer owned; its result was discarded |

Throwing inside `onEvent` or `onError` never crashes the process. Redis failures are reported to `onError` (at most one report per 5 s per error; to stderr if you set no handler) instead of looking like an empty queue.

### Reliability

Every state change is one atomic Lua script. A claimed job carries a lock token; completing, failing or updating progress only works while that token matches, so a worker that was too slow can never overwrite the job another worker now owns. Jobs of dead workers are re-queued by the stall sweep. Maintenance (promoting delayed jobs, stall recovery, schedules) runs in its own task, so a worker with every slot busy still keeps the queue moving. The queue gives **at-least-once** delivery: make handlers idempotent.

### Repeating jobs

```js
await queue.upsertSchedule('digest', 'digest', {}, { cron: '0 8 * * 1-5', timezone: 'Europe/Berlin' });
await queue.upsertSchedule('heartbeat', 'ping', {}, { everyMs: 30_000 });
await queue.removeSchedule('digest');
```

`cron` is a standard 5-field expression (`minute hour day-of-month month day-of-week`). Evaluate it in UTC, at a fixed `tzOffsetMinutes`, or in an IANA `timezone` (DST aware: a time that does not exist on a DST-gap day is skipped, one that happens twice fires once). `*`-prefixed day-of-month and day-of-week fields count as wildcards. Calling `upsertSchedule` again keeps the pending fire time unless the interval, cron or zone changed, so it is safe to run on every deploy. Missed intervals (for example after downtime) fire once, not once per missed tick.

`nextCronTimestamp(expr, afterMs?, tzOffsetMinutes?, timezone?)` returns the next fire time in milliseconds without touching Redis.

### Inspecting and managing

```js
await queue.getCounts();          // { waiting, delayed, active, completed, failed, paused }
await queue.getJob(id);           // { state, attemptsMade, progress, error, createdAt, finishedAt, ... } | null
await queue.getFailed(20);        // [{ id, name, data, error, attemptsMade }]
await queue.retryFailed(id);      // true if the job was failed and is now queued again
await queue.remove(id);           // not while active (QUEUE_JOB_ACTIVE)
await queue.pause();              // workers stop claiming; running jobs finish
await queue.resume();
await queue.drain();              // remove all waiting and delayed jobs
```

### Errors

Rejections carry `.code`: a Redis error code or a `QUEUE_*` code such as `QUEUE_PARAM`, `QUEUE_LOCK_LOST`, `QUEUE_JOB_ACTIVE`, `QUEUE_TIMEOUT`, `QUEUE_CLOSED`, `QUEUE_BAD_SCHEDULE` and `QUEUE_POOL_TIMEOUT`.

### Redis and TLS

Use `rediss://` for TLS. Keys are laid out as `{prefix:queue}:...` (a Redis Cluster hash tag), but the client talks to one endpoint; Cluster is not supported. Workers poll every `pollIntervalMs` instead of blocking on a list.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface QueueJob {
  id: string
  name: string
  data: any
  /** Attempt number of this run, starting at 1. */
  attemptsMade: number
  maxAttempts: number
  /** Last value passed to `job.updateProgress()` (from an earlier attempt), if any. */
  progress?: any
}
export interface QueueEvent {
  /**
   * `completed` | `failed` (an attempt failed; see `willRetry`) | `stalled` (lock expired, job
   * recovered) | `lockLost` (this worker finished a job it no longer owned; result discarded).
   */
  type: 'completed' | 'failed' | 'stalled' | 'lockLost'
  jobId: string
  name?: string
  error?: string
  attemptsMade?: number
  /** For `failed` / `stalled`: whether the job will run again. */
  willRetry?: boolean
  /** For `completed` / `failed`: how long the processor ran. */
  durationMs?: number
}
export interface WorkerLimiter {
  /** At most this many jobs are claimed per `durationMs` across all workers of the queue. */
  max: number
  durationMs: number
}
export interface WorkerOptions {
  /** Redis key prefix (must match the Queue's; default: `ferroq`). */
  prefix?: string
  /** Max jobs processed in parallel (default: 5; clamped to 1..=512). */
  concurrency?: number
  /**
   * How long a claimed job stays locked without a heartbeat before it counts as stalled
   * (default: 30000; values below 1000 are raised to 1000). Locks are renewed automatically.
   */
  lockDurationMs?: number
  /** Poll interval in ms when the queue is idle (default: 250; at least 20). */
  pollIntervalMs?: number
  /** How often promotion, stall recovery, schedules and trimming run (default: 1000; at least 100). */
  maintenanceIntervalMs?: number
  /**
   * Fail an attempt that runs longer than this (default: none). The JS handler cannot be
   * interrupted and keeps running; its eventual result is discarded.
   */
  jobTimeoutMs?: number
  /**
   * How long `close()` waits for running jobs (default: 30000; 0 waits forever). Jobs still
   * running afterwards are abandoned and recovered as stalled.
   */
  closeTimeoutMs?: number
  /** Newest completed jobs kept (only for jobs enqueued with `removeOnComplete: false`; default: 1000). */
  keepCompleted?: number
  /** Newest failed jobs kept (default: 1000). */
  keepFailed?: number
  /** Upper bound for the exponential retry backoff (default: 3600000). */
  maxBackoffMs?: number
  /** Randomizes each retry delay by +-this fraction (0..1; default: 0.2; 0 disables). */
  backoffJitter?: number
  /** Queue-wide claim rate limit. */
  limiter?: WorkerLimiter
  /** Give up opening a Redis connection after this many ms (default: 10000; 0 disables). */
  connectTimeoutMs?: number
  /** Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables). */
  poolTimeoutMs?: number
  /**
   * Called with an `Error` (`.code` = Redis error code or `QUEUE_*`) for Redis/script failures
   * the worker survives, at most once per 5s per distinct error. Without it they go to stderr.
   */
  onError?: (error: Error) => void
  /** Called for job lifecycle events. */
  onEvent?: (event: QueueEvent) => void
}
/**
 * Compute the next fire timestamp (Unix ms) strictly after `afterMs` (defaults to `Date.now()`)
 * for a standard 5-field cron expression (`minute hour dom month dow`). Evaluate it in UTC, a
 * fixed offset (`tzOffsetMinutes`) or an IANA zone (`timezone`, DST-aware; a wall-clock time that
 * does not exist on a DST-gap day is skipped, one that happens twice fires once).
 */
export declare function nextCronTimestamp(expr: string, afterMs?: number | undefined | null, tzOffsetMinutes?: number | undefined | null, timezone?: string | undefined | null): number
export interface QueueOptions {
  /** Redis key prefix (default: `ferroq`). Keys are `{prefix:queue}:...`. */
  prefix?: string
  /** Max pooled Redis connections (default: 8; values below 1 are raised to 1). */
  maxPoolSize?: number
  /** Default max attempts per job (default: 3; at least 1). */
  defaultAttempts?: number
  /** Default exponential backoff base delay in ms (default: 5000). */
  defaultBackoffMs?: number
  /** Default failed job TTL in seconds (default: 86400; 0 keeps them until trimmed). */
  defaultFailedTtlSeconds?: number
  /** Give up opening a Redis connection after this many ms (default: 10000; 0 disables). */
  connectTimeoutMs?: number
  /** Give up waiting for a free pooled connection after this many ms (default: 30000; 0 disables). */
  poolTimeoutMs?: number
}
export interface EnqueueOptions {
  /** Deduplication job ID: if a job with this id exists in any state, nothing is enqueued. */
  jobId?: string
  /** Delay before first attempt in milliseconds (default: 0; negative values are treated as 0). */
  delayMs?: number
  /** Max total attempts including retries (default: queue default; at least 1). */
  attempts?: number
  /** Exponential backoff base delay in milliseconds. */
  backoffMs?: number
  /**
   * Delete the job hash on success (default: true). With `true`, finished jobs never show up in
   * `getCounts().completed`; set `false` to keep them (bounded by the worker's `keepCompleted`).
   */
  removeOnComplete?: boolean
  /** TTL in seconds for failed job metadata (default: queue default). */
  failedTtlSeconds?: number
  /**
   * 1 (most urgent) to 100. Prioritized jobs are claimed before ordinary ones, lowest number
   * first, FIFO within a level. Omit for ordinary FIFO jobs.
   */
  priority?: number
}
export interface BatchEnqueueItem {
  name: string
  data: any
  options?: EnqueueOptions
}
export interface EnqueueResult {
  id: string
  /** `false` when a job with this id already existed and nothing was enqueued. */
  created: boolean
}
export interface BatchEnqueueResult {
  id: string
  created: boolean
  /** Set when this item failed (invalid input or a Redis error); the other items are unaffected. */
  error?: string
}
export interface ScheduleOptions {
  /** Repeat every N milliseconds (>= 100; mutually exclusive with `cron`). */
  everyMs?: number
  /** Standard 5-field cron expression (mutually exclusive with `everyMs`). */
  cron?: string
  /** Fixed UTC offset in minutes for cron evaluation (e.g. `360` for UTC+6; default: 0). */
  tzOffsetMinutes?: number
  /**
   * IANA zone for cron evaluation (e.g. `"Asia/Dhaka"`, DST-aware). Not combinable with
   * `tzOffsetMinutes`.
   */
  timezone?: string
  attempts?: number
  backoffMs?: number
}
export interface QueueCounts {
  /** Ordinary plus prioritized jobs waiting to be claimed. */
  waiting: number
  delayed: number
  active: number
  /** Only jobs enqueued with `removeOnComplete: false` are kept here. */
  completed: number
  failed: number
  paused: boolean
}
export interface FailedJob {
  id: string
  name: string
  data: any
  error: string
  attemptsMade: number
}
export interface JobInfo {
  id: string
  name: string
  data: any
  /** `waiting` | `delayed` | `active` | `completed` | `failed` */
  state: string
  attemptsMade: number
  maxAttempts: number
  /** 0 for ordinary jobs, otherwise 1..=100. */
  priority: number
  progress?: any
  error?: string
  /** Unix ms. */
  createdAt: number
  /** Unix ms, for completed and failed jobs. */
  finishedAt?: number
}
/**
 * Multi-threaded Tokio job worker that runs polling, delayed-job promotion, cron scheduling,
 * automatic lock renewal, stall recovery, and exponential backoff retries off Node's event loop.
 */
export declare class QueueWorker {
  /**
   * Start consuming jobs from `queueName`. `processor` may be sync or async (return a Promise);
   * it receives the job plus `job.updateProgress(value)`.
   */
  static start(redisUrl: string, queueName: string, processor: (job: QueueJob & { updateProgress(progress: unknown): Promise<void> }) => Promise<unknown> | unknown, options?: WorkerOptions | undefined | null): QueueWorker
  /**
   * Stop claiming new jobs, wait for running jobs (up to `closeTimeoutMs`), and close the
   * Redis pool. Safe to call more than once.
   */
  close(): Promise<void>
}
/**
 * High-throughput Redis-backed job queue producer & inspector powered by Rust + Tokio.
 *
 * Failed calls reject with an `Error` whose `.code` is the Redis error code or a `QUEUE_*` code
 * (`QUEUE_PARAM`, `QUEUE_TIMEOUT`, `QUEUE_POOL_TIMEOUT`, `QUEUE_JOB_ACTIVE`, ...).
 */
export declare class Queue {
  static connect(redisUrl: string, queueName: string, options?: QueueOptions | undefined | null): Queue
  ping(): Promise<string>
  /**
   * Enqueue a single job atomically and return its id. A duplicate `jobId` is ignored and the
   * same id is returned; use `enqueueJob` to learn whether the job was actually created.
   */
  enqueue(name: string, data: any, options?: EnqueueOptions | undefined | null): Promise<string>
  /** Like `enqueue`, but returns `{ id, created }` (`created: false` for a duplicate `jobId`). */
  enqueueJob(name: string, data: any, options?: EnqueueOptions | undefined | null): Promise<EnqueueResult>
  /**
   * Enqueue many jobs in one Redis round trip and return their ids (duplicates keep their id).
   * Rejects if any item failed; use `enqueueBatchJobs` for per-item results.
   */
  enqueueBatch(jobs: Array<BatchEnqueueItem>): Promise<string[]>
  /**
   * Enqueue many jobs in one Redis round trip and report each item (`created`, or `error` for
   * the items that failed) so a partial failure doesn't hide which jobs made it in.
   */
  enqueueBatchJobs(jobs: Array<BatchEnqueueItem>): Promise<Array<BatchEnqueueResult>>
  /**
   * Register or update a repeatable job schedule (fixed `everyMs` interval or 5-field `cron`).
   * Re-registering with the same schedule keeps the pending fire time; changing the interval,
   * cron expression or zone reschedules it.
   */
  upsertSchedule(scheduleId: string, name: string, data: any, options: ScheduleOptions): Promise<void>
  removeSchedule(scheduleId: string): Promise<boolean>
  getCounts(): Promise<QueueCounts>
  /** The most recently failed jobs (newest first; `limit` defaults to 50 and is capped at 500). */
  getFailed(limit?: number | undefined | null): Promise<Array<FailedJob>>
  /** One job's current state, or `null` if it doesn't exist (removed, expired or never created). */
  getJob(jobId: string): Promise<JobInfo | null>
  /**
   * Re-queue a failed job by ID (resets `attemptsMade` to 0). Atomic: concurrent retries of the
   * same job re-queue it once. Returns `false` if the job isn't in the failed set.
   */
  retryFailed(jobId: string): Promise<boolean>
  /**
   * Remove a job in any state except `active`. Returns `false` if it doesn't exist and rejects
   * with `QUEUE_JOB_ACTIVE` while a worker is running it.
   */
  remove(jobId: string): Promise<boolean>
  /** Stop workers from claiming new jobs (running jobs finish). Enqueueing still works. */
  pause(): Promise<void>
  resume(): Promise<void>
  isPaused(): Promise<boolean>
  /**
   * Remove all waiting, prioritized and delayed jobs (and their job hashes), in chunks so Redis
   * is never blocked for long. Returns how many were removed; active, completed and failed
   * jobs are left alone.
   */
  drain(): Promise<number>
  close(): void
}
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

## License

MIT
