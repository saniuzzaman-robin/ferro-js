//! Lua scripts. Every state transition is one script, so Redis applies it atomically.
//!
//! Job lifecycle: `waiting` (list `wait`, or zset `prio` for priority > 0) / `delayed` (zset) ->
//! `active` (zset scored by lock expiry) -> `completed` | `failed` (zsets), tracked in the job
//! hash's `state` field. A claim stamps the job with a random `lockToken`; renew / complete / fail /
//! progress only act while the token still matches, so a worker whose lock expired (job re-queued
//! and possibly re-claimed elsewhere) can no longer touch the job.

use std::sync::LazyLock;

use deadpool_redis::redis::Script;

/// Priority jobs sort by `priority * 10^13 + seq` (lower first). `seq` is a per-queue counter
/// assigned at enqueue time, so order within a level is strictly FIFO even for jobs enqueued in
/// the same millisecond. `priority` is limited to 1..=100 so the score stays below 2^53.
const ROUTE_FN: &str = r"
local function route(jobKey, id, waitKey, prioKey)
  local p = tonumber(redis.call('HGET', jobKey, 'priority') or '0') or 0
  if p > 0 then
    local seq = tonumber(redis.call('HGET', jobKey, 'seq') or '0') or 0
    redis.call('ZADD', prioKey, p * 10000000000000 + seq, id)
  else
    redis.call('LPUSH', waitKey, id)
  end
  redis.call('HSET', jobKey, 'state', 'waiting')
end
";

fn script(body: &str, with_route: bool) -> Script {
    if with_route {
        Script::new(&format!("{ROUTE_FN}{body}"))
    } else {
        Script::new(body)
    }
}

// KEYS: wait, delayed, jobHash, prio, seq
// ARGV: id, name, dataJson, maxAttempts, backoffMs, removeOnComplete("1"|"0"), failedTtlSec,
//       nowMs, delayMs, priority
// Returns 1 when created, 0 when the job id already exists.
static ENQUEUE: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('EXISTS', KEYS[3]) == 1 then
  return 0
end
redis.call('HSET', KEYS[3],
  'id', ARGV[1], 'name', ARGV[2], 'data', ARGV[3], 'attemptsMade', '0',
  'maxAttempts', ARGV[4], 'backoffMs', ARGV[5], 'removeOnComplete', ARGV[6],
  'failedTtlSec', ARGV[7], 'createdAt', ARGV[8], 'priority', ARGV[10], 'state', 'waiting')
if tonumber(ARGV[10]) > 0 then
  redis.call('HSET', KEYS[3], 'seq', redis.call('INCR', KEYS[5]))
end
local delay = tonumber(ARGV[9])
if delay > 0 then
  redis.call('ZADD', KEYS[2], tonumber(ARGV[8]) + delay, ARGV[1])
  redis.call('HSET', KEYS[3], 'state', 'delayed')
else
  route(KEYS[3], ARGV[1], KEYS[1], KEYS[4])
end
return 1
",
        true,
    )
});

// KEYS: delayed, wait, prio      ARGV: nowMs, limit, jobKeyPrefix
// Moves due delayed jobs to waiting; returns how many.
static PROMOTE_DELAYED: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, tonumber(ARGV[2]))
local moved = 0
for i = 1, #ids do
  redis.call('ZREM', KEYS[1], ids[i])
  local jobKey = ARGV[3] .. ids[i]
  if redis.call('EXISTS', jobKey) == 1 then
    route(jobKey, ids[i], KEYS[2], KEYS[3])
    moved = moved + 1
  end
end
return moved
",
        true,
    )
});

