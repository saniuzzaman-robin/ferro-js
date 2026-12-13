import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import http from 'node:http';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import tls from 'node:tls';
import test from 'node:test';
import { WsServer } from './index.js';

async function waitFor(fn, timeoutMs = 4000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await fn()) return;
    await new Promise((r) => setTimeout(r, 20));
  }
  throw new Error(`Timed out after ${timeoutMs}ms`);
}

function connectWs(url) {
  return new Promise((resolve, reject) => {
    const messages = [];
    let closed = null;
    const ws = new WebSocket(url);
    ws.binaryType = 'arraybuffer';
    ws.addEventListener('message', (ev) => {
      if (typeof ev.data === 'string') {
        messages.push({ type: 'text', data: ev.data });
      } else {
        messages.push({ type: 'binary', data: Buffer.from(ev.data) });
      }
    });
    ws.addEventListener('close', (ev) => {
      closed = { code: ev.code, reason: ev.reason };
    });
    ws.addEventListener('open', () => {
      resolve({
        ws,
        messages,
        get closed() {
          return closed;
        },
        close() {
          if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
            ws.close(1000, 'bye');
          }
        },
      });
    });
    ws.addEventListener('error', (err) => reject(err));
  });
}

function rawUpgradeStatus(port, path, headers = {}) {
  return new Promise((resolve, reject) => {
    const req = http.request({
      host: '127.0.0.1',
      port,
      path,
      headers: {
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Key': 'dGhlIHNhbXBsZSBub25jZQ==',
        'Sec-WebSocket-Version': '13',
        ...headers,
      },
    });
    req.on('response', (res) => {
      res.resume();
      resolve(res.statusCode);
    });
    req.on('upgrade', (_res, socket) => {
      socket.destroy();
      resolve(101);
    });
    req.on('error', reject);
    req.end();
  });
}

test('WsServer validates options eagerly', () => {
  assert.throws(
    () => WsServer.start({ port: 70000 }, () => {}),
    /Invalid port/,
  );
  assert.throws(
    () => WsServer.start({ port: 0, redisUrl: 'not-a-redis-url' }, () => {}),
    /Invalid redisUrl/,
  );
});

