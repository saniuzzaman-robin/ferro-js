import { useEffect, useRef, useSyncExternalStore } from 'react';
import type { FerroWsClient, FerroWsFrame, FerroWsStatus } from './index.js';

/** Subscribe to a `@ferro-js/ws-client` connection status (`'offline' | 'connecting' | 'online'`). */
export function useFerroWsStatus<
  TEvents extends Record<string, unknown>,
>(client: FerroWsClient<TEvents>): FerroWsStatus {
  return useSyncExternalStore(
    (onStoreChange) => client.subscribeStatus(onStoreChange),
    () => client.getStatus(),
    () => 'offline',
  );
}

/** Acquire a reference-counted connection while the component is mounted (optional `enabled` flag). */
export function useFerroWsConnection<
  TEvents extends Record<string, unknown>,
>(client: FerroWsClient<TEvents>, enabled = true): FerroWsStatus {
  const status = useFerroWsStatus(client);
  useEffect(() => {
    if (!enabled) return;
    return client.acquire();
  }, [client, enabled]);
  return status;
}

/** Subscribe to a typed event with a stable handler ref (no stale closures, no re-subscribe churn). */
export function useFerroWsEvent<
  TEvents extends Record<string, unknown>,
  K extends keyof TEvents & string,
>(
  client: FerroWsClient<TEvents>,
  event: K,
  handler: (data: TEvents[K]) => void,
): void {
  const ref = useRef(handler);
  ref.current = handler;
  useEffect(
    () => client.on(event, (data) => ref.current(data)),
    [client, event],
  );
}

/** Subscribe to a reference-counted topic/room while mounted; auto re-joins on reconnect. */
export function useFerroWsTopic<
  TEvents extends Record<string, unknown>,
>(
  client: FerroWsClient<TEvents>,
  key: string,
  joinFrame: FerroWsFrame,
  leaveFrame?: FerroWsFrame,
  enabled = true,
): void {
  const joinRef = useRef(joinFrame);
  const leaveRef = useRef(leaveFrame);
  joinRef.current = joinFrame;
  leaveRef.current = leaveFrame;

  useEffect(() => {
    if (!enabled) return;
    return client.subscribeTopic(key, joinRef.current, leaveRef.current);
  }, [client, key, enabled]);
}