// KEYS: active, wait, failed, prio      ARGV: nowMs, jobKeyPrefix, limit
// Jobs whose lock expired are re-queued (or failed once out of attempts) and lose their lock
// token. Returns a flat list: id1, 'requeued'|'failed', id2, ...
static RECOVER_STALLED: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, tonumber(ARGV[3]))
local out = {}
for i = 1, #ids do
  local id = ids[i]
  local jobKey = ARGV[2] .. id
  redis.call('ZREM', KEYS[1], id)
  if redis.call('EXISTS', jobKey) == 1 then
    redis.call('HDEL', jobKey, 'lockToken')
    local made = tonumber(redis.call('HGET', jobKey, 'attemptsMade') or '0')
    local maxA = tonumber(redis.call('HGET', jobKey, 'maxAttempts') or '1')
    if made >= maxA then
      redis.call('HSET', jobKey, 'error', 'Job stalled and exceeded max attempts', 'state', 'failed', 'finishedAt', ARGV[1])
      redis.call('ZADD', KEYS[3], tonumber(ARGV[1]), id)
      local ttl = tonumber(redis.call('HGET', jobKey, 'failedTtlSec') or '86400')
      if ttl > 0 then redis.call('EXPIRE', jobKey, ttl) end
      out[#out + 1] = id
      out[#out + 1] = 'failed'
    else
      route(jobKey, id, KEYS[2], KEYS[4])
      out[#out + 1] = id
      out[#out + 1] = 'requeued'
    end
  end
end
return out
",
        true,
    )
});

// KEYS: wait, active, prio, paused, rate
// ARGV: nowMs, lockDurationMs, jobKeyPrefix, lockToken, limiterMax, limiterDurationMs
// Returns nil (nothing to do / paused), {pttlMs, ''} when rate limited (2 elements), or the
// claimed job: {id, name, data, attemptsMade, maxAttempts, progress}.
static CLAIM: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('EXISTS', KEYS[4]) == 1 then
  return nil
end
local limit = tonumber(ARGV[5])
if limit > 0 then
  local used = tonumber(redis.call('GET', KEYS[5]) or '0')
  if used >= limit then
    local ttl = redis.call('PTTL', KEYS[5])
    if ttl < 0 then ttl = tonumber(ARGV[6]) end
    return {tostring(ttl), ''}
  end
end
local id = nil
local jobKey = nil
for _ = 1, 20 do
  local popped = redis.call('ZPOPMIN', KEYS[3])
  if popped[1] then
    id = popped[1]
  else
    id = redis.call('RPOP', KEYS[1])
  end
  if not id then
    return nil
  end
  jobKey = ARGV[3] .. id
  if redis.call('EXISTS', jobKey) == 1 then
    break
  end
  id = nil
end
if not id then
  return nil
end
if limit > 0 then
  local n = redis.call('INCR', KEYS[5])
  if n == 1 then
    redis.call('PEXPIRE', KEYS[5], tonumber(ARGV[6]))
  end
end
local attemptsMade = redis.call('HINCRBY', jobKey, 'attemptsMade', 1)
redis.call('HSET', jobKey, 'lockToken', ARGV[4], 'state', 'active')
redis.call('ZADD', KEYS[2], tonumber(ARGV[1]) + tonumber(ARGV[2]), id)
return {
  id,
  redis.call('HGET', jobKey, 'name') or '',
  redis.call('HGET', jobKey, 'data') or 'null',
  tostring(attemptsMade),
  redis.call('HGET', jobKey, 'maxAttempts') or '1',
  redis.call('HGET', jobKey, 'progress') or ''
}
",
        false,
    )
});

// KEYS: active, jobHash      ARGV: id, newExpiryMs, lockToken
// Extends the lock only while this worker still owns it. Returns 1, or 0 when the lock was lost.
static RENEW: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('HGET', KEYS[2], 'lockToken') ~= ARGV[3] then
  return 0
end
redis.call('ZADD', KEYS[1], 'XX', tonumber(ARGV[2]), ARGV[1])
return 1
",
        false,
    )
});

// KEYS: jobHash      ARGV: lockToken, progressJson
static UPDATE_PROGRESS: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('HGET', KEYS[1], 'lockToken') ~= ARGV[1] then
  return 0
end
redis.call('HSET', KEYS[1], 'progress', ARGV[2])
return 1
",
        false,
    )
});

// KEYS: active, completed, jobHash      ARGV: id, nowMs, lockToken
// Returns 1, or 0 when the lock was lost (the job was re-queued; this result is discarded).
static COMPLETE: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('HGET', KEYS[3], 'lockToken') ~= ARGV[3] then
  return 0
end
redis.call('ZREM', KEYS[1], ARGV[1])
redis.call('HDEL', KEYS[3], 'lockToken')
if redis.call('HGET', KEYS[3], 'removeOnComplete') == '1' then
  redis.call('DEL', KEYS[3])
else
  redis.call('HSET', KEYS[3], 'state', 'completed', 'finishedAt', ARGV[2])
  redis.call('ZADD', KEYS[2], tonumber(ARGV[2]), ARGV[1])
end
return 1
",
        false,
    )
});

// KEYS: active, delayed, failed, jobHash
// ARGV: id, nowMs, errorMsg, lockToken, maxBackoffMs, jitterFactor
// Retry delay = min(maxBackoff, backoffMs * 2^(attempt-1)) * jitterFactor.
// Returns 0 (lock lost), 1 (retry scheduled) or 2 (failed for good).
static FAIL: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('HGET', KEYS[4], 'lockToken') ~= ARGV[4] then
  return 0