test('WsServer path/origin enforcement, handshake metadata, rooms, binary, and disconnects', async () => {
  const events = [];
  let ws;
  ws = WsServer.start(
    {
      host: '127.0.0.1',
      port: 0,
      path: '/v1/ws',
      pingIntervalMs: 5000,
    },
    (ev) => {
      events.push(ev);
      if (ev.kind === 'open') {
        const userId = ev.query?.user || 'anon';
        const sessionId = ev.query?.session || 's0';
        ws.join(ev.socketId, `user:${userId}`);
        ws.join(ev.socketId, `session:${sessionId}`);
        ws.setMeta(ev.socketId, 'visible', true);
        ws.send(ev.socketId, 'hello', { socketId: ev.socketId, tag: ev.query?.tag });
      } else if (ev.kind === 'message') {
        if (ev.text === 'throw-sync') {
          throw new Error('sync handler error should not crash');
        }
        if (ev.text === 'throw-async') {
          return Promise.reject(new Error('async handler error should not crash'));
        }
        if (ev.text === 'hide') {
          ws.setMeta(ev.socketId, 'visible', false);
        } else if (ev.text) {
          ws.broadcast('echo', { from: ev.socketId, text: ev.text }, ev.socketId);
        } else if (ev.binary) {
          ws.sendBinary(ev.socketId, Buffer.concat([Buffer.from('ok:'), ev.binary]));
        }
      }
    },
  );

  try {
    assert.ok(ws.port > 0);
    assert.equal(ws.connectionCount(), 0);

    // Wrong path rejected with 404
    assert.equal(await rawUpgradeStatus(ws.port, '/wrong-path'), 404);

    // Connect two clients for the same user with different sessions
    const c1 = await connectWs(`ws://127.0.0.1:${ws.port}/v1/ws?user=u1&session=s1&tag=hello%20world`);
    const c2 = await connectWs(`ws://127.0.0.1:${ws.port}/v1/ws?user=u1&session=s2&tag=tab+2`);

    await waitFor(() => c1.messages.length === 1 && c2.messages.length === 1);
    const hello1 = JSON.parse(c1.messages[0].data);
    const hello2 = JSON.parse(c2.messages[0].data);
    assert.equal(hello1.event, 'hello');
    assert.equal(hello1.data.tag, 'hello world');
    assert.equal(hello2.data.tag, 'tab 2');

    assert.equal(ws.connectionCount(), 2);
    assert.equal(ws.getRoomMembers('user:u1').length, 2);

    // Metadata + getRoomClients (isOnline pattern)
    c1.ws.send('hide');
    await waitFor(() => ws.getMeta(hello1.data.socketId, 'visible') === false);
    const clients = ws.getRoomClients('user:u1');
    assert.equal(clients.length, 2);
    assert.equal(clients.some((c) => c.meta.visible !== false), true);

    // Room emit
    assert.equal(ws.emitToRoom('user:u1', 'notification', { count: 7 }), 2);
    await waitFor(() => c1.messages.length === 2 && c2.messages.length === 2);
    assert.deepEqual(JSON.parse(c1.messages[1].data), { event: 'notification', data: { count: 7 } });

    // Broadcast excluding sender
    c1.ws.send('ping-others');
    await waitFor(() => c2.messages.length === 3);
    assert.equal(JSON.parse(c2.messages[2].data).event, 'echo');
    assert.equal(c1.messages.length, 2); // excluded

    // Binary echo
    c1.ws.send(Uint8Array.from([1, 2, 3]));
    await waitFor(() => c1.messages.length === 3);
    assert.equal(c1.messages[2].type, 'binary');
    assert.deepEqual(c1.messages[2].data, Buffer.from([111, 107, 58, 1, 2, 3]));

    // Handler errors (sync & async) must NOT crash server
    c1.ws.send('throw-sync');
    c1.ws.send('throw-async');
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(ws.connectionCount(), 2);

    // disconnectRoom with exceptRoom (revokes s1 while keeping s2 alive)
    assert.equal(ws.disconnectRoom('user:u1', 'session:s2', 4401, 'Session revoked'), 1);
    await waitFor(() => c1.closed !== null);
    assert.equal(c1.closed.code, 4401);
    assert.equal(c1.closed.reason, 'Session revoked');
    await waitFor(() => ws.connectionCount() === 1);
    assert.equal(c2.closed, null);

    // Graceful server close disconnects remaining client with 1001
    await ws.close();
    await waitFor(() => c2.closed !== null);
    assert.equal(c2.closed.code, 1001);
    assert.equal(ws.connectionCount(), 0);
    assert.equal(ws.roomCount(), 0);
  } finally {
    await ws.close();
  }
});

test('WsServer allowedOrigins CSWSH protection', async () => {
  const ws = WsServer.start(
    {
      host: '127.0.0.1',
      port: 0,
      allowedOrigins: ['https://allowed.example.com'],
    },
    () => {},
  );
  try {
    assert.equal(await rawUpgradeStatus(ws.port, '/', { Origin: 'https://evil.example.com' }), 403);
    assert.equal(await rawUpgradeStatus(ws.port, '/'), 403);
    assert.equal(
      await rawUpgradeStatus(ws.port, '/', { Origin: 'https://allowed.example.com' }),
      101,
    );
  } finally {
    await ws.close();
  }
});

// ---------------------------------------------------------------------------
// Cross-instance Redis Pub/Sub horizontal scaling test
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

// Raw RESP `CLIENT KILL TYPE normal SKIPME yes`: drops the bus publisher connection, not the subscriber.
function killNormalRedisClients(url) {
  const { port, hostname } = new URL(url);
  return new Promise((resolve, reject) => {
    const sock = net.connect(Number(port), hostname, () => {
      sock.write('*6\r\n$6\r\nCLIENT\r\n$4\r\nKILL\r\n$4\r\nTYPE\r\n$6\r\nnormal\r\n$6\r\nSKIPME\r\n$3\r\nyes\r\n');
    });
    sock.once('data', () => {
      sock.destroy();
      resolve();
    });
    sock.once('error', reject);
  });
}

