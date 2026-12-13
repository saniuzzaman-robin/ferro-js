import assert from 'node:assert/strict';
import test from 'node:test';
import { createWsClient } from './dist/index.js';

function createMockWsEnv() {
  const instances = [];

  class MockWebSocket {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;

    readyState = 0;
    sent = [];
    onopen = null;
    onmessage = null;
    onerror = null;
    onclose = null;

    constructor(url) {
      this.url = url;
      instances.push(this);
    }

    send(data) {
      this.sent.push(data);
    }

    close(code = 1000, reason = '') {
      this.readyState = 3;
      this.onclose?.({ code, reason });
    }

    // Helpers for tests
    serverOpen() {
      this.readyState = 1;
      this.onopen?.({});
    }

    serverMessage(obj) {
      this.onmessage?.({ data: JSON.stringify(obj) });
    }

    serverClose(code = 1006, reason = '') {
      this.readyState = 3;
      this.onclose?.({ code, reason });
    }
  }

  return { MockWebSocket, instances };
}

test('ws-client ticket auth, ready handshake, typed events, topics, and reconnect resync', async () => {
  const { MockWebSocket, instances } = createMockWsEnv();
  let ticketCount = 0;
  const statuses = [];
  const received = [];
  let resyncs = 0;

  const client = createWsClient({
    url: 'wss://example.com/v1/ws',
    getTicket: async () => `tok-${++ticketCount}`,
    reconnectMinMs: 50,
    reconnectMaxMs: 100,
    WebSocket: MockWebSocket,
  });

  client.subscribeStatus(() => statuses.push(client.getStatus()));
  client.on('message', (data) => received.push(data));
  client.onResync(() => {
    resyncs += 1;
  });

  const unsubTopic = client.subscribeTopic(
    'comp:1',
    { event: 'competition-follow', data: { competitionId: '1' } },
    { event: 'competition-unfollow', data: { competitionId: '1' } },
  );

  const release1 = client.acquire();
  const release2 = client.acquire();

  await new Promise((r) => setTimeout(r, 20));
  assert.equal(instances.length, 1);
  assert.equal(instances[0].url, 'wss://example.com/v1/ws?ticket=tok-1');
  assert.equal(client.getStatus(), 'connecting');

  // Open + ready handshake -> auto-joins subscribed topic
  instances[0].serverOpen();
  instances[0].serverMessage({ event: 'ready', data: { userId: 'u1' } });
  assert.equal(client.getStatus(), 'online');
  assert.equal(resyncs, 0);
  assert.deepEqual(JSON.parse(instances[0].sent[0]), {
    event: 'competition-follow',
    data: { competitionId: '1' },
  });

  // Receive typed message
  instances[0].serverMessage({ event: 'message', data: { body: 'hi' } });
  assert.deepEqual(received, [{ body: 'hi' }]);

  // Simulate network drop -> reconnects with new ticket, re-joins topic, fires resync
  instances[0].serverClose(1006, 'drop');
  assert.equal(client.getStatus(), 'connecting');
  await new Promise((r) => setTimeout(r, 140));
  assert.equal(instances.length, 2);
  assert.equal(instances[1].url, 'wss://example.com/v1/ws?ticket=tok-2');
  instances[1].serverOpen();
  instances[1].serverMessage({ event: 'ready', data: { userId: 'u1' } });
  assert.equal(client.getStatus(), 'online');
  assert.equal(resyncs, 1);
  assert.deepEqual(JSON.parse(instances[1].sent[0]), {
    event: 'competition-follow',
    data: { competitionId: '1' },
  });

  // Unsubscribe topic sends leaveFrame
  unsubTopic();
  assert.deepEqual(JSON.parse(instances[1].sent[1]), {
    event: 'competition-unfollow',
    data: { competitionId: '1' },
  });

  // Auth close (4401) stops auto-reconnecting
  instances[1].serverClose(4401, 'Session revoked');
  assert.equal(client.getStatus(), 'offline');
  await new Promise((r) => setTimeout(r, 120));
  assert.equal(instances.length, 2);

  // Reference-counted release
  release1();
  release2();
  assert.equal(client.getStatus(), 'offline');
});

test('ws-client getTicket returning null stops cleanly as offline', async () => {
  const { MockWebSocket, instances } = createMockWsEnv();
  const client = createWsClient({
    url: 'wss://example.com/v1/ws',
    getTicket: async () => null,
    WebSocket: MockWebSocket,
  });
  client.connect();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(instances.length, 0);
  assert.equal(client.getStatus(), 'offline');
  client.disconnect();
});
