# @ferro-js/ws

High-throughput, low-RAM RFC 6455 WebSocket server for Node.js powered by Rust + Tokio (`socket.io` / `ws` alternative).

## Features
- Native RFC 6455 WebSockets — works with standard browser `new WebSocket(...)` (zero client library bundle).
- Built-in rooms (`join`, `leave`, `emitToRoom`, `disconnectRoom`), per-socket metadata (`setMeta`, `getRoomClients`), and zero-copy `Bytes` / `Utf8Bytes` fan-out.
- Automatic Ping/Pong heartbeat & dead-connection reaping off Node's event loop.
- Backpressure in both directions: a bounded per-connection send queue with a write deadline (`slowConsumer`, `sendTimeoutMs`) and a cap on unhandled inbound messages (`maxInFlightMessages`). Plus `maxMessageBytes`, `maxConnections`, `handshakeTimeoutMs`, path matching, and `allowedOrigins` CSWSH protection (with `*` wildcards).
- `wss://` with `tls: { cert, key }` (PEM) and `Sec-WebSocket-Protocol` negotiation (`protocols`).
- Optional Redis Pub/Sub horizontal scaling (`redisUrl`) using `rustls` (zero OpenSSL system dependencies) for cross-instance `emitToRoom`, `broadcast`, `disconnectRoom`, and `send`/`sendText`/`disconnect` by socket id.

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

## Behaviour worth knowing

- **Inbound backpressure.** A message counts as unhandled until your handler returns, or until the promise it returns settles. Once a socket has `maxInFlightMessages` (default 32) unhandled messages the server stops reading from it, so a slow handler slows that client down through TCP instead of growing a queue. Handlers are still called in order.
- **Slow consumers.** Each socket has a queue of `sendQueueSize` messages. When it is full, `slowConsumer: 'close'` (default) closes the socket with 1013 and `'drop'` drops the message (the `send*` call returns `false`). Independently, a single write that takes longer than `sendTimeoutMs` closes the connection; its `close` event has code `1006`.
- **Closing.** `disconnect`/`disconnectRoom` throw for codes that must not appear in a close frame (anything but 1000-1003, 1007-1014 and 3000-4999) and cut the reason to 123 bytes on a character boundary. Closes wait up to 5 seconds for the peer's Close frame (1 second after a ping timeout or slow consumer). `close()` waits up to 3 seconds, then drops the remaining connections; every connection still gets its `close` event.
- **Heartbeat.** After each Ping the peer has `pingTimeoutMs` to send anything (a Pong or a data frame); then it is closed with 1008. Reading that is paused by backpressure does not count against the peer.
- **Limits are clamped, not rejected:** `maxMessageBytes` >= 1024, `sendQueueSize` 8..16384, `maxInFlightMessages` 1..4096, `pingTimeoutMs` >= 500, timeouts >= 100 ms.
- **Redis bus.** Delivery is at most once. A publish is retried once on a fresh connection; after that the message is dropped and counted in `droppedBusMessages()` and reported to `onError` (`WS_BUS_PUBLISH_FAILED`, at most once every 5 seconds per error). Messages sent while an instance is not subscribed are lost. `emitToRoom`, `broadcast` and `disconnectRoom` return the number of sockets **on this instance** only. `send`, `sendText` and `disconnect` forward an id that is not connected here to the other instances (fire and forget, returns `false`); binary frames are never forwarded.
- **`onError(err)`** (third argument of `WsServer.start`) receives background failures with a `code`: `WS_BUS_*`, `WS_TLS_HANDSHAKE_FAILED`, `WS_ACCEPT_FAILED`.
- `connectionCount()` counts sockets that completed the handshake; `maxConnections` also counts handshakes in progress.

## Not supported (backlog)

- `permessage-deflate`: the WebSocket library used (tungstenite 0.28) does not implement it.
- Attaching to an existing Node `http.Server` / `https.Server` `upgrade` event. The only way in is the private `socket._handle.fd`, which does not exist on Windows or for TLS sockets, and Node has already consumed the request. Run the server on its own port, or route the path to it in your reverse proxy.
- Client certificates / mTLS and TLS hot reload (restart the server to change certificates).