test('Redis bus replaces a dead idle publisher connection without losing or duplicating messages', async (t) => {
  const redis = await startEphemeralRedis();
  if (!redis) {
    t.skip('No local redis-server or REDIS_URL available');
    return;
  }
  const channel = `ferrows_test_${Date.now()}_idle`;
  const join = (server) => (ev) => {
    if (ev.kind === 'open') server().join(ev.socketId, 'room');
  };
  let wsA;
  let wsB;
  wsA = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, join(() => wsA));
  wsB = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, join(() => wsB));
  try {
    await new Promise((r) => setTimeout(r, 200));
    const clientB = await connectWs(`ws://127.0.0.1:${wsB.port}`);
    await waitFor(() => wsB.getRoomMembers('room').length === 1);

    wsA.emitToRoom('room', 'one', 1);
    await waitFor(() => clientB.messages.length === 1);

    await new Promise((r) => setTimeout(r, 1200)); // the publisher connection is now "idle"
    await killNormalRedisClients(redis.url);
    await new Promise((r) => setTimeout(r, 100));

    wsA.emitToRoom('room', 'two', 2);
    await waitFor(() => clientB.messages.length === 2);
    await new Promise((r) => setTimeout(r, 200));
    assert.equal(clientB.messages.length, 2, 'each message is delivered exactly once');
    assert.equal(wsA.droppedBusMessages(), 0);
  } finally {
    await wsA.close();
    await wsB.close();
    await redis.stop();
  }
});

test('WsServer cross-instance Redis Pub/Sub emitToRoom and disconnectRoom', async (t) => {
  const redis = await startEphemeralRedis();
  if (!redis) {
    t.skip('No local redis-server or REDIS_URL available');
    return;
  }

  const channel = `ferrows_test_${Date.now()}`;
  let wsA;
  let wsB;

  wsA = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, (ev) => {
    if (ev.kind === 'open') {
      wsA.join(ev.socketId, 'user:42');
      wsA.join(ev.socketId, 'session:a');
    }
  });
  wsB = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, (ev) => {
    if (ev.kind === 'open') {
      wsB.join(ev.socketId, 'user:42');
      wsB.join(ev.socketId, 'session:b');
    }
  });

  try {
    // Give both subscribers a moment to subscribe to Redis channel
    await new Promise((r) => setTimeout(r, 200));

    const clientA = await connectWs(`ws://127.0.0.1:${wsA.port}`);
    const clientB = await connectWs(`ws://127.0.0.1:${wsB.port}`);
    await waitFor(
      () => wsA.getRoomMembers('user:42').length === 1 && wsB.getRoomMembers('user:42').length === 1,
    );

    // Emit from instance A -> delivered to BOTH A (locally) and B (via Redis), exactly once each!
    wsA.emitToRoom('user:42', 'msg', { hello: 'cluster' });
    await waitFor(() => clientA.messages.length === 1 && clientB.messages.length === 1);
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(clientA.messages.length, 1);
    assert.equal(clientB.messages.length, 1);
    assert.deepEqual(JSON.parse(clientB.messages[0].data), {
      event: 'msg',
      data: { hello: 'cluster' },
    });

    // Cross-instance disconnectRoom with exceptRoom (keeps session:b on instance B, closes session:a on instance A)
    wsB.disconnectRoom('user:42', 'session:b', 4401, 'Other sessions revoked');
    await waitFor(() => clientA.closed !== null);
    assert.equal(clientA.closed.code, 4401);
    assert.equal(clientB.closed, null);

    // Cross-instance disconnectRoom without exception closes clientB
    wsA.disconnectRoom('user:42', undefined, 4401, 'All revoked');
    await waitFor(() => clientB.closed !== null);
    assert.equal(clientB.closed.code, 4401);
  } finally {
    await wsA.close();
    await wsB.close();
    await redis.stop();
  }
});

// ---------------------------------------------------------------------------
// Phase 7: timeouts, backpressure, close handling, protocols, TLS, bus
// ---------------------------------------------------------------------------

