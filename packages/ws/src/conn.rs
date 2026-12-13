use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ferro_core::CodedError;
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::{sleep_until, timeout_at, Instant};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{self, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};
use tokio_tungstenite::{accept_hdr_async_with_config, WebSocketStream};
use uuid::Uuid;

use crate::events::{Events, WsEvent};
use crate::hub::{Hub, Kick, Outbound, SlowPolicy, SocketHandle};
use crate::report::Reporter;
use crate::util::{normalize_path, parse_query, select_protocol, truncate_reason, OriginRules};

/// How long we wait for the peer's Close frame after sending ours.
const CLOSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Shorter wait when the close is a reaction to a dead or stalled peer (ping timeout, slow
/// consumer): it is unlikely to answer, and the `close` event should not be held back.
const DEAD_PEER_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
/// Small queue for control frames (ping, close) so they never wait behind queued messages.
const CONTROL_QUEUE: usize = 8;

pub struct ConnConfig {
    pub path: Option<String>,
    pub origins: Option<OriginRules>,
    pub protocols: Vec<String>,
    pub ws: WebSocketConfig,
    pub handshake_timeout: Duration,
    pub send_timeout: Duration,
    pub send_queue_size: usize,
    pub slow_policy: SlowPolicy,
    pub max_inflight: usize,
    pub ping_interval: Option<Duration>,
    pub ping_timeout: Duration,
}

pub struct Ctx {
    pub cfg: ConnConfig,
    pub hub: Arc<Hub>,
    pub events: Events,
    pub reporter: Arc<Reporter>,
    pub tls: Option<TlsAcceptor>,
}

#[derive(Default)]
pub struct Handshake {
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub protocol: Option<String>,
}

fn reject(status: u16, body: &str) -> ErrorResponse {
    http::Response::builder()
        .status(status)
        .body(Some(body.to_owned()))
        .expect("static status and body are valid")
}

/// TLS (when configured) and the WebSocket upgrade share one handshake deadline, then the
/// connection runs until it closes. `_permit` is held for the whole lifetime, so
/// `maxConnections` also counts connections that are still handshaking.
pub async fn serve(
    stream: TcpStream,
    peer: SocketAddr,
    ctx: Arc<Ctx>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    shutdown: watch::Receiver<bool>,
) {
    let deadline = Instant::now() + ctx.cfg.handshake_timeout;
    match ctx.tls.clone() {
        Some(acceptor) => match timeout_at(deadline, acceptor.accept(stream)).await {
            Ok(Ok(tls)) => upgrade_and_run(tls, peer, ctx, deadline, shutdown).await,
            Ok(Err(e)) => ctx.reporter.report(CodedError::new(
                "WS_TLS_HANDSHAKE_FAILED",
                format!("TLS handshake with {} failed: {e}", peer.ip()),
            )),
            Err(_) => {}
        },
        None => upgrade_and_run(stream, peer, ctx, deadline, shutdown).await,
    }
}

async fn upgrade_and_run<S>(
    stream: S,
    peer: SocketAddr,
    ctx: Arc<Ctx>,
    deadline: Instant,
    shutdown: watch::Receiver<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut info = Handshake::default();
    let cfg = &ctx.cfg;
    let upgraded = timeout_at(
        deadline,
        accept_hdr_async_with_config(
            stream,
            |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
                let req_path = req.uri().path();
                if let Some(expected) = &cfg.path {
                    if normalize_path(req_path) != expected.as_str() {
                        return Err(reject(404, "Not Found"));
                    }
                }
                if let Some(rules) = &cfg.origins {
                    let origin = req.headers().get("origin").and_then(|v| v.to_str().ok());
                    if !rules.allows(origin) {
                        return Err(reject(403, "Origin not allowed"));
                    }
                }
                if !cfg.protocols.is_empty() {
                    let offered = req
                        .headers()
                        .get_all("sec-websocket-protocol")
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .collect::<Vec<_>>()
                        .join(",");
                    if let Some(chosen) = select_protocol(&cfg.protocols, &offered) {
                        if let Ok(value) = HeaderValue::from_str(chosen) {
                            resp.headers_mut().insert("Sec-WebSocket-Protocol", value);
                            info.protocol = Some(chosen.to_owned());
                        }
                    }
                }
                info.path = req_path.to_owned();
                info.query = parse_query(req.uri().query());
                for (name, val) in req.headers() {
                    if let Ok(v) = val.to_str() {
                        info.headers.insert(name.as_str().to_owned(), v.to_owned());
                    }
                }
                Ok(resp)
            },
            Some(cfg.ws),
        ),
    )
    .await;

    let Ok(Ok(ws)) = upgraded else {
        return;
    };
    run(ws, info, peer, ctx, shutdown).await;
}

