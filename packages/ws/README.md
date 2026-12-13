# @ferro-js/ws

[![npm](https://img.shields.io/npm/v/@ferro-js/ws)](https://www.npmjs.com/package/@ferro-js/ws) ![license](https://img.shields.io/npm/l/@ferro-js/ws) ![node](https://img.shields.io/node/v/@ferro-js/ws)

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

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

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

### What the handler receives

`onEvent` is called for every socket event, in order per socket. If it returns a promise, the message counts as in flight until it settles (this is how backpressure works, see below).

| `kind` | Fields |
| --- | --- |
| `open` | `socketId`, `path`, `query`, `headers` (lowercased), `remoteAddress`, `protocol` |
| `message` | `socketId` and `text` (text frame) or `binary` (`Buffer`) |
| `close` | `socketId`, `code`, `reason` |

Authenticate in the `open` handler, using `query` or `headers`, and call `ws.disconnect(socketId, 4401, 'unauthorized')` when it fails. `allowedOrigins` is separate and only protects browsers (Cross-Site WebSocket Hijacking).

### Sending

```js
ws.send(socketId, 'welcome', { id: socketId });   // text frame: {"event":"welcome","data":{"id":"..."}}
ws.sendText(socketId, 'plain text');
ws.sendBinary(socketId, Buffer.from([1, 2, 3]));
```

Every `send*` returns `true` when the message was queued and `false` when the socket does not exist (or, with `slowConsumer: 'drop'`, its queue is full). Browser side:

```js
const socket = new WebSocket('ws://localhost:4001/v1/ws?token=...', ['chat.v1']);
socket.onmessage = (e) => {
  const { event, data } = JSON.parse(e.data);
};
socket.send('hello');                              // arrives as event.text
```

### Rooms, metadata and broadcasting

```js
ws.join(socketId, 'room:42');                      // false if the socket is gone
ws.leave(socketId, 'room:42');
ws.getRooms(socketId);                             // ['room:42']
ws.getRoomMembers('room:42');                      // socket ids on this instance
ws.setMeta(socketId, 'user', { id: 7 });           // arbitrary JSON, kept until the socket closes
ws.getMeta(socketId, 'user');
ws.getRoomClients('room:42');                      // [{ id, rooms, meta }]

ws.emitToRoom('room:42', 'chat', { text: 'hi' });  // number of sockets reached on this instance
ws.sendTextToRoom('room:42', 'raw text');
ws.broadcast('announcement', { text: 'maintenance' }, exceptSocketId);
ws.broadcastText('raw text');

ws.disconnect(socketId, 4000, 'kicked');           // codes 1000-1003, 1007-1014 or 3000-4999
ws.disconnectRoom('room:42', undefined, 1001, 'room closed');
```

Rooms are created when the first socket joins and removed when the last one leaves or disconnects. The counts returned by `emitToRoom`, `sendTextToRoom`, `broadcast` and `disconnectRoom` cover local deliveries only.

### Scaling out with Redis

```js
const ws = WsServer.start({ port: 4001, redisUrl: process.env.REDIS_URL, redisChannel: 'myapp:ws' }, onEvent, onError);
```

With `redisUrl`, `emitToRoom`, `broadcast`, `disconnectRoom` and `send`/`sendText`/`disconnect` by socket id also reach sockets connected to other instances. Binary sends stay local. Redis Pub/Sub is at most once, so treat it as a best-effort fan-out and keep important state elsewhere.

### TLS and sub-protocols

```js
import { readFileSync } from 'node:fs';

WsServer.start({
  port: 443,
  tls: { cert: readFileSync('fullchain.pem'), key: readFileSync('privkey.pem') },   // serves wss://
  protocols: ['chat.v1', 'chat.v2'],         // first protocol the client offers that matches wins
  allowedOrigins: ['https://app.example.com', 'https://*.example.com'],
}, onEvent);
```

Without `tls` the server speaks plain `ws://`; terminate TLS in a reverse proxy in that case and read `x-forwarded-for` from `event.headers` if you trust the proxy.

### Shutting down

```js
await ws.close();     // stops accepting, closes every connection, waits up to 3 s, then aborts what is left
```

`connectionCount()`, `roomCount()` and `droppedBusMessages()` expose basic gauges, and `ws.port` / `ws.address` tell you where a `port: 0` server ended up.

## Behaviour worth knowing

- **Inbound backpressure.** A message counts as unhandled until your handler returns, or until the promise it returns settles. Once a socket has `maxInFlightMessages` (default 32) unhandled messages the server stops reading from it, so a slow handler slows that client down through TCP instead of growing a queue. Handlers are still called in order.
- **Slow consumers.** Each socket has a queue of `sendQueueSize` messages. When it is full, `slowConsumer: 'close'` (default) closes the socket with 1013 and `'drop'` drops the message (the `send*` call returns `false`). Independently, a single write that takes longer than `sendTimeoutMs` closes the connection; its `close` event has code `1006`.
- **Closing.** `disconnect`/`disconnectRoom` throw for codes that must not appear in a close frame (anything but 1000-1003, 1007-1014 and 3000-4999) and cut the reason to 123 bytes on a character boundary. Closes wait up to 5 seconds for the peer's Close frame (1 second after a ping timeout or slow consumer). `close()` waits up to 3 seconds, then drops the remaining connections; every connection still gets its `close` event.
- **Heartbeat.** After each Ping the peer has `pingTimeoutMs` to send anything (a Pong or a data frame); then it is closed with 1008. Reading that is paused by backpressure does not count against the peer.
- **Limits are clamped, not rejected:** `maxMessageBytes` >= 1024, `sendQueueSize` 8..16384, `maxInFlightMessages` 1..4096, `pingTimeoutMs` >= 500, timeouts >= 100 ms.
- **Redis bus.** Delivery is at most once. A publish is never retried once it may have reached Redis (a timeout does not tell whether it did), so a message is never delivered twice; a connection that sat idle is health-checked first and replaced if it is dead. If the publish fails the message is dropped and counted in `droppedBusMessages()` and reported to `onError` (`WS_BUS_PUBLISH_FAILED`, at most once every 5 seconds per error). Messages sent while an instance is not subscribed are lost. `emitToRoom`, `broadcast` and `disconnectRoom` return the number of sockets **on this instance** only. `send`, `sendText` and `disconnect` forward an id that is not connected here to the other instances (fire and forget, returns `false`); binary frames are never forwarded.
- **`onError(err)`** (third argument of `WsServer.start`) receives background failures with a `code`: `WS_BUS_*`, `WS_TLS_HANDSHAKE_FAILED`, `WS_ACCEPT_FAILED`.
- `connectionCount()` counts sockets that completed the handshake; `maxConnections` also counts handshakes in progress.

## Not supported (backlog)

- `permessage-deflate`: the WebSocket library used (tungstenite 0.28) does not implement it.
- Attaching to an existing Node `http.Server` / `https.Server` `upgrade` event. The only way in is the private `socket._handle.fd`, which does not exist on Windows or for TLS sockets, and Node has already consumed the request. Run the server on its own port, or route the path to it in your reverse proxy.
- Client certificates / mTLS and TLS hot reload (restart the server to change certificates).

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface WsEvent {
  /** `open`, `message` or `close`. */
  kind: 'open' | 'message' | 'close'
  socketId: string
  /** Present on `open`. The request path as sent by the client. */
  path?: string
  /** Present on `open`. */
  query?: Record<string, string>
  /** Lowercased HTTP handshake headers; present on `open`. */
  headers?: Record<string, string>
  /**
   * Peer address (`ip:port`) of the TCP connection; present on `open`. Behind a proxy this is
   * the proxy, so read `x-forwarded-for` from `headers` yourself if you trust it.
   */
  remoteAddress?: string
  /** Sub-protocol selected through the `protocols` option; present on `open` when one matched. */
  protocol?: string
  /** Present on text `message`. */
  text?: string
  /** Present on binary `message`. */
  binary?: Buffer
  /**
   * Close status code; present on `close` when known. `1006` means the connection ended
   * without a close handshake because a send timed out.
   */
  code?: number
  /** Close reason; present on `close` when known. */
  reason?: string
}
export interface WsTlsOptions {
  /** PEM certificate chain (leaf first). */
  cert: string | Buffer
  /** PEM private key (PKCS#8, PKCS#1 or SEC1). */
  key: string | Buffer
}
export interface WsServerOptions {
  /** Interface to bind (default: `127.0.0.1`). */
  host?: string
  /** TCP port to bind (`0` chooses an available OS port). */
  port: number
  /**
   * Optional WebSocket endpoint path (e.g. `/v1/ws`). Rejects other paths with 404. A missing
   * leading slash is added; an empty string means any path.
   */
  path?: string
  /**
   * Allowed `Origin` headers for CSWSH protection; other origins get 403, and so does a
   * request without an `Origin` header. Entries are compared case-insensitively and may use
   * `*` for host characters: `https://*.example.com`, `http://localhost:*`. A bare `*` allows
   * everything, including requests without an origin.
   */
  allowedOrigins?: Array<string>
  /**
   * Sub-protocols the server speaks, in preference order. The first one the client offers in
   * `Sec-WebSocket-Protocol` is selected and reported as `protocol` on `open`. If none matches,
   * the connection is still accepted without a protocol.
   */
  protocols?: Array<string>
  /** Serve `wss://` directly. Without it the server speaks plain `ws://` (terminate TLS in a proxy). */
  tls?: WsTlsOptions
  /** Max incoming message/frame size in bytes (default: 1048576 / 1 MiB; minimum 1024). */
  maxMessageBytes?: number
  /**
   * Max concurrent connections, including connections still in the handshake (default:
   * 100000; minimum 1). Further connections get `503`.
   */
  maxConnections?: number
  /** Max queued outbound messages per socket (default: 256; clamped to 8..=16384). */
  sendQueueSize?: number
  /**
   * What happens when a socket's outbound queue is full: `close` (default) closes it with
   * 1013, `drop` drops the message and makes the send return `false`.
   */
  slowConsumer?: 'close' | 'drop'
  /**
   * Max time in milliseconds a single write to a client may take before the connection is
   * closed as a dead or stalled consumer (default: 10000; minimum 100).
   */
  sendTimeoutMs?: number
  /**
   * Max unhandled `message` events per socket (default: 32; clamped to 1..=4096). A message
   * counts until the handler returns, or until its promise settles if it returns one. At the
   * limit the server stops reading from that socket, which pushes back on the client through
   * TCP.
   */
  maxInFlightMessages?: number
  /** Max time in milliseconds for the TLS and WebSocket handshakes (default: 10000; minimum 100). */
  handshakeTimeoutMs?: number
  /** Heartbeat Ping interval in milliseconds (default: 25000; `0` disables heartbeat). */
  pingIntervalMs?: number
  /**
   * Max time in milliseconds to wait for the peer to send anything after a Ping before the
   * socket is closed with 1008 (default: 10000; minimum 500).
   */
  pingTimeoutMs?: number
  /**
   * Optional Redis URL (`redis://` or `rediss://`) to enable cross-instance Pub/Sub scaling.
   * Delivery is at most once: messages published while an instance is disconnected from Redis,
   * or that fail to publish, are lost (see `droppedBusMessages()` and `onError`).
   */
  redisUrl?: string
  /** Redis Pub/Sub channel name (default: `ferrows:bus`). */
  redisChannel?: string
}
export interface WsClientSnapshot {
  id: string
  rooms: Array<string>
  meta: Record<string, any>
}
/**
 * High-throughput, low-RAM RFC 6455 WebSocket server with rooms, heartbeats,
 * and optional Redis Pub/Sub horizontal scaling powered by Rust + Tokio.
 */
export declare class WsServer {
  /**
   * Bind and start the WebSocket server. Throws immediately if the port cannot be bound or an
   * option is invalid.
   *
   * `onError` receives background failures (Redis bus, failed TLS handshakes, accept errors) as
   * `Error` objects with a `code`; the same error is reported at most once every 5 seconds.
   */
  static start(options: WsServerOptions, onEvent: (event: WsEvent) => Promise<unknown> | unknown, onError?: (error: Error & { code: string }) => void): WsServer
  /** Actual TCP port the server is listening on (useful when `port: 0` was passed). */
  get port(): number
  /** Bound socket address (`host:port`). */
  get address(): string
  /** Sockets connected to this instance (completed handshakes only). */
  connectionCount(): number
  roomCount(): number
  /**
   * Messages for other instances that were not published to Redis (bus queue full, or Redis
   * unreachable after one reconnect). Always `0` without `redisUrl`.
   */
  droppedBusMessages(): number
  join(socketId: string, room: string): boolean
  leave(socketId: string, room: string): boolean
  getRooms(socketId: string): Array<string>
  getRoomMembers(room: string): Array<string>
  setMeta(socketId: string, key: string, value: any): boolean
  getMeta(socketId: string, key: string): Json | null
  /** Return all locally connected sockets currently in `room` along with their rooms & metadata. */
  getRoomClients(room: string): Array<WsClientSnapshot>
  /**
   * Send a JSON `{ event, data }` message to a single socket. Returns `true` when it was queued
   * on this instance. With `redisUrl`, an id that is not connected here is forwarded to the
   * other instances (fire and forget) and `false` is returned.
   */
  send(socketId: string, event: string, data: any): boolean
  /** Send a raw UTF-8 text frame to a single socket (forwarded to other instances like `send`). */
  sendText(socketId: string, text: string): boolean
  /**
   * Send a raw binary frame to a single socket on this instance (binary frames are not
   * forwarded through Redis).
   */
  sendBinary(socketId: string, data: Buffer): boolean
  /**
   * Emit a JSON `{ event, data }` message to all sockets in `room`, and to the other instances
   * when `redisUrl` is set. The returned count only includes sockets on this instance.
   */
  emitToRoom(room: string, event: string, data: any): number
  /**
   * Send a raw UTF-8 text frame to all sockets in `room`, and to the other instances when
   * `redisUrl` is set. The returned count only includes sockets on this instance.
   */
  sendTextToRoom(room: string, text: string): number
  /**
   * Broadcast a JSON `{ event, data }` message to all connected sockets (optionally excluding
   * one socket), and to the other instances when `redisUrl` is set. The returned count only
   * includes sockets on this instance.
   */
  broadcast(event: string, data: any, exceptSocketId?: string | undefined | null): number
  /** Broadcast a raw UTF-8 text frame to all connected sockets (see `broadcast` for the count). */
  broadcastText(text: string, exceptSocketId?: string | undefined | null): number
  /**
   * Close a single socket after the messages already queued for it. `code` must be 1000-1003,
   * 1007-1014 or 3000-4999 (otherwise this throws); `reason` is cut to 123 bytes. Returns `true`
   * when the socket is connected to this instance. With `redisUrl`, an id that is not local is
   * forwarded to the other instances (fire and forget).
   */
  disconnect(socketId: string, code?: number | undefined | null, reason?: string | undefined | null): boolean
  /**
   * Close all sockets in `room` (optionally excluding `exceptRoom`), on every instance when
   * `redisUrl` is set. Codes are validated as in `disconnect`. The returned count only
   * includes sockets on this instance.
   */
  disconnectRoom(room: string, exceptRoom?: string | undefined | null, code?: number | undefined | null, reason?: string | undefined | null): number
  /**
   * Close all connections (1001), stop accepting new ones and shut down the Redis bus. Waits up
   * to 3 seconds for the close handshakes, then drops whatever is left.
   */
  close(): Promise<void>
}
```

## License

MIT