/** Minimal client that speaks the HTTP upgrade by hand and never answers pings or closes. */
function rawClient(port, { path: reqPath = '/', headers = {}, socketFactory } = {}) {
  return new Promise((resolve, reject) => {
    const socket = socketFactory ? socketFactory(port) : net.connect(port, '127.0.0.1');
    let buf = Buffer.alloc(0);
    let upgraded = false;
    const frames = [];
    const client = {
      socket,
      frames,
      closed: false,
      status: null,
    };
    const parseFrames = () => {
      for (;;) {
        if (buf.length < 2) return;
        let len = buf[1] & 0x7f;
        let off = 2;
        if (len === 126) {
          if (buf.length < 4) return;
          len = buf.readUInt16BE(2);
          off = 4;
        }
        if (buf.length < off + len) return;
        frames.push({ opcode: buf[0] & 0x0f, payload: buf.subarray(off, off + len) });
        buf = buf.subarray(off + len);
      }
    };
    socket.on('data', (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      if (!upgraded) {
        const end = buf.indexOf('\r\n\r\n');
        if (end === -1) return;
        const head = buf.subarray(0, end).toString('latin1');
        client.status = Number(head.split(' ')[1]);
        client.head = head;
        buf = buf.subarray(end + 4);
        upgraded = true;
        resolve(client);
      }
      parseFrames();
    });
    socket.on('close', () => {
      client.closed = true;
      if (!upgraded) resolve(client);
    });
    socket.on('error', () => {});
    const write = () =>
      socket.write(
        [
          `GET ${reqPath} HTTP/1.1`,
          'Host: localhost',
          'Connection: Upgrade',
          'Upgrade: websocket',
          'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==',
          'Sec-WebSocket-Version: 13',
          ...Object.entries(headers).map(([k, v]) => `${k}: ${v}`),
          '',
          '',
        ].join('\r\n'),
      );
    if (socketFactory) socket.once('secureConnect', write);
    else socket.once('connect', write);
    socket.once('error', reject);
  });
}

test('WsServer closes connections that never finish the handshake', async () => {
  const events = [];
  const ws = WsServer.start({ port: 0, handshakeTimeoutMs: 300 }, (ev) => events.push(ev.kind));
  try {
    const silent = net.connect(ws.port, '127.0.0.1');
    silent.on('error', () => {});
    const closed = new Promise((r) => silent.once('close', r));
    const started = Date.now();
    await closed;
    const took = Date.now() - started;
    assert.ok(took >= 250 && took < 3000, `closed after ${took}ms`);
    assert.deepEqual(events, []);
  } finally {
    await ws.close();
  }
});

test('WsServer maxConnections counts pending handshakes and frees the slot afterwards', async () => {
  const ws = WsServer.start({ port: 0, maxConnections: 2, handshakeTimeoutMs: 600 }, () => {});
  try {
    const holders = [net.connect(ws.port, '127.0.0.1'), net.connect(ws.port, '127.0.0.1')];
    for (const h of holders) h.on('error', () => {});
    await new Promise((r) => setTimeout(r, 100));
    // Both slots are taken by sockets that have not even sent a request.
    assert.equal(await rawUpgradeStatus(ws.port, '/'), 503);
    await Promise.all(holders.map((h) => new Promise((r) => h.once('close', r))));
    assert.equal(await rawUpgradeStatus(ws.port, '/'), 101);
  } finally {
    await ws.close();
  }
});

test('WsServer validates close codes and truncates long reasons', async () => {
  const opened = [];
  const closes = [];
  const ws = WsServer.start({ port: 0 }, (ev) => {
    if (ev.kind === 'open') opened.push(ev.socketId);
    if (ev.kind === 'close') closes.push(ev);
  });
  try {
    const c = await connectWs(`ws://127.0.0.1:${ws.port}`);
    await waitFor(() => opened.length === 1);
    const id = opened[0];

    for (const bad of [1005, 1006, 1015, 999, 1004, 2999, 5000, 65536, 70000]) {
      assert.throws(() => ws.disconnect(id, bad), /Invalid close code/, String(bad));
      assert.throws(() => ws.disconnectRoom('room', undefined, bad), /Invalid close code/);
    }
    assert.equal(ws.connectionCount(), 1); // nothing above closed the socket

    const reason = 'é'.repeat(100); // 200 bytes
    assert.equal(ws.disconnect(id, 4001, reason), true);
    await waitFor(() => c.closed !== null);
    assert.equal(c.closed.code, 4001);
    assert.ok(Buffer.byteLength(c.closed.reason) <= 123, 'reason fits a close frame');
    assert.ok(c.closed.reason.length > 50);
    await waitFor(() => closes.length === 1);
    assert.equal(closes[0].code, 4001);
    assert.equal(ws.disconnect('no-such-socket', 1000), false);
  } finally {
    await ws.close();
  }
});

