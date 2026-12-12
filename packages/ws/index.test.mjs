import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import http from 'node:http';
import net from 'node:net';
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