/// What the reader asks the writer task to send ahead of any queued messages.
enum Control {
    Ping,
    Close(Option<(u16, String)>),
}

/// How the writer task ended.
enum WriterEnd {
    /// A Close frame went out (carrying what we told the peer).
    SentClose(Option<(u16, String)>),
    /// A write failed or timed out: the peer is not reading, or the socket is gone.
    Failed,
}

fn close_message(frame: &Option<(u16, String)>) -> Message {
    Message::Close(frame.as_ref().map(|(code, reason)| CloseFrame {
        code: CloseCode::from(*code),
        reason: Utf8Bytes::from(truncate_reason(reason)),
    }))
}

/// Owns the write half. Every write has a deadline, so a peer that stops reading cannot hold
/// memory or the connection forever.
async fn writer<S>(
    mut sink: SplitSink<WebSocketStream<S>, Message>,
    mut data_rx: mpsc::Receiver<Outbound>,
    mut ctl_rx: mpsc::Receiver<Control>,
    send_timeout: Duration,
) -> WriterEnd
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    loop {
        let (msg, closing) = tokio::select! {
            biased;
            ctl = ctl_rx.recv() => match ctl {
                Some(Control::Ping) => (Message::Ping(Bytes::new()), None),
                Some(Control::Close(frame)) => (close_message(&frame), Some(frame)),
                None => return WriterEnd::Failed,
            },
            cmd = data_rx.recv() => match cmd {
                Some(Outbound::Text(t)) => (Message::Text(t), None),
                Some(Outbound::Binary(b)) => (Message::Binary(b), None),
                Some(Outbound::Close(frame)) => (close_message(&frame), Some(frame)),
                None => return WriterEnd::Failed,
            },
        };
        match tokio::time::timeout(send_timeout, sink.send(msg)).await {
            Ok(Ok(())) => {}
            _ => return WriterEnd::Failed,
        }
        if let Some(frame) = closing {
            return WriterEnd::SentClose(frame);
        }
    }
}

/// Everything that must happen when a connection ends, however it ends (including the task being
/// aborted during shutdown): leave the hub, stop the writer, tell JS.
struct Session {
    ctx: Arc<Ctx>,
    socket_id: String,
    writer: AbortHandle,
    close_code: Option<u32>,
    close_reason: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.writer.abort();
        self.ctx.hub.unregister(&self.socket_id);
        self.ctx.events.emit(WsEvent::close(
            &self.socket_id,
            self.close_code,
            self.close_reason.take(),
        ));
    }
}