test('WsServer accepts a plain close and reports the peer code', async () => {
  const closes = [];
  const ws = WsServer.start({ port: 0 }, (ev) => {
    if (ev.kind === 'close') closes.push(ev);
  });
  try {
    const c = await connectWs(`ws://127.0.0.1:${ws.port}`);
    await waitFor(() => ws.connectionCount() === 1);
    c.ws.close(4123, 'client done');
    await waitFor(() => closes.length === 1);
    assert.equal(closes[0].code, 4123);
    assert.equal(closes[0].reason, 'client done');
    assert.equal(ws.connectionCount(), 0);
  } finally {
    await ws.close();
  }
});

test('WsServer limits unhandled messages per socket (backpressure)', async () => {
  const pending = [];
  let active = 0;
  let maxActive = 0;
  let delivered = 0;
  const ws = WsServer.start({ port: 0, maxInFlightMessages: 2 }, (ev) => {
    if (ev.kind !== 'message') return;
    delivered += 1;
    active += 1;
    maxActive = Math.max(maxActive, active);
    return new Promise((resolve) =>
      pending.push(() => {
        active -= 1;
        resolve();
      }),
    );
  });
  try {
    const c = await connectWs(`ws://127.0.0.1:${ws.port}`);
    for (let i = 0; i < 10; i++) c.ws.send(`m${i}`);
    await new Promise((r) => setTimeout(r, 300));
    assert.equal(delivered, 2, 'only two messages reach the handler while it is busy');

    const deadline = Date.now() + 4000;
    while (delivered < 10 && Date.now() < deadline) {
      pending.splice(0).forEach((done) => done());
      await new Promise((r) => setTimeout(r, 20));
    }
    pending.splice(0).forEach((done) => done());
    assert.equal(delivered, 10);
    assert.ok(maxActive <= 2, `max in flight was ${maxActive}`);
  } finally {
    await ws.close();
  }
});

test('WsServer: a peer that never answers pings is closed with 1008', async () => {
  const closes = [];
  const ws = WsServer.start({ port: 0, pingIntervalMs: 200, pingTimeoutMs: 500 }, (ev) => {
    if (ev.kind === 'close') closes.push(ev);
  });
  try {
    const raw = await rawClient(ws.port);
    assert.equal(raw.status, 101);
    await waitFor(() => closes.length === 1, 5000);
    assert.equal(closes[0].code, 1008);
    assert.equal(closes[0].reason, 'Ping timeout');
    await waitFor(() => raw.closed, 3000);
    raw.socket.destroy();
  } finally {
    await ws.close();
  }
});

test('WsServer closes a socket that stops reading (slowConsumer close) with 1013', async () => {
  const opened = [];
  const closes = [];
  const ws = WsServer.start(
    { port: 0, sendQueueSize: 8, sendTimeoutMs: 300, pingIntervalMs: 0 },
    (ev) => {
      if (ev.kind === 'open') opened.push(ev.socketId);
      if (ev.kind === 'close') closes.push(ev);
    },
  );
  try {
    const raw = await rawClient(ws.port);
    raw.socket.pause(); // stop reading entirely
    await waitFor(() => opened.length === 1);
    const big = 'x'.repeat(512 * 1024);
    let refused = false;
    for (let i = 0; i < 400 && !refused; i++) {
      refused = !ws.sendText(opened[0], big);
      if (i % 20 === 0) await new Promise((r) => setTimeout(r, 5));
    }
    assert.ok(refused, 'a send was refused once the queue filled up');
    await waitFor(() => closes.length === 1, 5000);
    assert.equal(closes[0].code, 1013);
    assert.equal(ws.connectionCount(), 0);
    raw.socket.destroy();
  } finally {
    await ws.close();
  }
});

