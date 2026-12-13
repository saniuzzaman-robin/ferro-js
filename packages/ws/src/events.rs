use std::collections::HashMap;

use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;
use tokio::sync::OwnedSemaphorePermit;

#[napi(object)]
pub struct WsEvent {
    /// `open`, `message` or `close`.
    #[napi(ts_type = "'open' | 'message' | 'close'")]
    pub kind: String,
    pub socket_id: String,
    /// Present on `open`. The request path as sent by the client.
    pub path: Option<String>,
    /// Present on `open`.
    pub query: Option<HashMap<String, String>>,
    /// Lowercased HTTP handshake headers; present on `open`.
    pub headers: Option<HashMap<String, String>>,
    /// Peer address (`ip:port`) of the TCP connection; present on `open`. Behind a proxy this is
    /// the proxy, so read `x-forwarded-for` from `headers` yourself if you trust it.
    pub remote_address: Option<String>,
    /// Sub-protocol selected through the `protocols` option; present on `open` when one matched.
    pub protocol: Option<String>,
    /// Present on text `message`.
    pub text: Option<String>,
    /// Present on binary `message`.
    pub binary: Option<Buffer>,
    /// Close status code; present on `close` when known. `1006` means the connection ended
    /// without a close handshake because a send timed out.
    pub code: Option<u32>,
    /// Close reason; present on `close` when known.
    pub reason: Option<String>,
}

impl WsEvent {
    fn new(kind: &str, socket_id: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            socket_id: socket_id.to_owned(),
            path: None,
            query: None,
            headers: None,
            remote_address: None,
            protocol: None,
            text: None,
            binary: None,
            code: None,
            reason: None,
        }
    }

    pub fn open(socket_id: &str, info: crate::conn::Handshake, remote_address: String) -> Self {
        Self {
            path: Some(info.path),
            query: Some(info.query),
            headers: Some(info.headers),
            remote_address: Some(remote_address),
            protocol: info.protocol,
            ..Self::new("open", socket_id)
        }
    }

    pub fn text(socket_id: &str, text: String) -> Self {
        Self {
            text: Some(text),
            ..Self::new("message", socket_id)
        }
    }

    pub fn binary(socket_id: &str, data: Vec<u8>) -> Self {
        Self {
            binary: Some(Buffer::from(data)),
            ..Self::new("message", socket_id)
        }
    }

    pub fn close(socket_id: &str, code: Option<u32>, reason: Option<String>) -> Self {
        Self {
            code,
            reason,
            ..Self::new("close", socket_id)
        }
    }
}

pub type EventFn = ThreadsafeFunction<WsEvent, ErrorStrategy::Fatal>;

/// Delivers events to the JS handler, which is wrapped so that it can never throw or reject into
/// the native side (see `wrap_handler`).
pub struct Events {
    tsfn: EventFn,
}

impl Events {
    pub fn new(tsfn: EventFn) -> Self {
        Self { tsfn }
    }

    /// Fire and forget (`open`, `close`).
    pub fn emit(&self, event: WsEvent) {
        self.tsfn
            .call(event, ThreadsafeFunctionCallMode::NonBlocking);
    }

    /// Deliver a message and keep `permit` until the handler (which may return a promise) has
    /// finished with it, so a socket can only have as many unhandled messages as it has permits.
    pub fn emit_message(&self, event: WsEvent, permit: OwnedSemaphorePermit) {
        self.tsfn.call_with_return_value(
            event,
            ThreadsafeFunctionCallMode::NonBlocking,
            move |done: Promise<()>| {
                napi::bindgen_prelude::spawn(async move {
                    let _ = done.await;
                    drop(permit);
                });
                Ok(())
            },
        );
    }
}

/// Wrap the user's handler: a synchronous throw or a rejected promise is logged instead of
/// crashing Node, handlers are still called synchronously (so events stay in order), and the
/// wrapper always returns a promise that settles when the handler is done.
pub fn wrap_handler(env: &Env, handler: JsFunction) -> Result<JsFunction> {
    let factory: JsFunction = env
        .run_script(
            "((fn) => (ev) => { try { return Promise.resolve(fn(ev)).then(() => undefined, (err) => { console.error('[ferro-js/ws] Unhandled handler error:', err); }); } catch (err) { console.error('[ferro-js/ws] Unhandled handler error:', err); return Promise.resolve(); } })",
        )
        .map_err(|e| Error::from_reason(format!("Failed to wrap event handler: {e}")))?;
    factory.call(None, &[handler])?.try_into()
}

/// Wrap `onError` so a throwing callback is logged, not fatal.
pub fn wrap_error_handler(env: &Env, handler: JsFunction) -> Result<JsFunction> {
    let factory: JsFunction = env
        .run_script(
            "((fn) => (err) => { try { fn(err); } catch (e) { console.error('[ferro-js/ws] onError handler threw:', e); } })",
        )
        .map_err(|e| Error::from_reason(format!("Failed to wrap onError handler: {e}")))?;
    factory.call(None, &[handler])?.try_into()
}
