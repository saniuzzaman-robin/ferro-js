use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferro_core::CodedError;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Utf8Bytes;

use crate::hub::{Hub, Outbound};
use crate::report::Reporter;

const PUBLISH_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_ATTEMPTS: usize = 2;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BusPayload {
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
    /// Text frame for one socket that lives on another instance.
    SocketText {
        socket_id: String,
        text: String,
    },
    /// Close one socket that lives on another instance.
    DisconnectSocket {
        socket_id: String,
        code: Option<u16>,
        reason: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
pub struct BusEnvelope {
    pub origin: String,
    pub payload: BusPayload,
}

pub struct BusConfig {
    pub url: String,
    pub channel: String,
    pub node_id: String,
}

/// Counts messages the bus could not publish (full queue, or the publish failed or timed out).
#[derive(Default)]
pub struct BusStats {
    pub dropped: AtomicU64,
}

impl BusStats {
    pub fn drop_one(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

fn bus_error(code: &str, message: String) -> CodedError {
    CodedError::new(code, message)
}

/// A connection used within this window is trusted without a health check.
const HEALTH_CHECK_IDLE_AFTER: Duration = Duration::from_secs(1);

struct PublishConn {
    conn: redis::aio::MultiplexedConnection,
    last_used: Instant,
}

/// Publish at most once. A message is never retried after `PUBLISH` was sent, because a timeout
/// or a lost reply does not tell whether Redis delivered it. Stale connections are caught before
/// sending instead: one that sat idle is `PING`ed first, and a failed `PING` (nothing sent yet)
/// is followed by a reconnect. Only connecting is retried.
async fn publish(
    client: &redis::Client,
    slot: &mut Option<PublishConn>,
    channel: &str,
    msg: &str,
) -> Result<(), String> {
    if let Some(c) = slot.as_mut() {
        if c.last_used.elapsed() >= HEALTH_CHECK_IDLE_AFTER {
            let ping: Result<Result<String, redis::RedisError>, _> =
                tokio::time::timeout(PUBLISH_TIMEOUT, redis::cmd("PING").query_async(&mut c.conn))
                    .await;
            if !matches!(ping, Ok(Ok(_))) {
                *slot = None;
            }
        }
    }

    let mut last_error = String::new();
    for _ in 0..CONNECT_ATTEMPTS {
        if slot.is_some() {
            break;
        }
        match tokio::time::timeout(CONNECT_TIMEOUT, client.get_multiplexed_async_connection()).await
        {
            Ok(Ok(conn)) => {
                *slot = Some(PublishConn {
                    conn,
                    last_used: Instant::now(),
                });
            }
            Ok(Err(e)) => last_error = e.to_string(),
            Err(_) => last_error = "connect timed out".to_owned(),
        }
    }
    let Some(c) = slot.as_mut() else {
        return Err(last_error);
    };

    let result: Result<Result<i64, redis::RedisError>, _> = tokio::time::timeout(
        PUBLISH_TIMEOUT,
        redis::cmd("PUBLISH")
            .arg(channel)
            .arg(msg)
            .query_async(&mut c.conn),
    )
    .await;
    match result {
        Ok(Ok(_)) => {
            c.last_used = Instant::now();
            Ok(())
        }
        Ok(Err(e)) => {
            *slot = None;
            Err(e.to_string())
        }
        Err(_) => {
            *slot = None;
            Err("publish timed out".to_owned())
        }
    }
}

/// Apply a message published by another instance to the sockets that live here.
fn apply(hub: &Hub, payload: BusPayload) {
    match payload {
        BusPayload::RoomText { room, text } => {
            hub.send_to_room(&room, Outbound::Text(Utf8Bytes::from(text)));
        }
        BusPayload::BroadcastText { text } => {
            hub.broadcast_cmd(Outbound::Text(Utf8Bytes::from(text)), None);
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
        BusPayload::SocketText { socket_id, text } => {
            hub.send_cmd(&socket_id, Outbound::Text(Utf8Bytes::from(text)));
        }
        BusPayload::DisconnectSocket {
            socket_id,
            code,
            reason,
        } => {
            let close = code.map(|c| (c, reason.unwrap_or_default()));
            hub.send_cmd(&socket_id, Outbound::Close(close));
        }
    }
}

pub fn spawn_redis_bus(
    cfg: BusConfig,
    hub: Arc<Hub>,
    mut pub_rx: mpsc::Receiver<String>,
    mut shutdown_rx: watch::Receiver<bool>,
    stats: Arc<BusStats>,
    reporter: Arc<Reporter>,
) -> Vec<tokio::task::JoinHandle<()>> {
    // 1. Publisher task: reconnects on failure; a message is published at most once.
    let pub_url = cfg.url.clone();
    let pub_chan = cfg.channel.clone();
    let mut pub_shutdown = shutdown_rx.clone();
    let pub_stats = stats.clone();
    let pub_reporter = reporter.clone();
    let pub_handle = napi::bindgen_prelude::spawn(async move {
        let Ok(client) = redis::Client::open(pub_url) else {
            return;
        };
        let mut conn: Option<PublishConn> = None;

        loop {
            let msg = tokio::select! {
                _ = pub_shutdown.changed() => break,
                m = pub_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                }
            };
            if let Err(reason) = publish(&client, &mut conn, &pub_chan, &msg).await {
                pub_stats.drop_one();
                pub_reporter.report(bus_error(
                    "WS_BUS_PUBLISH_FAILED",
                    format!("Redis bus message dropped: {reason}"),
                ));
            }
        }
    });

    // 2. Subscriber task: reconnects with backoff.
    let sub_handle = napi::bindgen_prelude::spawn(async move {
        let Ok(client) = redis::Client::open(cfg.url) else {
            return;
        };
        let mut backoff_ms = 250u64;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            let connected = tokio::select! {
                _ = shutdown_rx.changed() => break,
                r = async {
                    let mut pubsub = client.get_async_pubsub().await.map_err(|e| e.to_string())?;
                    pubsub.subscribe(&cfg.channel).await.map_err(|e| e.to_string())?;
                    Ok::<_, String>(pubsub)
                } => r,
            };
            let mut pubsub = match connected {
                Ok(p) => p,
                Err(reason) => {
                    reporter.report(bus_error(
                        "WS_BUS_SUBSCRIBE_FAILED",
                        format!("Redis bus subscription failed, retrying: {reason}"),
                    ));
                    tokio::select! {
                        _ = shutdown_rx.changed() => break,
                        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                    }
                    backoff_ms = (backoff_ms * 2).min(5_000);
                    continue;
                }
            };

            backoff_ms = 250;
            let mut stream = pubsub.on_message();

            loop {
                let next_msg = tokio::select! {
                    _ = shutdown_rx.changed() => return,
                    m = stream.next() => m,
                };
                let Some(msg) = next_msg else {
                    reporter.report(bus_error(
                        "WS_BUS_DISCONNECTED",
                        "Redis bus subscription closed, reconnecting".to_owned(),
                    ));
                    break;
                };
                let Ok(raw) = msg.get_payload::<String>() else {
                    continue;
                };
                let Ok(env) = serde_json::from_str::<BusEnvelope>(&raw) else {
                    continue;
                };
                if env.origin == cfg.node_id {
                    continue;
                }
                apply(&hub, env.payload);
            }
        }
    });

    vec![pub_handle, sub_handle]
}