test('WsServer slowConsumer drop keeps the socket until a write times out', async () => {
  const opened = [];
  const closes = [];
  const ws = WsServer.start(
    {
      port: 0,
      sendQueueSize: 8,
      sendTimeoutMs: 400,
      slowConsumer: 'drop',
      pingIntervalMs: 0,
    },
    (ev) => {
      if (ev.kind === 'open') opened.push(ev.socketId);
      if (ev.kind === 'close') closes.push(ev);
    },
  );
  try {
    const raw = await rawClient(ws.port);
    raw.socket.pause();
    await waitFor(() => opened.length === 1);
    const big = 'x'.repeat(512 * 1024);
    let refused = 0;
    for (let i = 0; i < 400; i++) {
      if (!ws.sendText(opened[0], big)) refused += 1;
      if (i % 20 === 0) await new Promise((r) => setTimeout(r, 5));
    }
    assert.ok(refused > 0, 'drop policy refuses messages that do not fit');
    await waitFor(() => closes.length === 1, 5000);
    // The stalled write timed out, so there was no close handshake.
    assert.equal(closes[0].code, 1006);
    raw.socket.destroy();
  } finally {
    await ws.close();
  }
});

test('WsServer negotiates Sec-WebSocket-Protocol and reports remoteAddress', async () => {
  const opens = [];
  const ws = WsServer.start({ port: 0, protocols: ['chat.v2', 'chat.v1'] }, (ev) => {
    if (ev.kind === 'open') opens.push(ev);
  });
  try {
    const c = await new Promise((resolve, reject) => {
      const sock = new WebSocket(`ws://127.0.0.1:${ws.port}`, ['chat.v1', 'chat.v2']);
      sock.addEventListener('open', () => resolve(sock));
      sock.addEventListener('error', reject);
    });
    assert.equal(c.protocol, 'chat.v2');
    await waitFor(() => opens.length === 1);
    assert.equal(opens[0].protocol, 'chat.v2');
    assert.match(opens[0].remoteAddress, /^127\.0\.0\.1:\d+$/);
    c.close();

    const none = await rawClient(ws.port, { headers: { 'Sec-WebSocket-Protocol': 'other' } });
    assert.equal(none.status, 101);
    assert.doesNotMatch(none.head, /sec-websocket-protocol/i);
    none.socket.destroy();

    assert.throws(
      () => WsServer.start({ port: 0, protocols: ['bad token'] }, () => {}),
      /Invalid protocol/,
    );
  } finally {
    await ws.close();
  }
});

test('WsServer origin wildcards and empty path', async () => {
  const ws = WsServer.start(
    {
      port: 0,
      path: '',
      allowedOrigins: ['https://*.example.com', 'http://localhost:*'],
    },
    () => {},
  );
  try {
    const status = (origin) => rawUpgradeStatus(ws.port, '/anything', origin ? { Origin: origin } : {});
    assert.equal(await status('https://app.example.com'), 101);
    assert.equal(await status('https://a.b.example.com'), 101);
    assert.equal(await status('http://localhost:3000'), 101);
    assert.equal(await status('https://example.com'), 403);
    assert.equal(await status('https://example.com.evil.test'), 403);
    assert.equal(await status('https://evil.test/.example.com'), 403);
    assert.equal(await status(undefined), 403);
  } finally {
    await ws.close();
  }
});

test('WsServer rejects invalid options', () => {
  assert.throws(() => WsServer.start({ port: 0, slowConsumer: 'maybe' }, () => {}), /slowConsumer/);
  assert.throws(
    () => WsServer.start({ port: 0, tls: { cert: 'nope', key: 'nope' } }, () => {}),
    /tls/,
  );
});

test('WsServer.close() resolves with a client that ignores the close handshake', async () => {
  const closes = [];
  const ws = WsServer.start({ port: 0 }, (ev) => {
    if (ev.kind === 'close') closes.push(ev);
  });
  const raw = await rawClient(ws.port);
  assert.equal(raw.status, 101);
  await waitFor(() => ws.connectionCount() === 1);
  const started = Date.now();
  await ws.close();
  const took = Date.now() - started;
  assert.ok(took < 4500, `close() took ${took}ms`);
  await waitFor(() => closes.length === 1);
  assert.equal(closes[0].code, 1001);
  assert.equal(ws.connectionCount(), 0);
  raw.socket.destroy();
});

