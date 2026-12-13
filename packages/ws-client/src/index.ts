export type FerroWsStatus = 'offline' | 'connecting' | 'online';

export interface FerroWsFrame {
  event: string;
  data?: unknown;
}

export interface FerroWsOptions {
  /** WebSocket endpoint URL (e.g. `wss://api.example.com/v1/ws`), or a function returning it. */
  url: string | (() => string);
  /**
   * Optional async ticket/token fetcher called before each connect.
   * Return `null` to indicate the user is signed out (stops reconnecting cleanly).
   * Throw an error to trigger exponential-backoff retry.
   */
  getTicket?: () => Promise<string | null>;
  /** Query parameter name for the ticket (default: `ticket`). */
  ticketParam?: string;
  /**
   * Wait for the server's `{ event: "ready" }` handshake frame before marking `online`
   * and re-joining topics (default: `true`). Set `false` for unauthenticated sockets.
   */
  waitForReady?: boolean;
  /** Automatically reconnect with exponential backoff + jitter on drops (default: `true`). */
  reconnect?: boolean;
  /** Initial reconnect delay in ms (default: `1000`). */
  reconnectMinMs?: number;
  /** Maximum reconnect delay in ms (default: `30000`). */
  reconnectMaxMs?: number;
  /** Close codes that indicate auth/session revocation and stop auto-reconnect (default: `[4401, 4403]`). */
  authCloseCodes?: number[];
  /**
   * Disconnect after a browser tab stays hidden for this many ms, and reconnect + resync on return
   * (default: `60000`). Set `0` to disable visibility pausing.
   */
  hiddenGraceMs?: number;
  /**
   * Event name sent with `{ visible: boolean }` on connect & browser tab visibility changes
   * (default: `'presence'`). Set `false` to disable.
   */
  presenceEvent?: string | false;
  /** Custom `WebSocket` constructor (defaults to `globalThis.WebSocket`). */
  WebSocket?: typeof WebSocket;
  /** Optional error logger for listener exceptions. */
  onListenerError?: (event: string, error: unknown) => void;
  /** Optional callback fired whenever the underlying WebSocket closes. */
  onClose?: (info: { code: number; reason: string }) => void;
}

export interface FerroWsClient<
  TEvents extends Record<string, unknown> = Record<string, unknown>,
> {
  /** Open the connection (idempotent). */
  connect(): void;
  /** Close the connection and stop reconnecting. */
  disconnect(): void;
  /**
   * Reference-counted connection lifecycle for UI components/hooks.
   * First `acquire()` connects; last release disconnects.
   */
  acquire(): () => void;
  /** Current connection status snapshot (`useSyncExternalStore`-compatible). */
  getStatus(): FerroWsStatus;
  /** Subscribe to status transitions (`useSyncExternalStore`-compatible). */
  subscribeStatus(listener: () => void): () => void;
  /** Listen for a typed server or local event. Returns an unsubscribe function. */
  on<K extends keyof TEvents & string>(
    event: K,
    listener: (data: TEvents[K]) => void,
  ): () => void;
  /** Listen once for a typed event. Returns an unsubscribe function. */
  once<K extends keyof TEvents & string>(
    event: K,
    listener: (data: TEvents[K]) => void,
  ): () => void;
  /** Fires whenever the connection recovers after a prior disconnect or hidden-tab pause. */
  onResync(listener: () => void): () => void;
  /** Dispatch an event locally into the bus without sending over the network. */
  emitLocal<K extends keyof TEvents & string>(event: K, data: TEvents[K]): void;
  /** Send a JSON `{ event, data }` frame to the server. Returns `true` if sent. */
  send(event: string, data?: unknown): boolean;
  /** Send a raw text or binary frame. Returns `true` if sent. */
  sendRaw(data: string | ArrayBufferLike | Blob | ArrayBufferView): boolean;
  /**
   * Reference-counted topic/room subscription. Sends `joinFrame` immediately when online
   * and automatically re-sends on every reconnect; sends `leaveFrame` when last subscriber leaves.
   */
  subscribeTopic(
    key: string,
    joinFrame: FerroWsFrame,
    leaveFrame?: FerroWsFrame,
  ): () => void;
}

interface TopicEntry {
  count: number;
  joinFrame: FerroWsFrame;
  leaveFrame?: FerroWsFrame;
}

const DEFAULT_AUTH_CLOSE_CODES = [4401, 4403];

/** Create a typed, framework-agnostic WebSocket client for `@ferro-js/ws`. */
export function createWsClient<
  TEvents extends Record<string, unknown> = Record<string, unknown>,
