mod bus;
mod conn;
mod events;
mod hub;
mod report;
mod tls;
mod util;

use std::collections::HashMap;
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use bus::{spawn_redis_bus, BusConfig, BusEnvelope, BusPayload, BusStats};
use conn::{ConnConfig, Ctx};
use events::{wrap_error_handler, wrap_handler, Events};
use ferro_core::{CodedError, Json};
use hub::{Hub, Outbound, SlowPolicy};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::ThreadSafeCallContext;
use napi_derive::napi;
use report::{ErrorFn, Reporter};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Utf8Bytes;
use util::{
    expected_path, is_valid_close_code, is_valid_protocol_token, truncate_reason, OriginRules,
};
use uuid::Uuid;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_MAX_MESSAGE_BYTES: usize = 1024 * 1024; // 1 MiB
const MIN_MAX_MESSAGE_BYTES: usize = 1024;
const DEFAULT_MAX_CONNECTIONS: usize = 100_000;
const DEFAULT_SEND_QUEUE_SIZE: usize = 256;
const MIN_SEND_QUEUE_SIZE: usize = 8;
const MAX_SEND_QUEUE_SIZE: usize = 16_384;
const DEFAULT_MAX_INFLIGHT: usize = 32;
const MAX_MAX_INFLIGHT: usize = 4096;
const DEFAULT_PING_INTERVAL_MS: u64 = 25_000;
const DEFAULT_PING_TIMEOUT_MS: u64 = 10_000;
const MIN_PING_TIMEOUT_MS: u64 = 500;
const DEFAULT_HANDSHAKE_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_SEND_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_REDIS_CHANNEL: &str = "ferrows:bus";
const BUS_QUEUE: usize = 4096;
/// Pause after a failed `accept` (typically EMFILE) so a persistent error cannot spin a core.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// How long `close()` lets connections finish their close handshake before aborting them.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);
/// How long a rejected (over `maxConnections`) client gets to read the `503` before it is cut off.
const BUSY_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
/// Rejections draining at once; beyond this a rejected socket is dropped without a response.
const MAX_BUSY_DRAINS: usize = 64;
const BUSY_RESPONSE: &[u8] =
    b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

#[derive(Serialize)]
struct EventMsg<'a> {
    event: &'a str,
    data: &'a serde_json::Value,
}

fn encode_event_envelope(event: &str, data: &serde_json::Value) -> Result<Utf8Bytes> {
    let json = serde_json::to_string(&EventMsg { event, data })
        .map_err(|e| Error::from_reason(format!("Failed to serialize WebSocket event: {e}")))?;
    Ok(Utf8Bytes::from(json))
}

/// Validate the code and cut the reason to what a close frame can carry. `None` means "close
/// without a status".
fn close_frame(code: Option<u32>, reason: Option<String>) -> Result<Option<(u16, String)>> {
    let Some(code) = code else {
        return Ok(None);
    };
    if !is_valid_close_code(code) {
        return Err(Error::new(
            Status::InvalidArg,
            format!(
                "Invalid close code {code}: use 1000-1003, 1007-1014 or 3000-4999 (1005, 1006 and 1015 are reserved)"
            ),
        ));
    }
    Ok(Some((
        code as u16,
        truncate_reason(&reason.unwrap_or_default()),
    )))
}

fn clamp_u32(value: Option<u32>, min: usize, max: usize, default: usize) -> usize {
    value.map_or(default, |v| (v as usize).clamp(min, max))
}

#[napi(object)]
pub struct WsTlsOptions {
    /// PEM certificate chain (leaf first).
    pub cert: Either<String, Buffer>,
    /// PEM private key (PKCS#8, PKCS#1 or SEC1).
    pub key: Either<String, Buffer>,
}

fn pem_bytes(value: &Either<String, Buffer>) -> &[u8] {
    match value {
        Either::A(s) => s.as_bytes(),
        Either::B(b) => b.as_ref(),
    }
}