function hasOpenssl() {
  try {
    execFileSync('openssl', ['version'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

test('WsServer serves wss:// with a PEM certificate', async (t) => {
  if (!hasOpenssl()) {
    t.skip('openssl not available');
    return;
  }
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ferro-ws-tls-'));
  try {
    const keyFile = path.join(dir, 'key.pem');
    const certFile = path.join(dir, 'cert.pem');
    execFileSync(
      'openssl',
      [
        'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
        '-keyout', keyFile, '-out', certFile, '-subj', '/CN=localhost',
        '-addext', 'subjectAltName=DNS:localhost,IP:127.0.0.1',
      ],
      { stdio: 'ignore' },
    );
    const cert = fs.readFileSync(certFile);
    const key = fs.readFileSync(keyFile, 'utf8');

    const opens = [];
    const errors = [];
    const ws = WsServer.start(
      { port: 0, tls: { cert, key } },
      (ev) => {
        if (ev.kind === 'open') {
          opens.push(ev.socketId);
          ws.sendText(ev.socketId, 'hello over tls');
        }
      },
      (err) => errors.push(err),
    );
    try {
      const raw = await rawClient(ws.port, {
        socketFactory: (port) =>
          tls.connect({ port, host: '127.0.0.1', ca: cert, servername: 'localhost' }),
      });
      assert.equal(raw.status, 101);
      await waitFor(() => raw.frames.length === 1);
      assert.equal(raw.frames[0].payload.toString(), 'hello over tls');
      raw.socket.destroy();

      // A plaintext client against the TLS port fails the TLS handshake and is reported.
      const plain = net.connect(ws.port, '127.0.0.1');
      plain.on('error', () => {});
      plain.write('GET / HTTP/1.1\r\n\r\n');
      await waitFor(() => errors.some((e) => e.code === 'WS_TLS_HANDSHAKE_FAILED'));
      plain.destroy();
    } finally {
      await ws.close();
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WsServer reports and counts bus messages it cannot publish', async () => {
  const errors = [];
  const ws = WsServer.start(
    { port: 0, redisUrl: 'redis://127.0.0.1:1', redisChannel: 'unreachable' },
    () => {},
    (err) => errors.push(err),
  );
  try {
    assert.equal(ws.droppedBusMessages(), 0);
    ws.emitToRoom('room', 'evt', { a: 1 });
    await waitFor(() => ws.droppedBusMessages() >= 1, 8000);
    assert.ok(errors.some((e) => e.code === 'WS_BUS_PUBLISH_FAILED'));
    assert.ok(errors.every((e) => e instanceof Error));
  } finally {
    await ws.close();
  }
});

test('WsServer sends to and disconnects a socket on another instance through Redis', async (t) => {
  const redis = await startEphemeralRedis();
  if (!redis) {
    t.skip('No local redis-server or REDIS_URL available');
    return;
  }
  const channel = `ferrows_sock_${Date.now()}`;
  const onB = [];
  const wsA = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, () => {});
  const wsB = WsServer.start({ port: 0, redisUrl: redis.url, redisChannel: channel }, (ev) => {
    if (ev.kind === 'open') onB.push(ev.socketId);
  });
  try {
    await new Promise((r) => setTimeout(r, 300));
    const client = await connectWs(`ws://127.0.0.1:${wsB.port}`);
    await waitFor(() => onB.length === 1);

    // The id is unknown on A, so A forwards it; B delivers it.
    assert.equal(wsA.send(onB[0], 'ping', { n: 1 }), false);
    await waitFor(() => client.messages.length === 1);
    assert.deepEqual(JSON.parse(client.messages[0].data), { event: 'ping', data: { n: 1 } });
    assert.equal(wsA.sendText(onB[0], 'raw'), false);
    await waitFor(() => client.messages.length === 2);
    assert.equal(client.messages[1].data, 'raw');

    assert.equal(wsA.disconnect(onB[0], 4009, 'moved'), false);
    await waitFor(() => client.closed !== null);
    assert.equal(client.closed.code, 4009);
    assert.equal(wsA.droppedBusMessages(), 0);
  } finally {
    await wsA.close();
    await wsB.close();
    await redis.stop();
  }
});