>(options: FerroWsOptions): FerroWsClient<TEvents> {
  const ticketParam = options.ticketParam ?? 'ticket';
  const waitForReady = options.waitForReady ?? true;
  const reconnectEnabled = options.reconnect ?? true;
  const reconnectMinMs = Math.max(50, options.reconnectMinMs ?? 1_000);
  const reconnectMaxMs = Math.max(
    reconnectMinMs,
    options.reconnectMaxMs ?? 30_000,
  );
  const authCloseCodes = new Set(
    options.authCloseCodes ?? DEFAULT_AUTH_CLOSE_CODES,
  );
  const hiddenGraceMs = Math.max(0, options.hiddenGraceMs ?? 60_000);
  const presenceEvent =
    options.presenceEvent === undefined ? 'presence' : options.presenceEvent;

  const eventListeners = new Map<string, Set<(data: unknown) => void>>();
  const resyncListeners = new Set<() => void>();
  const statusListeners = new Set<() => void>();
  const topics = new Map<string, TopicEntry>();

  let socket: WebSocket | null = null;
  let ready = false;
  let status: FerroWsStatus = 'offline';
  let wanted = false;
  let refCount = 0;
  let connectedBefore = false;
  let paused = false;
  let authStopped = false;
  let reconnectAttempts = 0;
  let connectSeq = 0;
  let hiddenTimer: ReturnType<typeof setTimeout> | undefined;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let visibilityAttached = false;

  const hasDocument = () =>
    typeof document !== 'undefined' &&
    typeof document.addEventListener === 'function';

  function setStatus(next: FerroWsStatus) {
    if (status === next) return;
    status = next;
    for (const listener of statusListeners) listener();
  }

  function dispatchEvent(event: string, data: unknown) {
    const set = eventListeners.get(event);
    if (!set || set.size === 0) return;
    for (const listener of [...set]) {
      try {
        listener(data);
      } catch (err) {
        if (options.onListenerError) {
          options.onListenerError(event, err);
        } else {
          console.error(`[@ferro-js/ws-client] "${event}" listener failed`, err);
        }
      }
    }
  }

  function dispatchResync() {
    for (const listener of [...resyncListeners]) {
      try {
        listener();
      } catch (err) {
        if (options.onListenerError) {
          options.onListenerError('resync', err);
        } else {
          console.error('[@ferro-js/ws-client] "resync" listener failed', err);
        }
      }
    }
  }

  function sendFrame(client: WebSocket | null, event: string, data?: unknown): boolean {
    if (!client || client.readyState !== 1 /* WebSocket.OPEN */) return false;
    client.send(JSON.stringify({ event, data: data ?? null }));
    return true;
  }

  function reportPresence() {
    if (!presenceEvent || !ready || !hasDocument()) return;
    sendFrame(socket, presenceEvent, {
      visible: document.visibilityState === 'visible',
    });
  }

  function markReady() {
    if (ready) return;
    ready = true;
    reconnectAttempts = 0;
    reportPresence();
    for (const topic of topics.values()) {
      sendFrame(socket, topic.joinFrame.event, topic.joinFrame.data);
    }
    setStatus('online');
    if (connectedBefore) dispatchResync();
    connectedBefore = true;
  }

  function closeSocket() {
    clearTimeout(reconnectTimer);
    reconnectTimer = undefined;
    ready = false;
    if (!socket) return;
    const current = socket;
    socket = null;
    current.onopen = null;
    current.onmessage = null;
    current.onerror = null;
    current.onclose = null;
    if (current.readyState === 0 || current.readyState === 1) {
      current.close(1000, 'Client closed');
    }
  }

  function scheduleReconnect() {
    if (!wanted || !reconnectEnabled || paused || authStopped) return;
    clearTimeout(reconnectTimer);
    const base = Math.min(
      reconnectMaxMs,
      reconnectMinMs * 2 ** reconnectAttempts,
    );
    const jitter = base * (0.5 + Math.random() * 0.5);
    reconnectAttempts += 1;
    setStatus('connecting');
    reconnectTimer = setTimeout(() => {
      void openConnection();
    }, jitter);
  }

  function handleMessage(raw: unknown) {
    if (typeof raw !== 'string') return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    if (
      typeof parsed !== 'object' ||
      parsed === null ||
      !('event' in parsed) ||
      typeof parsed.event !== 'string'
    ) {
      return;
    }
    const eventName = parsed.event;
    const data = 'data' in parsed ? parsed.data : undefined;

    if (waitForReady && eventName === 'ready') {
      markReady();
      dispatchEvent('ready', data);
      return;
    }
    dispatchEvent(eventName, data);
  }

  async function openConnection() {
    const seq = ++connectSeq;
    if (!wanted || paused) return;
    closeSocket();
    setStatus('connecting');

    let targetUrl = typeof options.url === 'function' ? options.url() : options.url;
    if (options.getTicket) {
      try {
        const ticket = await options.getTicket();
        if (seq !== connectSeq || !wanted || paused) return;
        if (ticket === null) {
          authStopped = true;
          setStatus('offline');
          return;
        }
        const sep = targetUrl.includes('?') ? '&' : '?';
        targetUrl = `${targetUrl}${sep}${encodeURIComponent(ticketParam)}=${encodeURIComponent(ticket)}`;
      } catch {
        if (seq !== connectSeq || !wanted || paused) return;
        scheduleReconnect();
        return;
      }
    }

    if (seq !== connectSeq || !wanted || paused) return;
    const WsCtor = options.WebSocket ?? globalThis.WebSocket;
    if (!WsCtor) {
      throw new Error('No WebSocket implementation available');
    }

    const client = new WsCtor(targetUrl);
    socket = client;

    client.onopen = () => {
      if (socket !== client) return;
      if (!waitForReady) markReady();
    };
    client.onmessage = (ev) => {
      if (socket !== client) return;
      handleMessage(ev.data);
    };
    client.onerror = () => {
      // `onclose` always follows and drives status/reconnection.
    };
    client.onclose = (ev) => {
      if (socket !== client) return;
      socket = null;
      ready = false;
      options.onClose?.({ code: ev.code, reason: ev.reason });
      if (authCloseCodes.has(ev.code)) {
        authStopped = true;
        setStatus('offline');
        return;
      }
      if (!wanted || paused) {
        setStatus('offline');
        return;
      }
      scheduleReconnect();
    };
  }

  function onVisibilityChange() {
    if (!wanted || !hasDocument()) return;
    reportPresence();
    clearTimeout(hiddenTimer);
    if (document.visibilityState === 'hidden') {
      if (hiddenGraceMs > 0) {
        hiddenTimer = setTimeout(() => {
          paused = true;
          closeSocket();
          setStatus('offline');
        }, hiddenGraceMs);
      }
    } else if (paused || authStopped || !socket) {
      paused = false;
      authStopped = false;
      reconnectAttempts = 0;
      void openConnection();
    }
  }

  function attachVisibility() {
    if (visibilityAttached || !hasDocument()) return;
    document.addEventListener('visibilitychange', onVisibilityChange);
    visibilityAttached = true;
  }

  function detachVisibility() {
    if (!visibilityAttached || !hasDocument()) return;
    document.removeEventListener('visibilitychange', onVisibilityChange);
    visibilityAttached = false;
  }

  function connect() {
    wanted = true;
    paused = false;
    authStopped = false;
    reconnectAttempts = 0;
    attachVisibility();
    if (!socket) {
      void openConnection();
    }
  }

  function disconnect() {
    wanted = false;
    connectSeq += 1;
    clearTimeout(hiddenTimer);
    hiddenTimer = undefined;
    detachVisibility();
    closeSocket();
    connectedBefore = false;
    paused = false;
    authStopped = false;
    reconnectAttempts = 0;
    setStatus('offline');
  }

  return {
    connect,
    disconnect,
    acquire() {
      refCount += 1;
      if (refCount === 1) connect();
      let released = false;
      return () => {
        if (released) return;
        released = true;
        refCount = Math.max(0, refCount - 1);
        if (refCount === 0) disconnect();
      };
    },
    getStatus: () => status,
    subscribeStatus(listener) {
      statusListeners.add(listener);
      return () => {
        statusListeners.delete(listener);
      };
    },
    on(event, listener) {
      let set = eventListeners.get(event);
      if (!set) {
        set = new Set();
        eventListeners.set(event, set);
      }
      const wrapped = listener as (data: unknown) => void;
      set.add(wrapped);
      return () => {
        set.delete(wrapped);
        if (set.size === 0) eventListeners.delete(event);
      };
    },
    once(event, listener) {
      const off = this.on(event, (data) => {
        off();
        listener(data);
      });
      return off;
    },
    onResync(listener) {
      resyncListeners.add(listener);
      return () => {
        resyncListeners.delete(listener);
      };
    },
    emitLocal(event, data) {
      dispatchEvent(event, data);
    },
    send(event, data) {
      if (!ready) return false;
      return sendFrame(socket, event, data);
    },
    sendRaw(data) {
      if (!socket || socket.readyState !== 1) return false;
      socket.send(data);
      return true;
    },
    subscribeTopic(key, joinFrame, leaveFrame) {
      const existing = topics.get(key);
      if (existing) {
        existing.count += 1;
      } else {
        topics.set(key, { count: 1, joinFrame, leaveFrame });
        if (ready) sendFrame(socket, joinFrame.event, joinFrame.data);
      }
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        const entry = topics.get(key);
        if (!entry) return;
        entry.count -= 1;
        if (entry.count > 0) return;
        topics.delete(key);
        if (ready && entry.leaveFrame) {
          sendFrame(socket, entry.leaveFrame.event, entry.leaveFrame.data);
        }
      };
    },
  };
}