#[napi(object)]
pub struct WsServerOptions {
    /// Interface to bind (default: `127.0.0.1`).
    pub host: Option<String>,
    /// TCP port to bind (`0` chooses an available OS port).
    pub port: u32,
    /// Optional WebSocket endpoint path (e.g. `/v1/ws`). Rejects other paths with 404. A missing
    /// leading slash is added; an empty string means any path.
    pub path: Option<String>,
    /// Allowed `Origin` headers for CSWSH protection; other origins get 403, and so does a
    /// request without an `Origin` header. Entries are compared case-insensitively and may use
    /// `*` for host characters: `https://*.example.com`, `http://localhost:*`. A bare `*` allows
    /// everything, including requests without an origin.
    pub allowed_origins: Option<Vec<String>>,
    /// Sub-protocols the server speaks, in preference order. The first one the client offers in
    /// `Sec-WebSocket-Protocol` is selected and reported as `protocol` on `open`. If none matches,
    /// the connection is still accepted without a protocol.
    pub protocols: Option<Vec<String>>,
    /// Serve `wss://` directly. Without it the server speaks plain `ws://` (terminate TLS in a proxy).
    pub tls: Option<WsTlsOptions>,
    /// Max incoming message/frame size in bytes (default: 1048576 / 1 MiB; minimum 1024).
    pub max_message_bytes: Option<u32>,
    /// Max concurrent connections, including connections still in the handshake (default:
    /// 100000; minimum 1). Further connections get `503`.
    pub max_connections: Option<u32>,
    /// Max queued outbound messages per socket (default: 256; clamped to 8..=16384).
    pub send_queue_size: Option<u32>,
    /// What happens when a socket's outbound queue is full: `close` (default) closes it with
    /// 1013, `drop` drops the message and makes the send return `false`.
    #[napi(ts_type = "'close' | 'drop'")]
    pub slow_consumer: Option<String>,
    /// Max time in milliseconds a single write to a client may take before the connection is
    /// closed as a dead or stalled consumer (default: 10000; minimum 100).
    pub send_timeout_ms: Option<u32>,
    /// Max unhandled `message` events per socket (default: 32; clamped to 1..=4096). A message
    /// counts until the handler returns, or until its promise settles if it returns one. At the
    /// limit the server stops reading from that socket, which pushes back on the client through
    /// TCP.
    pub max_in_flight_messages: Option<u32>,
    /// Max time in milliseconds for the TLS and WebSocket handshakes (default: 10000; minimum 100).
    pub handshake_timeout_ms: Option<u32>,
    /// Heartbeat Ping interval in milliseconds (default: 25000; `0` disables heartbeat).
    pub ping_interval_ms: Option<u32>,
    /// Max time in milliseconds to wait for the peer to send anything after a Ping before the
    /// socket is closed with 1008 (default: 10000; minimum 500).
    pub ping_timeout_ms: Option<u32>,
    /// Optional Redis URL (`redis://` or `rediss://`) to enable cross-instance Pub/Sub scaling.
    /// Delivery is at most once: messages published while an instance is disconnected from Redis,
    /// or that fail to publish, are lost (see `droppedBusMessages()` and `onError`).
    pub redis_url: Option<String>,
    /// Redis Pub/Sub channel name (default: `ferrows:bus`).
    pub redis_channel: Option<String>,
}

#[napi(object)]
pub struct WsClientSnapshot {
    pub id: String,
    pub rooms: Vec<String>,
    pub meta: HashMap<String, serde_json::Value>,
}

/// Port, bound address and listener of a server that is about to start.
struct Bound {
    listener: StdTcpListener,
    port: u32,
    address: String,
}

fn bind(host: &str, port: u32) -> Result<Bound> {
    if port > u32::from(u16::MAX) {
        return Err(Error::from_reason(format!(
            "Invalid port {port}: must be 0..=65535"
        )));
    }
    let bind_addr = format!("{host}:{port}");
    let listener = StdTcpListener::bind(&bind_addr)
        .map_err(|e| Error::from_reason(format!("Failed to bind {bind_addr}: {e}")))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::from_reason(format!("Failed to set non-blocking listener: {e}")))?;
    let local = listener
        .local_addr()
        .map_err(|e| Error::from_reason(format!("Failed to read bound address: {e}")))?;
    Ok(Bound {
        listener,
        port: u32::from(local.port()),
        address: local.to_string(),
    })
}

