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
