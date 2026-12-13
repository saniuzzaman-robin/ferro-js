use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::Utf8Bytes;

/// What the application asks a connection to write. Delivered through the bounded per-socket
/// queue so that a close request still goes out after the messages queued before it.
#[derive(Clone)]
pub enum Outbound {
    Text(Utf8Bytes),
    Binary(Bytes),
    Close(Option<(u16, String)>),
}

/// What to do when a socket's outbound queue is full.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlowPolicy {
    /// Close the socket with 1013 (the default).
    Close,
    /// Drop the message and report a failed delivery.
    Drop,
}

/// Out-of-band request for the connection task to close itself, used when the data queue cannot
/// take the request (it is full) or the consumer is too slow.
#[derive(Default)]
pub struct Kick {
    notify: Notify,
    close: Mutex<Option<Option<(u16, String)>>>,
}

impl Kick {
    pub fn request(&self, close: Option<(u16, String)>) {
        let mut slot = self.close.lock();
        // The first request wins: it is the one the application most likely cares about.
        if slot.is_none() {
            *slot = Some(close);
        }
        drop(slot);
        self.notify.notify_one();
    }

    pub async fn wait(&self) -> Option<(u16, String)> {
        loop {
            if let Some(close) = self.close.lock().take() {
                return close;
            }
            self.notify.notified().await;
        }
    }
}

/// Cheap clone of everything needed to push to one socket.
#[derive(Clone)]
pub struct SocketHandle {
    tx: mpsc::Sender<Outbound>,
    kick: Arc<Kick>,
    policy: SlowPolicy,
}

impl SocketHandle {
    pub fn new(tx: mpsc::Sender<Outbound>, kick: Arc<Kick>, policy: SlowPolicy) -> Self {
        Self { tx, kick, policy }
    }

    /// Queue `cmd`. A full queue closes the socket (or drops the message) per the slow-consumer
    /// policy; a close request that does not fit always takes effect through [`Kick`].
    pub fn push(&self, cmd: Outbound) -> bool {
        use mpsc::error::TrySendError;
        match self.tx.try_send(cmd) {
            Ok(()) => true,
            Err(TrySendError::Closed(_)) => false,
            Err(TrySendError::Full(cmd)) => {
                match cmd {
                    Outbound::Close(frame) => self.kick.request(frame),
                    _ if self.policy == SlowPolicy::Close => {
                        self.kick.request(Some((1013, "Slow consumer".to_owned())));
                    }
                    _ => {}
                }
                false
            }
        }
    }
}

struct ClientEntry {
    handle: SocketHandle,
    rooms: HashSet<String>,
    meta: HashMap<String, serde_json::Value>,
}

#[derive(Default)]
struct HubInner {
    sockets: HashMap<String, ClientEntry>,
    rooms: HashMap<String, HashSet<String>>,
}

pub struct ClientSnapshot {
    pub id: String,
    pub rooms: Vec<String>,
    pub meta: HashMap<String, serde_json::Value>,
}

#[derive(Default)]
pub struct Hub {
    inner: RwLock<HubInner>,
}

/// Push `cmd` to every handle and count the ones that accepted it.
fn fan_out(handles: Vec<SocketHandle>, cmd: &Outbound) -> u32 {
    handles.into_iter().filter(|h| h.push(cmd.clone())).count() as u32
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn connection_count(&self) -> usize {
        self.inner.read().sockets.len()
    }

    pub fn room_count(&self) -> usize {
        self.inner.read().rooms.len()
    }

    pub fn register(&self, socket_id: String, handle: SocketHandle) {
        self.inner.write().sockets.insert(
            socket_id,
            ClientEntry {
                handle,
                rooms: HashSet::new(),
                meta: HashMap::new(),
            },
        );
    }

    pub fn unregister(&self, socket_id: &str) {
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

    pub fn join(&self, socket_id: &str, room: String) -> bool {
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

    pub fn leave(&self, socket_id: &str, room: &str) -> bool {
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

    pub fn get_rooms(&self, socket_id: &str) -> Vec<String> {
        self.inner
            .read()
            .sockets
            .get(socket_id)
            .map(|e| e.rooms.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn get_room_members(&self, room: &str) -> Vec<String> {
        self.inner
            .read()
            .rooms
            .get(room)
            .map(|m| m.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn set_meta(&self, socket_id: &str, key: String, value: serde_json::Value) -> bool {
        let mut inner = self.inner.write();
        let Some(entry) = inner.sockets.get_mut(socket_id) else {
            return false;
        };
        entry.meta.insert(key, value);
        true
    }

    pub fn get_meta(&self, socket_id: &str, key: &str) -> Option<serde_json::Value> {
        self.inner
            .read()
            .sockets
            .get(socket_id)
            .and_then(|e| e.meta.get(key).cloned())
    }

    pub fn get_room_clients(&self, room: &str) -> Vec<ClientSnapshot> {
        let inner = self.inner.read();
        let Some(members) = inner.rooms.get(room) else {
            return Vec::new();
        };
        members
            .iter()
            .filter_map(|id| {
                inner.sockets.get(id).map(|entry| ClientSnapshot {
                    id: id.clone(),
                    rooms: entry.rooms.iter().cloned().collect(),
                    meta: entry.meta.clone(),
                })
            })
            .collect()
    }

    pub fn send_cmd(&self, socket_id: &str, cmd: Outbound) -> bool {
        let handle = self
            .inner
            .read()
            .sockets
            .get(socket_id)
            .map(|e| e.handle.clone());
        handle.is_some_and(|h| h.push(cmd))
    }

    pub fn has_socket(&self, socket_id: &str) -> bool {
        self.inner.read().sockets.contains_key(socket_id)
    }

    pub fn send_to_room(&self, room: &str, cmd: Outbound) -> u32 {
        let handles: Vec<SocketHandle> = {
            let inner = self.inner.read();
            let Some(members) = inner.rooms.get(room) else {
                return 0;
            };
            members
                .iter()
                .filter_map(|id| inner.sockets.get(id).map(|e| e.handle.clone()))
                .collect()
        };
        fan_out(handles, &cmd)
    }

    pub fn broadcast_cmd(&self, cmd: Outbound, except_socket_id: Option<&str>) -> u32 {
        let handles: Vec<SocketHandle> = {
            let inner = self.inner.read();
            inner
                .sockets
                .iter()
                .filter(|(id, _)| except_socket_id.is_none_or(|ex| id.as_str() != ex))
                .map(|(_, e)| e.handle.clone())
                .collect()
        };
        fan_out(handles, &cmd)
    }

    pub fn disconnect_room(
        &self,
        room: &str,
        except_room: Option<&str>,
        close: Option<(u16, String)>,
    ) -> u32 {
        let handles: Vec<SocketHandle> = {
            let inner = self.inner.read();
            let Some(members) = inner.rooms.get(room) else {
                return 0;
            };
            let excluded = except_room.and_then(|r| inner.rooms.get(r));
            members
                .iter()
                .filter(|id| excluded.is_none_or(|ex| !ex.contains(*id)))
                .filter_map(|id| inner.sockets.get(id).map(|e| e.handle.clone()))
                .collect()
        };
        // A close request always takes effect (through `Kick` if the queue is full), so count
        // the sockets asked rather than the queue pushes that fit.
        let cmd = Outbound::Close(close);
        let count = handles.len() as u32;
        for h in handles {
            h.push(cmd.clone());
        }
        count
    }
}