async fn accept_loop(
    std_listener: StdTcpListener,
    ctx: Arc<Ctx>,
    max_connections: usize,
    mut shutdown: watch::Receiver<bool>,
) {
    let Ok(listener) = TcpListener::from_std(std_listener) else {
        return;
    };
    let slots = Arc::new(Semaphore::new(max_connections));
    let busy_drains = Arc::new(Semaphore::new(MAX_BUSY_DRAINS));
    let mut connections: JoinSet<()> = JoinSet::new();

    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            // Reap finished connections so the set does not grow with every connection served.
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let _ = stream.set_nodelay(true);
                    // The slot is taken here, before any handshake work, and released only when
                    // the connection task ends.
                    let Ok(permit) = slots.clone().try_acquire_owned() else {
                        if let Ok(drain) = busy_drains.clone().try_acquire_owned() {
                            connections.spawn(reject_busy(stream, drain));
                        }
                        continue;
                    };
                    connections.spawn(conn::serve(stream, peer, ctx.clone(), permit, shutdown.clone()));
                }
                Err(e) => {
                    ctx.reporter.report(CodedError::new(
                        "WS_ACCEPT_FAILED",
                        format!("Failed to accept a connection: {e}"),
                    ));
                    tokio::select! {
                        _ = shutdown.changed() => break,
                        _ = tokio::time::sleep(ACCEPT_BACKOFF) => {}
                    }
                }
            },
        }
    }

    // Connections saw the same shutdown signal and are closing; give them a moment, then abort
    // the rest so nothing outlives `close()`.
    let _ = tokio::time::timeout(SHUTDOWN_GRACE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    connections.abort_all();
    while connections.join_next().await.is_some() {}
}

/// Answer a connection that is over `maxConnections` with `503`, then let the client finish.
/// Closing a socket that still has unread request bytes makes the OS reset the connection, and
/// the reset can discard the `503` before the client reads it. So send the response, close our
/// write side, and read what the client already sent until it closes or the timeout passes.
async fn reject_busy(mut stream: TcpStream, _drain: OwnedSemaphorePermit) {
    let _ = tokio::time::timeout(BUSY_DRAIN_TIMEOUT, async {
        if stream.write_all(BUSY_RESPONSE).await.is_err() || stream.shutdown().await.is_err() {
            return;
        }
        let mut sink = [0u8; 1024];
        while matches!(stream.read(&mut sink).await, Ok(n) if n > 0) {}
    })
    .await;
}

