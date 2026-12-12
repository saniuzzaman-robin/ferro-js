use std::collections::{HashMap, HashSet};
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch, Mutex, Notify};
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};
use uuid::Uuid;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_MAX_MESSAGE_BYTES: usize = 1024 * 1024; // 1 MiB
const DEFAULT_MAX_CONNECTIONS: usize = 100_000;
const DEFAULT_SEND_QUEUE_SIZE: usize = 256;
const DEFAULT_PING_INTERVAL_MS: u64 = 25_000;
const DEFAULT_PING_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_REDIS_CHANNEL: &str = "ferrows:bus";

#[derive(Clone)]
enum OutboundCmd {
    Text(Utf8Bytes),
    Binary(Bytes),
    Close(Option<(u16, String)>),
}

struct ClientEntry {
    tx: mpsc::Sender<OutboundCmd>,
    rooms: HashSet<String>,
    meta: HashMap<String, serde_json::Value>,
}

#[derive(Default)]
struct HubInner {
    sockets: HashMap<String, ClientEntry>,
    rooms: HashMap<String, HashSet<String>>,
}

struct Hub {
    inner: RwLock<HubInner>,
}

impl Hub {
    fn new() -> Self {
        Self {
            inner: RwLock::new(HubInner::default()),
        }
    }

    fn connection_count(&self) -> usize {
        self.inner.read().sockets.len()
    }

    fn room_count(&self) -> usize {
        self.inner.read().rooms.len()
    }

    fn register(&self, socket_id: String, tx: mpsc::Sender<OutboundCmd>) {
        let mut inner = self.inner.write();
        inner.sockets.insert(
            socket_id,
            ClientEntry {
                tx,
                rooms: HashSet::new(),
                meta: HashMap::new(),
            },
        );
    }

    fn unregister(&self, socket_id: &str) {
        let mut inner = self.inner.write();
        if let Some(entry) = inner.sockets.remove(socket_id) {
            for room in entry.rooms {
                if let Some(members) = inner.rooms.get_mut(&room) {
                    members.remove(socket_id);
                    if members.is_empty() {
                        inner.rooms.remove(&room);
                    }
                }
            }
        }
    }

    fn join(&self, socket_id: &str, room: String) -> bool {
        let mut inner = self.inner.write();
        let Some(entry) = inner.sockets.get_mut(socket_id) else {
            return false;
        };
        entry.rooms.insert(room.clone());
        inner
            .rooms
            .entry(room)
            .or_default()
            .insert(socket_id.to_owned());
        true
    }

    fn leave(&self, socket_id: &str, room: &str) -> bool {
        let mut inner = self.inner.write();
        let Some(entry) = inner.sockets.get_mut(socket_id) else {
            return false;
        };
        let existed = entry.rooms.remove(room);
        if let Some(members) = inner.rooms.get_mut(room) {
            members.remove(socket_id);
            if members.is_empty() {
                inner.rooms.remove(room);
            }
        }
        existed
    }