end
redis.call('ZREM', KEYS[1], ARGV[1])
redis.call('HDEL', KEYS[4], 'lockToken')
redis.call('HSET', KEYS[4], 'error', ARGV[3])
local made = tonumber(redis.call('HGET', KEYS[4], 'attemptsMade') or '1')
local maxA = tonumber(redis.call('HGET', KEYS[4], 'maxAttempts') or '1')
if made < maxA then
  local base = tonumber(redis.call('HGET', KEYS[4], 'backoffMs') or '5000')
  local delay = math.min(tonumber(ARGV[5]), base * math.pow(2, made - 1)) * tonumber(ARGV[6])
  redis.call('ZADD', KEYS[2], tonumber(ARGV[2]) + delay, ARGV[1])
  redis.call('HSET', KEYS[4], 'state', 'delayed')
  return 1
end
redis.call('ZADD', KEYS[3], tonumber(ARGV[2]), ARGV[1])
redis.call('HSET', KEYS[4], 'state', 'failed', 'finishedAt', ARGV[2])
local ttl = tonumber(redis.call('HGET', KEYS[4], 'failedTtlSec') or '86400')
if ttl > 0 then
  redis.call('EXPIRE', KEYS[4], ttl)
end
return 2
",
        false,
    )
});

// KEYS: failed, wait, prio, jobHash      ARGV: id
// Re-queues a failed job only if it is still in `failed` (so concurrent retries can't duplicate it).
static RETRY_FAILED: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('EXISTS', KEYS[4]) == 0 then
  redis.call('ZREM', KEYS[1], ARGV[1])
  return 0
end
if redis.call('ZREM', KEYS[1], ARGV[1]) == 0 then
  return 0
end
redis.call('PERSIST', KEYS[4])
redis.call('HSET', KEYS[4], 'attemptsMade', '0')
redis.call('HDEL', KEYS[4], 'error', 'lockToken', 'finishedAt', 'progress')
route(KEYS[4], ARGV[1], KEYS[2], KEYS[3])
return 1
",
        true,
    )
});

// KEYS: wait, prio, delayed, active, completed, failed, jobHash      ARGV: id
// Returns 1 (removed), 0 (no such job) or -1 (job is running and cannot be removed).
static REMOVE_JOB: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
if redis.call('EXISTS', KEYS[7]) == 0 then
  return 0
end
local state = redis.call('HGET', KEYS[7], 'state')
if state == 'active' then
  return -1
end
if state == 'waiting' then
  local p = tonumber(redis.call('HGET', KEYS[7], 'priority') or '0') or 0
  if p > 0 then
    redis.call('ZREM', KEYS[2], ARGV[1])
  else
    redis.call('LREM', KEYS[1], 0, ARGV[1])
  end
elseif state == 'delayed' then
  redis.call('ZREM', KEYS[3], ARGV[1])
elseif state == 'completed' then
  redis.call('ZREM', KEYS[5], ARGV[1])
elseif state == 'failed' then
  redis.call('ZREM', KEYS[6], ARGV[1])
end
redis.call('DEL', KEYS[7])
return 1
",
        false,
    )
});

// KEYS: schedZset, wait, jobHash      ARGV: schedId, expectedScore, nextScore, newJobId, name,
//       dataJson, maxAttempts, backoffMs, failedTtlSec, nowMs
// Fires a schedule only if nobody else advanced it first.
static FIRE_SCHEDULE: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local cur = redis.call('ZSCORE', KEYS[1], ARGV[1])
if not cur or tonumber(cur) ~= tonumber(ARGV[2]) then
  return 0
end
redis.call('ZADD', KEYS[1], tonumber(ARGV[3]), ARGV[1])
redis.call('HSET', KEYS[3],
  'id', ARGV[4], 'name', ARGV[5], 'data', ARGV[6], 'attemptsMade', '0',
  'maxAttempts', ARGV[7], 'backoffMs', ARGV[8], 'removeOnComplete', '1',
  'failedTtlSec', ARGV[9], 'createdAt', ARGV[10], 'priority', '0', 'state', 'waiting')
redis.call('LPUSH', KEYS[2], ARGV[4])
return 1
",
        false,
    )
});