/// High-throughput, low-RAM RFC 6455 WebSocket server with rooms, heartbeats,
/// and optional Redis Pub/Sub horizontal scaling powered by Rust + Tokio.
#[napi]
pub struct WsServer {
    port: u32,
    address: String,
    node_id: String,
    hub: Arc<Hub>,
    pub_tx: Option<mpsc::Sender<String>>,
    bus_stats: Arc<BusStats>,
    shutdown_tx: watch::Sender<bool>,
    handles: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for WsServer {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

#[napi]
impl WsServer {
    /// Bind and start the WebSocket server. Throws immediately if the port cannot be bound or an
    /// option is invalid.
    ///
    /// `onError` receives background failures (Redis bus, failed TLS handshakes, accept errors) as
    /// `Error` objects with a `code`; the same error is reported at most once every 5 seconds.
    #[napi(factory, catch_unwind)]
    pub fn start(
        env: Env,
        options: WsServerOptions,
        #[napi(ts_arg_type = "(event: WsEvent) => Promise<unknown> | unknown")]
        on_event: JsFunction,
        #[napi(ts_arg_type = "(error: Error & { code: string }) => void")] on_error: Option<
            JsFunction,
        >,
    ) -> Result<Self> {
        let host = options.host.as_deref().unwrap_or(DEFAULT_HOST);
        let bound = bind(host, options.port)?;

        let tls = options
            .tls
            .as_ref()
            .map(|t| tls::build_acceptor(pem_bytes(&t.cert), pem_bytes(&t.key)))
            .transpose()?;

        if let Some(ref url) = options.redis_url {
            redis::Client::open(url.as_str())
                .map_err(|e| Error::from_reason(format!("Invalid redisUrl: {e}")))?;
        }

        let slow_policy = match options.slow_consumer.as_deref() {
            None | Some("close") => SlowPolicy::Close,
            Some("drop") => SlowPolicy::Drop,
            Some(other) => {
                return Err(Error::from_reason(format!(
                    "Invalid slowConsumer '{other}': use 'close' or 'drop'"
                )))
            }
        };
        let protocols = options.protocols.unwrap_or_default();
        if let Some(bad) = protocols.iter().find(|p| !is_valid_protocol_token(p)) {
            return Err(Error::from_reason(format!(
                "Invalid protocol '{bad}': a Sec-WebSocket-Protocol token may only contain letters, digits and !#$%&'*+-.^_`|~"
            )));
        }

        let on_event: JsFunction = wrap_handler(&env, on_event)?;
        let events =
            Events::new(on_event.create_threadsafe_function(0, |ctx| Ok(vec![ctx.value]))?);
        let on_error: Option<ErrorFn> = on_error
            .map(|f| -> Result<ErrorFn> {
                wrap_error_handler(&env, f)?.create_threadsafe_function(
                    0,
                    |ctx: ThreadSafeCallContext<CodedError>| {
                        Ok(vec![ctx.value.to_js_object(&ctx.env)?.into_unknown()])
                    },
                )
            })
            .transpose()?;
        let reporter = Arc::new(Reporter::new(on_error));

        let max_message_bytes = clamp_u32(
            options.max_message_bytes,
            MIN_MAX_MESSAGE_BYTES,
            u32::MAX as usize,
            DEFAULT_MAX_MESSAGE_BYTES,
        );
        let max_connections = clamp_u32(
            options.max_connections,
            1,
            u32::MAX as usize,
            DEFAULT_MAX_CONNECTIONS,
        );
        let ping_interval_ms = options
            .ping_interval_ms
            .map_or(DEFAULT_PING_INTERVAL_MS, u64::from);
        let ping_timeout_ms = options
            .ping_timeout_ms
            .map_or(DEFAULT_PING_TIMEOUT_MS, |v| {
                u64::from(v).max(MIN_PING_TIMEOUT_MS)
            });

        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(max_message_bytes);
        ws_config.max_frame_size = Some(max_message_bytes);

        let hub = Arc::new(Hub::new());
        let ctx = Arc::new(Ctx {
            cfg: ConnConfig {
                path: expected_path(options.path.as_deref()),
                origins: options.allowed_origins.map(OriginRules::new),
                protocols,
                ws: ws_config,
                handshake_timeout: Duration::from_millis(clamp_u32(
                    options.handshake_timeout_ms,
                    100,
                    u32::MAX as usize,
                    DEFAULT_HANDSHAKE_TIMEOUT_MS as usize,
                ) as u64),
                send_timeout: Duration::from_millis(clamp_u32(
                    options.send_timeout_ms,
                    100,
                    u32::MAX as usize,
                    DEFAULT_SEND_TIMEOUT_MS as usize,
                ) as u64),
                send_queue_size: clamp_u32(
                    options.send_queue_size,
                    MIN_SEND_QUEUE_SIZE,
                    MAX_SEND_QUEUE_SIZE,
                    DEFAULT_SEND_QUEUE_SIZE,
                ),
                slow_policy,
                max_inflight: clamp_u32(
                    options.max_in_flight_messages,
                    1,
                    MAX_MAX_INFLIGHT,
                    DEFAULT_MAX_INFLIGHT,
                ),
                ping_interval: (ping_interval_ms > 0)
                    .then(|| Duration::from_millis(ping_interval_ms)),
                ping_timeout: Duration::from_millis(ping_timeout_ms),
            },
            hub: hub.clone(),
            events,
            reporter: reporter.clone(),
            tls,
        });

        let node_id = Uuid::new_v4().to_string();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let bus_stats = Arc::new(BusStats::default());

        let mut handles = Vec::new();
        let pub_tx = options.redis_url.map(|url| {
            let (tx, rx) = mpsc::channel::<String>(BUS_QUEUE);
            handles.extend(spawn_redis_bus(
                BusConfig {
                    url,
                    channel: options
                        .redis_channel
                        .unwrap_or_else(|| DEFAULT_REDIS_CHANNEL.to_owned()),
                    node_id: node_id.clone(),
                },
                hub.clone(),
                rx,
                shutdown_rx.clone(),
                bus_stats.clone(),
                reporter,
            ));
            tx
        });

        handles.push(napi::bindgen_prelude::spawn(accept_loop(
            bound.listener,
            ctx,
            max_connections,
            shutdown_rx,
        )));

        Ok(Self {
            port: bound.port,
            address: bound.address,
            node_id,
            hub,
            pub_tx,
            bus_stats,
            shutdown_tx,
            handles: Mutex::new(handles),
        })
    }

    /// Publish to the other instances. The payload is only built when the Redis bus is on.
    fn publish_bus(&self, payload: impl FnOnce() -> BusPayload) {
        let Some(tx) = &self.pub_tx else {
            return;
        };
        let envelope = BusEnvelope {
            origin: self.node_id.clone(),
            payload: payload(),
        };
        let queued = serde_json::to_string(&envelope)
            .ok()
            .is_some_and(|json| tx.try_send(json).is_ok());
        if !queued {
            self.bus_stats.drop_one();
        }
    }

    /// Deliver to a socket on this instance, or hand the message to the other instances when the
    /// id is not local and the Redis bus is on.
    fn send_text_or_forward(&self, socket_id: String, text: Utf8Bytes) -> bool {
        if self.hub.send_cmd(&socket_id, Outbound::Text(text.clone())) {
            return true;
        }
        if !self.hub.has_socket(&socket_id) {
            self.publish_bus(|| BusPayload::SocketText {
                socket_id,
                text: text.to_string(),
            });
        }
        false
    }

    /// Actual TCP port the server is listening on (useful when `port: 0` was passed).
    #[napi(getter)]
    pub fn port(&self) -> u32 {
        self.port
    }

    /// Bound socket address (`host:port`).
    #[napi(getter)]
    pub fn address(&self) -> String {
        self.address.clone()
    }

    /// Sockets connected to this instance (completed handshakes only).
    #[napi(catch_unwind)]
    pub fn connection_count(&self) -> u32 {
        self.hub.connection_count() as u32
    }

    #[napi(catch_unwind)]
    pub fn room_count(&self) -> u32 {
        self.hub.room_count() as u32
    }

    /// Messages for other instances that were not published to Redis (bus queue full, or Redis
    /// unreachable after one reconnect). Always `0` without `redisUrl`.
    #[napi(catch_unwind)]
    pub fn dropped_bus_messages(&self) -> f64 {
        self.bus_stats.dropped.load(Ordering::Relaxed) as f64
    }

    #[napi(catch_unwind)]
    pub fn join(&self, socket_id: String, room: String) -> bool {
        self.hub.join(&socket_id, room)
    }

    #[napi(catch_unwind)]
    pub fn leave(&self, socket_id: String, room: String) -> bool {
        self.hub.leave(&socket_id, &room)
    }

    #[napi(catch_unwind)]
    pub fn get_rooms(&self, socket_id: String) -> Vec<String> {
        self.hub.get_rooms(&socket_id)
    }

    #[napi(catch_unwind)]
    pub fn get_room_members(&self, room: String) -> Vec<String> {
        self.hub.get_room_members(&room)
    }

    #[napi(catch_unwind)]
    pub fn set_meta(
        &self,
        socket_id: String,
        key: String,
        #[napi(ts_arg_type = "any")] value: Json,
    ) -> bool {
        self.hub.set_meta(&socket_id, key, value.0)
    }

    #[napi(catch_unwind)]
    pub fn get_meta(&self, socket_id: String, key: String) -> Option<Json> {
        self.hub.get_meta(&socket_id, &key).map(Json)
    }

    /// Return all locally connected sockets currently in `room` along with their rooms & metadata.
    #[napi(catch_unwind)]
    pub fn get_room_clients(&self, room: String) -> Vec<WsClientSnapshot> {
        self.hub
            .get_room_clients(&room)
            .into_iter()
            .map(|c| WsClientSnapshot {
                id: c.id,
                rooms: c.rooms,
                meta: c.meta,
            })
            .collect()
    }

    /// Send a JSON `{ event, data }` message to a single socket. Returns `true` when it was queued
    /// on this instance. With `redisUrl`, an id that is not connected here is forwarded to the
    /// other instances (fire and forget) and `false` is returned.
    #[napi(catch_unwind)]
    pub fn send(
        &self,
        socket_id: String,
        event: String,
        #[napi(ts_arg_type = "any")] data: Json,
    ) -> Result<bool> {
        let encoded = encode_event_envelope(&event, &data.0)?;
        Ok(self.send_text_or_forward(socket_id, encoded))
    }

    /// Send a raw UTF-8 text frame to a single socket (forwarded to other instances like `send`).
    #[napi(catch_unwind)]
    pub fn send_text(&self, socket_id: String, text: String) -> bool {
        self.send_text_or_forward(socket_id, Utf8Bytes::from(text))
    }

    /// Send a raw binary frame to a single socket on this instance (binary frames are not
    /// forwarded through Redis).
    #[napi(catch_unwind)]
    pub fn send_binary(&self, socket_id: String, data: Buffer) -> bool {
        self.hub.send_cmd(
            &socket_id,
            Outbound::Binary(bytes::Bytes::copy_from_slice(data.as_ref())),
        )
    }

    /// Emit a JSON `{ event, data }` message to all sockets in `room`, and to the other instances
    /// when `redisUrl` is set. The returned count only includes sockets on this instance.
    #[napi(catch_unwind)]
    pub fn emit_to_room(
        &self,
        room: String,
        event: String,
        #[napi(ts_arg_type = "any")] data: Json,
    ) -> Result<u32> {
        let encoded = encode_event_envelope(&event, &data.0)?;
        let count = self
            .hub
            .send_to_room(&room, Outbound::Text(encoded.clone()));
        self.publish_bus(|| BusPayload::RoomText {
            room,
            text: encoded.to_string(),
        });
        Ok(count)
    }

    /// Send a raw UTF-8 text frame to all sockets in `room`, and to the other instances when
    /// `redisUrl` is set. The returned count only includes sockets on this instance.
    #[napi(catch_unwind)]
    pub fn send_text_to_room(&self, room: String, text: String) -> u32 {
        let count = self
            .hub
            .send_to_room(&room, Outbound::Text(Utf8Bytes::from(text.clone())));
        self.publish_bus(|| BusPayload::RoomText { room, text });
        count
    }

    /// Broadcast a JSON `{ event, data }` message to all connected sockets (optionally excluding
    /// one socket), and to the other instances when `redisUrl` is set. The returned count only
    /// includes sockets on this instance.
    #[napi(catch_unwind)]
    pub fn broadcast(
        &self,
        event: String,
        #[napi(ts_arg_type = "any")] data: Json,
        except_socket_id: Option<String>,
    ) -> Result<u32> {
        let encoded = encode_event_envelope(&event, &data.0)?;
        let count = self
            .hub
            .broadcast_cmd(Outbound::Text(encoded.clone()), except_socket_id.as_deref());
        self.publish_bus(|| BusPayload::BroadcastText {
            text: encoded.to_string(),
        });
        Ok(count)
    }

    /// Broadcast a raw UTF-8 text frame to all connected sockets (see `broadcast` for the count).
    #[napi(catch_unwind)]
    pub fn broadcast_text(&self, text: String, except_socket_id: Option<String>) -> u32 {
        let count = self.hub.broadcast_cmd(
            Outbound::Text(Utf8Bytes::from(text.clone())),
            except_socket_id.as_deref(),
        );
        self.publish_bus(|| BusPayload::BroadcastText { text });
        count
    }

    /// Close a single socket after the messages already queued for it. `code` must be 1000-1003,
    /// 1007-1014 or 3000-4999 (otherwise this throws); `reason` is cut to 123 bytes. Returns `true`
    /// when the socket is connected to this instance. With `redisUrl`, an id that is not local is
    /// forwarded to the other instances (fire and forget).
    #[napi(catch_unwind)]
    pub fn disconnect(
        &self,
        socket_id: String,
        code: Option<u32>,
        reason: Option<String>,
    ) -> Result<bool> {
        let close = close_frame(code, reason)?;
        if self.hub.has_socket(&socket_id) {
            self.hub.send_cmd(&socket_id, Outbound::Close(close));
            return Ok(true);
        }
        self.publish_bus(|| BusPayload::DisconnectSocket {
            socket_id,
            code: close.as_ref().map(|c| c.0),
            reason: close.map(|c| c.1),
        });
        Ok(false)
    }

    /// Close all sockets in `room` (optionally excluding `exceptRoom`), on every instance when
    /// `redisUrl` is set. Codes are validated as in `disconnect`. The returned count only
    /// includes sockets on this instance.
    #[napi(catch_unwind)]
    pub fn disconnect_room(
        &self,
        room: String,
        except_room: Option<String>,
        code: Option<u32>,
        reason: Option<String>,
    ) -> Result<u32> {
        let close = close_frame(code, reason)?;
        let count = self
            .hub
            .disconnect_room(&room, except_room.as_deref(), close.clone());
        self.publish_bus(|| BusPayload::DisconnectRoom {
            room,
            except_room,
            code: close.as_ref().map(|c| c.0),
            reason: close.map(|c| c.1),
        });
        Ok(count)
    }

    /// Close all connections (1001), stop accepting new ones and shut down the Redis bus. Waits up
    /// to 3 seconds for the close handshakes, then drops whatever is left.
    #[napi(catch_unwind)]
    pub async fn close(&self) -> Result<()> {
        let _ = self.shutdown_tx.send(true);
        let handles = {
            let mut guard = self.handles.lock().await;
            std::mem::take(&mut *guard)
        };
        for h in handles {
            let _ = h.await;
        }
        Ok(())
    }
}