    fn get_rooms(&self, socket_id: &str) -> Vec<String> {
        let inner = self.inner.read();
        inner
            .sockets
            .get(socket_id)
            .map(|e| e.rooms.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn get_room_members(&self, room: &str) -> Vec<String> {
        let inner = self.inner.read();
        inner
            .rooms
            .get(room)
            .map(|m| m.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn set_meta(&self, socket_id: &str, key: String, value: serde_json::Value) -> bool {
        let mut inner = self.inner.write();
        let Some(entry) = inner.sockets.get_mut(socket_id) else {
            return false;
        };
        entry.meta.insert(key, value);
        true
    }

    fn get_meta(&self, socket_id: &str, key: &str) -> Option<serde_json::Value> {
        let inner = self.inner.read();
        inner
            .sockets
            .get(socket_id)
            .and_then(|e| e.meta.get(key).cloned())
    }

    fn get_room_clients(&self, room: &str) -> Vec<WsClientSnapshot> {
        let inner = self.inner.read();
        let Some(members) = inner.rooms.get(room) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(members.len());
        for id in members {
            if let Some(entry) = inner.sockets.get(id) {
                out.push(WsClientSnapshot {
                    id: id.clone(),
                    rooms: entry.rooms.iter().cloned().collect(),
                    meta: entry.meta.clone(),
                });
            }
        }
        out
    }

    fn send_cmd(&self, socket_id: &str, cmd: OutboundCmd) -> bool {
        let tx = {
            let inner = self.inner.read();
            inner.sockets.get(socket_id).map(|e| e.tx.clone())
        };
        match tx {
            Some(tx) => tx.try_send(cmd).is_ok(),
            None => false,
        }
    }

    fn send_to_room(&self, room: &str, cmd: OutboundCmd) -> u32 {
        let senders: Vec<mpsc::Sender<OutboundCmd>> = {
            let inner = self.inner.read();
            let Some(members) = inner.rooms.get(room) else {
                return 0;
            };
            members
                .iter()
                .filter_map(|id| inner.sockets.get(id).map(|e| e.tx.clone()))
                .collect()
        };
        let mut delivered = 0u32;
        for tx in senders {
            if tx.try_send(cmd.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    fn broadcast_cmd(&self, cmd: OutboundCmd, except_socket_id: Option<&str>) -> u32 {
        let senders: Vec<mpsc::Sender<OutboundCmd>> = {
            let inner = self.inner.read();
            inner
                .sockets
                .iter()
                .filter(|(id, _)| except_socket_id.is_none_or(|ex| id.as_str() != ex))
                .map(|(_, e)| e.tx.clone())
                .collect()
        };
        let mut delivered = 0u32;
        for tx in senders {
            if tx.try_send(cmd.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    fn disconnect_room(
        &self,
        room: &str,
        except_room: Option<&str>,
        close: Option<(u16, String)>,
    ) -> u32 {
        let senders: Vec<mpsc::Sender<OutboundCmd>> = {
            let inner = self.inner.read();
            let Some(members) = inner.rooms.get(room) else {
                return 0;
            };
            let excluded = except_room.and_then(|r| inner.rooms.get(r));
            members
                .iter()
                .filter(|id| excluded.is_none_or(|ex| !ex.contains(*id)))
                .filter_map(|id| inner.sockets.get(id).map(|e| e.tx.clone()))
                .collect()
        };
        let mut count = 0u32;
        let cmd = OutboundCmd::Close(close);
        for tx in senders {
            if tx.try_send(cmd.clone()).is_ok() {
                count += 1;
            }
        }
        count
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum BusPayload {
    RoomText {
        room: String,
        text: String,
    },
    BroadcastText {
        text: String,
    },
    DisconnectRoom {
        room: String,
        except_room: Option<String>,
        code: Option<u16>,
        reason: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct BusEnvelope {
    origin: String,
    payload: BusPayload,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(query: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = query else {
        return map;
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        };
        map.insert(k, v);
    }
    map
}

fn normalize_path(path: &str) -> &str {
    if path == "/" {
        "/"
    } else {
        path.trim_end_matches('/')
    }
}

fn encode_event_envelope(event: &str, data: &serde_json::Value) -> Result<Utf8Bytes> {
    #[derive(Serialize)]
    struct EventMsg<'a> {
        event: &'a str,
        data: &'a serde_json::Value,
    }
    let json = serde_json::to_string(&EventMsg { event, data })
        .map_err(|e| Error::from_reason(format!("Failed to serialize WebSocket event: {e}")))?;
    Ok(Utf8Bytes::from(json))
}

#[napi(object)]
pub struct WsServerOptions {
    /// Interface to bind (default: `127.0.0.1`).
    pub host: Option<String>,
    /// TCP port to bind (`0` chooses an available OS port).
    pub port: u32,
    /// Optional WebSocket endpoint path (e.g. `/v1/ws`). Rejects other paths with 404.
    pub path: Option<String>,
    /// Optional allowed `Origin` headers for CSWSH protection. Rejects unmatched origins with 403.
    pub allowed_origins: Option<Vec<String>>,
    /// Max incoming message/frame size in bytes (default: 1048576 / 1 MiB).
    pub max_message_bytes: Option<u32>,
    /// Max concurrent connections (default: 100000).
    pub max_connections: Option<u32>,
    /// Max queued outbound messages per socket before dropping (default: 256).
    pub send_queue_size: Option<u32>,
    /// Heartbeat Ping interval in milliseconds (default: 25000; `0` disables heartbeat).
    pub ping_interval_ms: Option<u32>,
    /// Max time in milliseconds to wait for Pong after Ping before closing dead socket (default: 10000).
    pub ping_timeout_ms: Option<u32>,
    /// Optional Redis URL (`redis://` or `rediss://`) to enable cross-instance Pub/Sub scaling.
    pub redis_url: Option<String>,
    /// Redis Pub/Sub channel name (default: `ferrows:bus`).
    pub redis_channel: Option<String>,
}

#[napi(object)]
pub struct WsEvent {
    /// One of: `open`, `message`, `close`.
    pub kind: String,
    pub socket_id: String,
    /// Present on `open`.
    pub path: Option<String>,
    /// Present on `open`.
    pub query: Option<HashMap<String, String>>,
    /// Lowercased HTTP handshake headers; present on `open`.
    pub headers: Option<HashMap<String, String>>,
    /// Present on text `message`.
    pub text: Option<String>,
    /// Present on binary `message`.
    pub binary: Option<Buffer>,
    /// Close status code; present on `close` when provided by peer.
    pub code: Option<u32>,
    /// Close reason; present on `close` when provided by peer.
    pub reason: Option<String>,
}

#[napi(object)]
pub struct WsClientSnapshot {
    pub id: String,
    pub rooms: Vec<String>,
    pub meta: HashMap<String, serde_json::Value>,
}

fn spawn_redis_bus(
    redis_url: String,
    channel: String,
    node_id: String,
    hub: Arc<Hub>,
    mut pub_rx: mpsc::Receiver<String>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    // 1. Publisher task (auto-reconnects on disconnect)
    let pub_url = redis_url.clone();
    let pub_chan = channel.clone();
    let mut pub_shutdown = shutdown_rx.clone();
    let pub_handle = napi::bindgen_prelude::spawn(async move {
        let Ok(client) = redis::Client::open(pub_url) else {
            return;
        };
        let mut conn_opt: Option<redis::aio::MultiplexedConnection> = None;

        loop {
            let msg = tokio::select! {
                _ = pub_shutdown.changed() => break,
                m = pub_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                }
            };

            if conn_opt.is_none() {
                conn_opt = client.get_multiplexed_async_connection().await.ok();
            }
            if let Some(conn) = conn_opt.as_mut() {
                let res: std::result::Result<i64, _> = redis::cmd("PUBLISH")
                    .arg(&pub_chan)
                    .arg(&msg)
                    .query_async(conn)
                    .await;
                if res.is_err() {
                    conn_opt = None;
                }
            }
        }
    });

    // 2. Subscriber task (auto-reconnects with backoff)
    let sub_handle = napi::bindgen_prelude::spawn(async move {
        let Ok(client) = redis::Client::open(redis_url) else {
            return;
        };
        let mut backoff_ms = 250u64;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            let pubsub_res = tokio::select! {
                _ = shutdown_rx.changed() => break,
                r = client.get_async_pubsub() => r,
            };

            let Ok(mut pubsub) = pubsub_res else {
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                }
                backoff_ms = (backoff_ms * 2).min(5_000);
                continue;
            };

            if pubsub.subscribe(&channel).await.is_err() {
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                }
                backoff_ms = (backoff_ms * 2).min(5_000);
                continue;
            }

            backoff_ms = 250;
            let mut stream = pubsub.on_message();

            loop {
                let next_msg = tokio::select! {
                    _ = shutdown_rx.changed() => return,
                    m = stream.next() => m,
                };
                let Some(msg) = next_msg else {
                    break;
                };
                let Ok(raw) = msg.get_payload::<String>() else {
                    continue;
                };
                let Ok(env) = serde_json::from_str::<BusEnvelope>(&raw) else {
                    continue;
                };
                if env.origin == node_id {
                    continue;
                }
                match env.payload {
                    BusPayload::RoomText { room, text } => {
                        hub.send_to_room(&room, OutboundCmd::Text(Utf8Bytes::from(text)));
                    }
                    BusPayload::BroadcastText { text } => {
                        hub.broadcast_cmd(OutboundCmd::Text(Utf8Bytes::from(text)), None);
                    }
                    BusPayload::DisconnectRoom {
                        room,
                        except_room,
                        code,
                        reason,
                    } => {
                        let close = code.map(|c| (c, reason.unwrap_or_default()));
                        hub.disconnect_room(&room, except_room.as_deref(), close);
                    }
                }
            }
        }
    });

    vec![pub_handle, sub_handle]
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
    shutdown_tx: watch::Sender<bool>,
    handles: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    active_tasks: Arc<AtomicUsize>,
    all_closed: Arc<Notify>,
}

impl Drop for WsServer {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

#[napi]
impl WsServer {
    /// Bind and start the WebSocket server. Throws immediately if the port cannot be bound.
    #[napi(factory, catch_unwind)]
    pub fn start(
        env: Env,
        options: WsServerOptions,
        #[napi(ts_arg_type = "(event: WsEvent) => Promise<unknown> | unknown")]
        on_event: JsFunction,
    ) -> Result<Self> {
        if options.port > u16::MAX as u32 {
            return Err(Error::from_reason(format!(
                "Invalid port {}: must be 0..=65535",
                options.port
            )));
        }

        let host = options.host.as_deref().unwrap_or(DEFAULT_HOST);
        let bind_addr = format!("{host}:{}", options.port);
        let std_listener = StdTcpListener::bind(&bind_addr)
            .map_err(|e| Error::from_reason(format!("Failed to bind {bind_addr}: {e}")))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| Error::from_reason(format!("Failed to set non-blocking listener: {e}")))?;
        let local_addr = std_listener
            .local_addr()
            .map_err(|e| Error::from_reason(format!("Failed to read bound address: {e}")))?;
        let bound_port = u32::from(local_addr.port());
        let address = local_addr.to_string();

        // Validate Redis URL eagerly before spawning if provided.
        if let Some(ref url) = options.redis_url {
            redis::Client::open(url.as_str())
                .map_err(|e| Error::from_reason(format!("Invalid redisUrl: {e}")))?;
        }

        // Wrap user handler so synchronous throws & async rejections never crash Node
        // while preserving exact FIFO delivery order for synchronous handlers.
        let wrapper_factory: JsFunction = env
            .run_script(
                "((fn) => (ev) => { try { const r = fn(ev); if (r && typeof r.then === 'function') { r.then(undefined, (err) => console.error('[ferro-js/ws] Unhandled handler error:', err)); } } catch (err) { console.error('[ferro-js/ws] Unhandled handler error:', err); } })",
            )
            .map_err(|e| Error::from_reason(format!("Failed to wrap event handler: {e}")))?;
        let wrapped: JsFunction = wrapper_factory.call(None, &[on_event])?.try_into()?;

        let tsfn: ThreadsafeFunction<WsEvent, ErrorStrategy::Fatal> =
            wrapped.create_threadsafe_function(0, |ctx| Ok(vec![ctx.value]))?;
        let tsfn = Arc::new(tsfn);

        let expected_path = options
            .path
            .as_deref()
            .map(|p| normalize_path(p).to_owned());
        let allowed_origins: Option<Arc<HashSet<String>>> = options
            .allowed_origins
            .map(|list| Arc::new(list.into_iter().collect()));
        let max_message_bytes = options
            .max_message_bytes
            .map(|v| (v as usize).max(1024))
            .unwrap_or(DEFAULT_MAX_MESSAGE_BYTES);
        let max_connections = options
            .max_connections
            .map(|v| (v as usize).max(1))
            .unwrap_or(DEFAULT_MAX_CONNECTIONS);
        let send_queue_size = options
            .send_queue_size
            .map(|v| (v as usize).clamp(8, 16_384))
            .unwrap_or(DEFAULT_SEND_QUEUE_SIZE);
        let ping_interval_ms = options
            .ping_interval_ms
            .map(u64::from)
            .unwrap_or(DEFAULT_PING_INTERVAL_MS);
        let ping_timeout_ms = options
            .ping_timeout_ms
            .map(|v| u64::from(v.max(500)))
            .unwrap_or(DEFAULT_PING_TIMEOUT_MS);

        let hub = Arc::new(Hub::new());
        let node_id = Uuid::new_v4().to_string();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let mut handles = Vec::new();
        let pub_tx = if let Some(redis_url) = options.redis_url {
            let (tx, rx) = mpsc::channel::<String>(4096);
            let channel = options
                .redis_channel
                .unwrap_or_else(|| DEFAULT_REDIS_CHANNEL.to_owned());
            let bus_handles = spawn_redis_bus(
                redis_url,
                channel,
                node_id.clone(),
                hub.clone(),
                rx,
                shutdown_rx.clone(),
            );
            handles.extend(bus_handles);
            Some(tx)
        } else {
            None
        };

        let accept_hub = hub.clone();
        let mut accept_shutdown = shutdown_rx.clone();
        let accept_tsfn = tsfn.clone();
        let active_tasks = Arc::new(AtomicUsize::new(0));
        let all_closed = Arc::new(Notify::new());
        let accept_active = active_tasks.clone();
        let accept_closed = all_closed.clone();

        let accept_handle = napi::bindgen_prelude::spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };

            let mut ws_config = WebSocketConfig::default();
            ws_config.max_message_size = Some(max_message_bytes);
            ws_config.max_frame_size = Some(max_message_bytes);

            loop {
                let accepted = tokio::select! {
                    _ = accept_shutdown.changed() => break,
                    res = listener.accept() => res,
                };

                let Ok((stream, _peer)) = accepted else {
                    continue;
                };
                let _ = stream.set_nodelay(true);

                let conn_hub = accept_hub.clone();
                let conn_tsfn = accept_tsfn.clone();
                let mut conn_shutdown = accept_shutdown.clone();
                let conn_expected_path = expected_path.clone();
                let conn_allowed_origins = allowed_origins.clone();
                let conn_active = accept_active.clone();
                let conn_closed = accept_closed.clone();
                conn_active.fetch_add(1, Ordering::AcqRel);

                tokio::spawn(async move {
                    struct TaskGuard {
                        active: Arc<AtomicUsize>,
                        notify: Arc<Notify>,
                    }
                    impl Drop for TaskGuard {
                        fn drop(&mut self) {
                            if self.active.fetch_sub(1, Ordering::AcqRel) == 1 {
                                self.notify.notify_waiters();
                            }
                        }
                    }
                    let _task_guard = TaskGuard {
                        active: conn_active,
                        notify: conn_closed,
                    };
                    let mut captured_path = String::new();
                    let mut captured_query = HashMap::new();
                    let mut captured_headers = HashMap::new();

                    let handshake_res = accept_hdr_async_with_config(
                        stream,
                        |req: &Request,
                         resp: Response|
                         -> std::result::Result<Response, ErrorResponse> {
                            if conn_hub.connection_count() >= max_connections {
                                let err = tokio_tungstenite::tungstenite::http::Response::builder()
                                    .status(503)
                                    .body(Some("Server at max connections".to_owned()))
                                    .unwrap();
                                return Err(err);
                            }

                            let req_path = req.uri().path();
                            if let Some(ref expected) = conn_expected_path {
                                if normalize_path(req_path) != expected.as_str() {
                                    let err =
                                        tokio_tungstenite::tungstenite::http::Response::builder()
                                            .status(404)
                                            .body(Some("Not Found".to_owned()))
                                            .unwrap();
                                    return Err(err);
                                }
                            }

                            if let Some(ref origins) = conn_allowed_origins {
                                let origin_ok = req
                                    .headers()
                                    .get("origin")
                                    .and_then(|v| v.to_str().ok())
                                    .is_some_and(|o| origins.contains(o));
                                if !origin_ok {
                                    let err =
                                        tokio_tungstenite::tungstenite::http::Response::builder()
                                            .status(403)
                                            .body(Some("Origin not allowed".to_owned()))
                                            .unwrap();
                                    return Err(err);
                                }
                            }

                            captured_path = req_path.to_owned();
                            captured_query = parse_query(req.uri().query());
                            for (name, val) in req.headers() {
                                if let Ok(v) = val.to_str() {
                                    captured_headers.insert(name.as_str().to_owned(), v.to_owned());
                                }
                            }
                            Ok(resp)
                        },
                        Some(ws_config),
                    )
                    .await;

                    let Ok(ws_stream) = handshake_res else {
                        return;
                    };

                    let socket_id = Uuid::new_v4().to_string();
                    let (tx, mut rx) = mpsc::channel::<OutboundCmd>(send_queue_size);
                    conn_hub.register(socket_id.clone(), tx);

                    let _ = conn_tsfn.call(
                        WsEvent {
                            kind: "open".to_owned(),
                            socket_id: socket_id.clone(),
                            path: Some(captured_path),
                            query: Some(captured_query),
                            headers: Some(captured_headers),
                            text: None,
                            binary: None,
                            code: None,
                            reason: None,
                        },
                        ThreadsafeFunctionCallMode::NonBlocking,
                    );

                    let (mut sink, mut stream) = ws_stream.split();
                    let mut close_code: Option<u32> = None;
                    let mut close_reason: Option<String> = None;

                    let heartbeat_enabled = ping_interval_ms > 0;
                    let mut ping_ticker =
                        tokio::time::interval(Duration::from_millis(if heartbeat_enabled {
                            ping_interval_ms
                        } else {
                            3_600_000
                        }));
                    ping_ticker.tick().await; // skip immediate tick
                    let mut last_activity = Instant::now();
                    let max_idle = Duration::from_millis(ping_interval_ms + ping_timeout_ms);

                    loop {
                        tokio::select! {
                            _ = conn_shutdown.changed() => {
                                let _ = sink.send(Message::Close(Some(CloseFrame {
                                    code: CloseCode::Away,
                                    reason: Utf8Bytes::from_static("Server shutting down"),
                                }))).await;
                                close_code = Some(1001);
                                close_reason = Some("Server shutting down".to_owned());
                                break;
                            }
                            _ = ping_ticker.tick(), if heartbeat_enabled => {
                                if last_activity.elapsed() > max_idle {
                                    let _ = sink.send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Policy,
                                        reason: Utf8Bytes::from_static("Ping timeout"),
                                    }))).await;
                                    close_code = Some(1008);
                                    close_reason = Some("Ping timeout".to_owned());
                                    break;
                                }
                                if sink.send(Message::Ping(Bytes::new())).await.is_err() {
                                    break;
                                }
                            }
                            cmd = rx.recv() => {
                                match cmd {
                                    Some(OutboundCmd::Text(t)) => {
                                        if sink.send(Message::Text(t)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(OutboundCmd::Binary(b)) => {
                                        if sink.send(Message::Binary(b)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(OutboundCmd::Close(frame_info)) => {
                                        let frame = frame_info.map(|(code, reason)| {
                                            close_code = Some(u32::from(code));
                                            close_reason = Some(reason.clone());
                                            CloseFrame {
                                                code: CloseCode::from(code),
                                                reason: Utf8Bytes::from(reason),
                                            }
                                        });
                                        let _ = sink.send(Message::Close(frame)).await;
                                        break;
                                    }
                                    None => break,
                                }
                            }
                            incoming = stream.next() => {
                                match incoming {
                                    Some(Ok(Message::Text(txt))) => {
                                        last_activity = Instant::now();
                                        let _ = conn_tsfn.call(
                                            WsEvent {
                                                kind: "message".to_owned(),
                                                socket_id: socket_id.clone(),
                                                path: None,
                                                query: None,
                                                headers: None,
                                                text: Some(txt.to_string()),
                                                binary: None,
                                                code: None,
                                                reason: None,
                                            },
                                            ThreadsafeFunctionCallMode::NonBlocking,
                                        );
                                    }
                                    Some(Ok(Message::Binary(bin))) => {
                                        last_activity = Instant::now();
                                        let _ = conn_tsfn.call(
                                            WsEvent {
                                                kind: "message".to_owned(),
                                                socket_id: socket_id.clone(),
                                                path: None,
                                                query: None,
                                                headers: None,
                                                text: None,
                                                binary: Some(Buffer::from(bin.to_vec())),
                                                code: None,
                                                reason: None,
                                            },
                                            ThreadsafeFunctionCallMode::NonBlocking,
                                        );
                                    }
                                    Some(Ok(Message::Ping(payload))) => {
                                        last_activity = Instant::now();
                                        if sink.send(Message::Pong(payload)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(Message::Pong(_))) => {
                                        last_activity = Instant::now();
                                    }
                                    Some(Ok(Message::Close(frame))) => {
                                        if let Some(f) = frame {
                                            close_code = Some(u32::from(u16::from(f.code)));
                                            close_reason = Some(f.reason.to_string());
                                        }
                                        let _ = sink.send(Message::Close(None)).await;
                                        break;
                                    }
                                    Some(Ok(Message::Frame(_))) => {}
                                    Some(Err(_)) | None => break,
                                }
                            }
                        }
                    }

                    conn_hub.unregister(&socket_id);
                    let _ = conn_tsfn.call(
                        WsEvent {
                            kind: "close".to_owned(),
                            socket_id,
                            path: None,
                            query: None,
                            headers: None,
                            text: None,
                            binary: None,
                            code: close_code,
                            reason: close_reason,
                        },
                        ThreadsafeFunctionCallMode::NonBlocking,
                    );
                });
            }
        });

        handles.push(accept_handle);

        Ok(Self {
            port: bound_port,
            address,
            node_id,
            hub,
            pub_tx,
            shutdown_tx,
            handles: Mutex::new(handles),
            active_tasks,
            all_closed,
        })
    }

    fn publish_bus(&self, payload: BusPayload) {
        if let Some(ref tx) = self.pub_tx {
            let env = BusEnvelope {
                origin: self.node_id.clone(),
                payload,
            };
            if let Ok(json) = serde_json::to_string(&env) {
                let _ = tx.try_send(json);
            }
        }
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

    #[napi(catch_unwind)]
    pub fn connection_count(&self) -> u32 {
        self.hub.connection_count() as u32
    }

    #[napi(catch_unwind)]
    pub fn room_count(&self) -> u32 {
        self.hub.room_count() as u32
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
    pub fn set_meta(&self, socket_id: String, key: String, value: serde_json::Value) -> bool {
        self.hub.set_meta(&socket_id, key, value)
    }

    #[napi(catch_unwind)]
    pub fn get_meta(&self, socket_id: String, key: String) -> Option<serde_json::Value> {
        self.hub.get_meta(&socket_id, &key)
    }

    /// Return all locally connected sockets currently in `room` along with their rooms & metadata.
    #[napi(catch_unwind)]
    pub fn get_room_clients(&self, room: String) -> Vec<WsClientSnapshot> {
        self.hub.get_room_clients(&room)
    }

    /// Send a JSON `{ event, data }` message to a single socket.
    #[napi(catch_unwind)]
    pub fn send(&self, socket_id: String, event: String, data: serde_json::Value) -> Result<bool> {
        let encoded = encode_event_envelope(&event, &data)?;
        Ok(self.hub.send_cmd(&socket_id, OutboundCmd::Text(encoded)))
    }

    /// Send a raw UTF-8 text frame to a single socket.
    #[napi(catch_unwind)]
    pub fn send_text(&self, socket_id: String, text: String) -> bool {
        self.hub
            .send_cmd(&socket_id, OutboundCmd::Text(Utf8Bytes::from(text)))
    }

    /// Send a raw binary frame to a single socket.
    #[napi(catch_unwind)]
    pub fn send_binary(&self, socket_id: String, data: Buffer) -> bool {
        self.hub
            .send_cmd(&socket_id, OutboundCmd::Binary(Bytes::from(data.to_vec())))
    }

    /// Emit a JSON `{ event, data }` message to all sockets in `room` (and across Redis replicas if enabled).
    #[napi(catch_unwind)]
    pub fn emit_to_room(
        &self,
        room: String,
        event: String,
        data: serde_json::Value,
    ) -> Result<u32> {
        let encoded = encode_event_envelope(&event, &data)?;
        let count = self
            .hub
            .send_to_room(&room, OutboundCmd::Text(encoded.clone()));
        self.publish_bus(BusPayload::RoomText {
            room,
            text: encoded.to_string(),
        });
        Ok(count)
    }

    /// Send a raw UTF-8 text frame to all sockets in `room` (and across Redis replicas if enabled).
    #[napi(catch_unwind)]
    pub fn send_text_to_room(&self, room: String, text: String) -> u32 {
        let utf8 = Utf8Bytes::from(text.clone());
        let count = self.hub.send_to_room(&room, OutboundCmd::Text(utf8));
        self.publish_bus(BusPayload::RoomText { room, text });
        count
    }

    /// Broadcast a JSON `{ event, data }` message to all connected sockets (optionally excluding one socket).
    #[napi(catch_unwind)]
    pub fn broadcast(
        &self,
        event: String,
        data: serde_json::Value,
        except_socket_id: Option<String>,
    ) -> Result<u32> {
        let encoded = encode_event_envelope(&event, &data)?;
        let count = self.hub.broadcast_cmd(
            OutboundCmd::Text(encoded.clone()),
            except_socket_id.as_deref(),
        );
        self.publish_bus(BusPayload::BroadcastText {
            text: encoded.to_string(),
        });
        Ok(count)
    }

    /// Broadcast a raw UTF-8 text frame to all connected sockets.
    #[napi(catch_unwind)]
    pub fn broadcast_text(&self, text: String, except_socket_id: Option<String>) -> u32 {
        let utf8 = Utf8Bytes::from(text.clone());
        let count = self
            .hub
            .broadcast_cmd(OutboundCmd::Text(utf8), except_socket_id.as_deref());
        self.publish_bus(BusPayload::BroadcastText { text });
        count
    }

    /// Gracefully disconnect a single socket with an optional RFC 6455 close code & reason.
    #[napi(catch_unwind)]
    pub fn disconnect(&self, socket_id: String, code: Option<u32>, reason: Option<String>) -> bool {
        let close = code.map(|c| (c.min(u16::MAX as u32) as u16, reason.unwrap_or_default()));
        self.hub.send_cmd(&socket_id, OutboundCmd::Close(close))
    }

    /// Gracefully disconnect all sockets in `room` (optionally excluding `exceptRoom`),
    /// propagating across all Redis Pub/Sub replicas when enabled.
    #[napi(catch_unwind)]
    pub fn disconnect_room(
        &self,
        room: String,
        except_room: Option<String>,
        code: Option<u32>,
        reason: Option<String>,
    ) -> u32 {
        let code_u16 = code.map(|c| c.min(u16::MAX as u32) as u16);
        let close = code_u16.map(|c| (c, reason.clone().unwrap_or_default()));
        let count = self
            .hub
            .disconnect_room(&room, except_room.as_deref(), close);
        self.publish_bus(BusPayload::DisconnectRoom {
            room,
            except_room,
            code: code_u16,
            reason,
        });
        count
    }

    /// Gracefully close all active connections, stop accepting new ones, and shut down Redis Pub/Sub.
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
        // Wait briefly for in-flight connection tasks to flush Close(1001) and drop their TSFN refs.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while self.active_tasks.load(Ordering::Acquire) > 0 {
            let notified = self.all_closed.notified();
            if self.active_tasks.load(Ordering::Acquire) == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                break;
            }
        }
        Ok(())
    }
}
