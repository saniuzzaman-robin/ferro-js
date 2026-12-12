# @ferro-js/ws

High-throughput, low-RAM RFC 6455 WebSocket server for Node.js powered by Rust + Tokio (`socket.io` / `ws` alternative).

## Features
- Native RFC 6455 WebSockets — works with standard browser `new WebSocket(...)` (zero client library bundle).
- Built-in rooms (`join`, `leave`, `emitToRoom`, `disconnectRoom`), per-socket metadata (`setMeta`, `getRoomClients`), and zero-copy `Bytes` / `Utf8Bytes` fan-out.
- Automatic Ping/Pong heartbeat & dead-connection reaping off Node's event loop.
- Built-in backpressure (bounded per-connection send queue), `maxMessageBytes`, `maxConnections`, path matching, and `allowedOrigins` CSWSH protection.
- Optional Redis Pub/Sub horizontal scaling (`redisUrl`) using `rustls` (zero OpenSSL system dependencies) for cross-instance `emitToRoom`, `broadcast`, and `disconnectRoom`.

## Install

```bash
npm install @ferro-js/ws
```

## Usage

```js
import { WsServer } from '@ferro-js/ws';

const ws = WsServer.start(
  {
    host: '127.0.0.1',
    port: 4001,
    path: '/v1/ws',
    redisUrl: process.env.REDIS_URL,
  },
  (event) => {
    if (event.kind === 'open') {
      ws.join(event.socketId, 'lobby');
      ws.send(event.socketId, 'welcome', { id: event.socketId });
    } else if (event.kind === 'message' && event.text) {
      ws.emitToRoom('lobby', 'chat', { from: event.socketId, text: event.text });
    }
  },
);
```