// KEYS: schedZset, schedMeta
// ARGV: schedId, name, dataJson, everyMs, cron, tzOffsetMin, timezone, maxAttempts, backoffMs,
//       failedTtlSec, nextFireMs
// Keeps the existing next-fire time when only name/data/attempts changed, so re-registering a
// schedule on every deploy doesn't postpone it forever. Returns 1 when it was (re)scheduled.
static UPSERT_SCHEDULE: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local same = redis.call('ZSCORE', KEYS[1], ARGV[1]) ~= false
  and redis.call('HGET', KEYS[2], 'everyMs') == ARGV[4]
  and redis.call('HGET', KEYS[2], 'cron') == ARGV[5]
  and redis.call('HGET', KEYS[2], 'tzOffsetMin') == ARGV[6]
  and redis.call('HGET', KEYS[2], 'timezone') == ARGV[7]
redis.call('HSET', KEYS[2],
  'name', ARGV[2], 'data', ARGV[3], 'everyMs', ARGV[4], 'cron', ARGV[5], 'tzOffsetMin', ARGV[6],
  'timezone', ARGV[7], 'maxAttempts', ARGV[8], 'backoffMs', ARGV[9], 'failedTtlSec', ARGV[10])
if same then
  return 0
end
redis.call('ZADD', KEYS[1], tonumber(ARGV[11]), ARGV[1])
return 1
",
        false,
    )
});

// KEYS: wait, delayed, prio      ARGV: jobKeyPrefix, chunk
// Deletes up to `chunk` waiting, delayed and priority jobs per call (so one call never blocks
// Redis for long); returns how many were removed. Call until it returns 0.
static DRAIN: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local removed = 0
local chunk = tonumber(ARGV[2])
for _ = 1, chunk do
  local id = redis.call('RPOP', KEYS[1])
  if not id then break end
  redis.call('DEL', ARGV[1] .. id)
  removed = removed + 1
end
local delayed = redis.call('ZRANGE', KEYS[2], 0, chunk - 1)
for i = 1, #delayed do
  redis.call('ZREM', KEYS[2], delayed[i])
  redis.call('DEL', ARGV[1] .. delayed[i])
  removed = removed + 1
end
local prio = redis.call('ZRANGE', KEYS[3], 0, chunk - 1)
for i = 1, #prio do
  redis.call('ZREM', KEYS[3], prio[i])
  redis.call('DEL', ARGV[1] .. prio[i])
  removed = removed + 1
end
return removed
",
        false,
    )
});

// KEYS: completed, failed      ARGV: jobKeyPrefix, keepCompleted, keepFailed
// Trims the finished-job sets to the newest N entries (deleting the dropped jobs' hashes) and
// forgets failed ids whose hash already expired. Bounded work per call.
static TRIM: LazyLock<Script> = LazyLock::new(|| {
    script(
        r"
local removed = 0
local function trim(key, keep)
  local over = redis.call('ZCARD', key) - keep
  if over > 0 then
    if over > 500 then over = 500 end
    local ids = redis.call('ZRANGE', key, 0, over - 1)
    for i = 1, #ids do
      redis.call('DEL', ARGV[1] .. ids[i])
      redis.call('ZREM', key, ids[i])
      removed = removed + 1
    end
  end
end
trim(KEYS[1], tonumber(ARGV[2]))
trim(KEYS[2], tonumber(ARGV[3]))
local oldest = redis.call('ZRANGE', KEYS[2], 0, 99)
for i = 1, #oldest do
  if redis.call('EXISTS', ARGV[1] .. oldest[i]) == 0 then
    redis.call('ZREM', KEYS[2], oldest[i])
    removed = removed + 1
  end
end
return removed
",
        false,
    )
});

pub fn enqueue() -> &'static Script {
    &ENQUEUE
}
pub fn promote_delayed() -> &'static Script {
    &PROMOTE_DELAYED
}
pub fn recover_stalled() -> &'static Script {
    &RECOVER_STALLED
}
pub fn claim() -> &'static Script {
    &CLAIM
}
pub fn renew() -> &'static Script {
    &RENEW
}
pub fn update_progress() -> &'static Script {
    &UPDATE_PROGRESS
}
pub fn complete() -> &'static Script {
    &COMPLETE
}
pub fn fail() -> &'static Script {
    &FAIL
}
pub fn retry_failed() -> &'static Script {
    &RETRY_FAILED
}
pub fn remove_job() -> &'static Script {
    &REMOVE_JOB
}
pub fn fire_schedule() -> &'static Script {
    &FIRE_SCHEDULE
}
pub fn upsert_schedule() -> &'static Script {
    &UPSERT_SCHEDULE
}
pub fn drain() -> &'static Script {
    &DRAIN
}
pub fn trim() -> &'static Script {
    &TRIM
}
