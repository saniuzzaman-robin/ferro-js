# @ferro-js/ws-client

Tiny (~2 KB gzipped), zero-dependency, typed browser & Node WebSocket client for [`@ferro-js/ws`](../ws) (`socket.io-client` alternative).

## Features
- Native RFC 6455 `WebSocket` — zero runtime dependencies.
- Typed `{ event, data }` messaging (`on`, `once`, `send`, `emitLocal`).
- Async ticket/token auth hook (`getTicket`) with automatic stop on `4401`/`4403`.
- Exponential backoff + jitter reconnection and `onResync` recovery hook.
- Reference-counted `acquire()` and `subscribeTopic()` (auto re-joins rooms on reconnect).
- Browser tab-visibility pause + presence reporting.
- Framework-agnostic (`useSyncExternalStore`-compatible) + optional `@ferro-js/ws-client/react` hooks.

## Install

```bash
npm install @ferro-js/ws-client
```

## Usage

```ts
import { createWsClient } from '@ferro-js/ws-client';

type Events = {
  message: { id: string; body: string };
  notification: { title: string };
};

const ws = createWsClient<Events>({
  url: 'wss://api.example.com/v1/ws',
  getTicket: async () => {
    const res = await fetch('/v1/realtime/ticket', { method: 'POST' });
    if (res.status === 401) return null;
    return (await res.json()).ticket;
  },
});

const stop = ws.acquire();
ws.on('message', (msg) => console.log(msg.body));
const unfollow = ws.subscribeTopic(
  'room:lobby',
  { event: 'join', data: { room: 'lobby' } },
  { event: 'leave', data: { room: 'lobby' } },
);
```