async fn run<S>(
    ws: WebSocketStream<S>,
    info: Handshake,
    peer: SocketAddr,
    ctx: Arc<Ctx>,
    mut shutdown: watch::Receiver<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let cfg = &ctx.cfg;
    let socket_id = Uuid::new_v4().to_string();
    let (data_tx, data_rx) = mpsc::channel::<Outbound>(cfg.send_queue_size);
    let (ctl_tx, ctl_rx) = mpsc::channel::<Control>(CONTROL_QUEUE);
    let kick = Arc::new(Kick::default());
    let (sink, mut stream) = ws.split();
    let mut writer_task: JoinHandle<WriterEnd> =
        tokio::spawn(writer(sink, data_rx, ctl_rx, cfg.send_timeout));

    ctx.hub.register(
        socket_id.clone(),
        SocketHandle::new(data_tx, kick.clone(), cfg.slow_policy),
    );
    ctx.events
        .emit(WsEvent::open(&socket_id, info, peer.to_string()));
    let mut session = Session {
        ctx: ctx.clone(),
        socket_id: socket_id.clone(),
        writer: writer_task.abort_handle(),
        close_code: None,
        close_reason: None,
    };

    let far = Duration::from_secs(3600);
    let inflight = Arc::new(Semaphore::new(cfg.max_inflight));
    let mut next_permit: Option<OwnedSemaphorePermit> = None;

    let mut ping_ticker = cfg.ping_interval.map(|every| {
        let mut t = tokio::time::interval(every);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        t
    });
    if let Some(t) = ping_ticker.as_mut() {
        t.tick().await; // the first tick completes immediately
    }
    let mut pong_deadline: Option<Instant> = None;
    // Set once a Close frame is on its way (either direction); bounds the wait for the peer.
    let mut closing_deadline: Option<Instant> = None;
    let mut writer_done = false;

    // Start closing from our side: remember what we tell the peer and queue the frame ahead of
    // any pending messages.
    macro_rules! begin_close {
        ($frame:expr) => {{
            let frame: Option<(u16, String)> = $frame;
            if let Some((code, reason)) = &frame {
                session.close_code = Some(u32::from(*code));
                session.close_reason = Some(reason.clone());
            }
            let wait = match &frame {
                Some((1008 | 1013, _)) => DEAD_PEER_CLOSE_TIMEOUT,
                _ => CLOSE_HANDSHAKE_TIMEOUT,
            };
            closing_deadline = Some(Instant::now() + wait);
            if ctl_tx.try_send(Control::Close(frame)).is_err() {
                break;
            }
        }};
    }

    loop {
        let closing = closing_deadline.is_some();
        tokio::select! {
            _ = shutdown.changed(), if !closing => {
                begin_close!(Some((1001, "Server shutting down".to_owned())));
            }
            frame = kick.wait(), if !closing => {
                begin_close!(frame);
            }
            _ = async { ping_ticker.as_mut().expect("guarded").tick().await },
                if ping_ticker.is_some() && !closing =>
            {
                if ctl_tx.try_send(Control::Ping).is_ok() && pong_deadline.is_none() {
                    pong_deadline = Some(Instant::now() + cfg.ping_timeout);
                }
            }
            // While reading is paused for backpressure the peer cannot be blamed for a missing
            // pong: its answer is waiting in the socket buffer.
            _ = sleep_until(pong_deadline.unwrap_or_else(|| Instant::now() + far)),
                if pong_deadline.is_some() && !closing && next_permit.is_some() =>
            {
                begin_close!(Some((1008, "Ping timeout".to_owned())));
            }
            _ = sleep_until(closing_deadline.unwrap_or_else(|| Instant::now() + far)),
                if closing =>
            {
                break;
            }
            end = &mut writer_task, if !writer_done => {
                writer_done = true;
                match end {
                    Ok(WriterEnd::SentClose(frame)) => {
                        if let Some((code, reason)) = frame {
                            session.close_code = Some(u32::from(code));
                            session.close_reason = Some(reason);
                        }
                        if closing_deadline.is_none() {
                            closing_deadline = Some(Instant::now() + CLOSE_HANDSHAKE_TIMEOUT);
                        }
                    }
                    _ => {
                        // Nothing more can be written, so a close handshake is impossible.
                        if session.close_code.is_none() {
                            session.close_code = Some(1006);
                            session.close_reason = Some("Send failed or timed out".to_owned());
                        }
                        break;
                    }
                }
            }
            permit = inflight.clone().acquire_owned(), if next_permit.is_none() && !closing => {
                next_permit = permit.ok();
                if pong_deadline.is_some() {
                    pong_deadline = Some(Instant::now() + cfg.ping_timeout);
                }
            }
            incoming = stream.next(), if next_permit.is_some() || closing => {
                let Some(Ok(message)) = incoming else { break };
                pong_deadline = None;
                match message {
                    Message::Text(text) if !closing => {
                        if let Some(permit) = next_permit.take() {
                            ctx.events
                                .emit_message(WsEvent::text(&socket_id, text.to_string()), permit);
                        }
                    }
                    Message::Binary(bin) if !closing => {
                        if let Some(permit) = next_permit.take() {
                            ctx.events
                                .emit_message(WsEvent::binary(&socket_id, bin.to_vec()), permit);
                        }
                    }
                    Message::Close(frame) => {
                        // tungstenite answers the Close itself on the next read; keep reading
                        // until the stream ends, bounded by the closing deadline.
                        if let Some(f) = frame {
                            if session.close_code.is_none() {
                                session.close_code = Some(u32::from(u16::from(f.code)));
                                session.close_reason = Some(f.reason.to_string());
                            }
                        }
                        if closing_deadline.is_none() {
                            closing_deadline = Some(Instant::now() + CLOSE_HANDSHAKE_TIMEOUT);
                        }
                    }
                    // Data while closing, and Ping/Pong/raw frames: tungstenite already replied
                    // to pings, and any inbound frame counts as proof of life above.
                    _ => {}
                }
            }
        }
    }
    // `session` drops here: hub unregister, writer abort, `close` event.
}
