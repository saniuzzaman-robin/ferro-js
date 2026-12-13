use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use ferro_core::{CodedError, Json, Outcome};
use futures::channel::oneshot;
use futures::future::{self, Either as FutEither};
use futures::stream::{self, StreamExt};
use napi::bindgen_prelude::*;
use napi::{JsBoolean, JsFunction, JsObject, JsUnknown};
use napi_derive::napi;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE, RETRY_AFTER, SET_COOKIE};
use reqwest::{redirect, Certificate, Client, Method, Proxy, Url};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_BATCH_CONCURRENCY: usize = 32;
const MAX_BATCH_CONCURRENCY: usize = 1024;
const DEFAULT_RETRY_DELAY_MS: u64 = 200;
const DEFAULT_MAX_RETRY_DELAY_MS: u64 = 30_000;
const DEFAULT_MAX_RESPONSE_BYTES: usize = 50 * 1024 * 1024;

type HttpResult<T> = std::result::Result<T, CodedError>;

#[napi(object)]
pub struct HttpClientOptions {
    /// Base URL prepended to relative request paths (e.g. `"https://api.example.com"`).
    pub base_url: Option<String>,
    /// Reject absolute request URLs (and stop following redirects) that leave the `baseUrl`
    /// origin, so a caller-supplied URL cannot send your default headers elsewhere (default: false).
    /// Requires `baseUrl`.
    pub restrict_to_base_origin: Option<bool>,
    /// Default request timeout in milliseconds (default: 30000).
    pub timeout_ms: Option<u32>,
    /// TCP + TLS connect timeout in milliseconds (default: 10000).
    pub connect_timeout_ms: Option<u32>,
    /// Default headers sent with every request.
    pub headers: Option<HashMap<String, String>>,
    /// Max idle keep-alive connections per host (default: 32).
    pub pool_max_idle_per_host: Option<u32>,
    /// Follow HTTP redirects (default: true).
    pub follow_redirects: Option<bool>,
    /// Default User-Agent header.
    pub user_agent: Option<String>,
    /// Maximum response body size in bytes (default: 52428800 = 50 MB; 0 disables the limit).
    pub max_response_bytes: Option<i64>,
    /// Default number of automatic retries on network errors or 429/502/503/504 (default: 0).
    /// Only idempotent methods (GET, HEAD, OPTIONS, PUT, DELETE, TRACE) are retried after the
    /// request may have reached the server unless `retryNonIdempotent` is set; connection
    /// failures are always retried.
    pub retries: Option<u32>,
    /// Also retry POST/PATCH after a timeout or a 429/502/503/504 response (default: false).
    /// Only enable this when the endpoint is idempotent (e.g. uses idempotency keys).
    pub retry_non_idempotent: Option<bool>,
    /// Base exponential backoff delay in ms between retries (default: 200).
    pub retry_delay_ms: Option<u32>,
    /// Upper bound for any retry wait, including a server's `Retry-After` (default: 30000).
    pub max_retry_delay_ms: Option<u32>,
    /// Send all requests through this proxy (`http://`, `https://`; credentials may be embedded).
    pub proxy: Option<String>,
    /// PEM-encoded CA certificate(s) to trust in addition to the built-in roots.
    pub ca: Option<String>,
    /// Also trust the operating system's certificate store (default: false).
    pub use_system_certs: Option<bool>,
}

#[napi(object)]
#[derive(Default)]
pub struct HttpRequestOptions {
    pub method: Option<String>,
    pub url: String,
    /// Query parameters appended to the URL (existing query parameters are kept).
    pub query: Option<HashMap<String, String>>,
    pub headers: Option<HashMap<String, String>>,
    /// Raw string or JSON body.
    pub body: Option<String>,
    /// Raw binary body (takes precedence over `body` if both are set).
    pub body_buffer: Option<Buffer>,
    /// Per-request timeout override in milliseconds.
    pub timeout_ms: Option<u32>,
    /// Per-request max response body bytes override (0 disables the limit).
    pub max_response_bytes: Option<i64>,
    /// Per-request retry count override.
    pub retries: Option<u32>,
    /// Cancel the request when this `AbortSignal` aborts; the promise rejects with
    /// `code: "ABORT_ERR"`, `name: "AbortError"`.
    #[napi(ts_type = "AbortSignal")]
    pub signal: Option<JsObject>,
}

#[napi(object)]
pub struct HttpResponse {
    pub status: u16,
    pub ok: bool,
    pub url: String,
    pub headers: HashMap<String, String>,
    /// Preserves multiple `Set-Cookie` headers without losing values.
    pub set_cookies: Vec<String>,
    pub body: Buffer,
}

#[napi(object)]
pub struct HttpJsonResponse {
    pub status: u16,
    pub ok: bool,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub set_cookies: Vec<String>,
    /// The parsed body, or `null` for an empty body / `204 No Content`.
    pub data: serde_json::Value,
}

#[napi(object)]
pub struct BatchOptions {
    /// Max concurrent in-flight requests across Tokio worker threads (default: 32, max: 1024).
    pub concurrency: Option<u32>,
}

#[napi(object)]
pub struct BatchItemResult {
    pub index: u32,
    pub response: Option<HttpResponse>,
    pub error: Option<String>,
    /// Error code (`HTTP_TIMEOUT`, `HTTP_CONNECT`, `ABORT_ERR`, ...) when `error` is set.
    pub code: Option<String>,
}

#[derive(Clone)]
struct ClientConfig {
    base_url: Option<Arc<Url>>,
    restrict_to_base_origin: bool,
    max_response_bytes: Option<usize>,
    retries: u32,
    retry_non_idempotent: bool,
    retry_delay_ms: u64,
    max_retry_delay_ms: u64,
}

/// A fully validated request, free of napi handles so it can move onto Tokio threads.
struct RequestSpec {
    method: Method,
    url: Url,
    headers: Option<HeaderMap>,
    body: Option<Bytes>,
    timeout: Option<Duration>,
    max_bytes: Option<usize>,
    retries: u32,
}

struct RawResponse {
    status: u16,
    ok: bool,
    url: String,
    headers: HashMap<String, String>,
    set_cookies: Vec<String>,
    body: Vec<u8>,
}

type Abort = Option<oneshot::Receiver<()>>;

fn http_error(code: &str, message: impl Into<String>) -> CodedError {
    CodedError::new(code, message)
}

/// `scheme://host[:port]/path` only: drops credentials, query string and fragment, which often
/// hold tokens and must not end up in error messages or logs.
fn redact_url(url: &Url) -> String {
    let mut u = url.clone();
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_query(None);
    u.set_fragment(None);
    u.to_string()
}

fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = s.source();
    }
    out
}

fn request_error(e: reqwest::Error, url: &Url) -> CodedError {
    let code = if e.is_timeout() {
        "HTTP_TIMEOUT"
    } else if e.is_connect() {
        "HTTP_CONNECT"
    } else if e.is_redirect() {
        "HTTP_REDIRECT"
    } else {
        "HTTP_REQUEST"
    };
    let e = e.without_url();
    http_error(
        code,
        format!(
            "HTTP request failed: {} ({})",
            error_chain(&e),
            redact_url(url)
        ),
    )
}

fn aborted() -> CodedError {
    http_error("ABORT_ERR", "The operation was aborted").with_prop("name", "AbortError")
}

fn build_header_map(headers: &HashMap<String, String>) -> HttpResult<HeaderMap> {
    let mut map = HeaderMap::with_capacity(headers.len());
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| {
            http_error(
                "HTTP_INVALID_HEADER",
                format!("Invalid header name '{k}': {e}"),
            )
        })?;
        let val = HeaderValue::from_str(v).map_err(|e| {
            http_error(
                "HTTP_INVALID_HEADER",
                format!("Invalid header value for '{k}': {e}"),
            )
        })?;
        if map.insert(name, val).is_some() {
            return Err(http_error(
                "HTTP_INVALID_HEADER",
                format!("Header '{k}' is set more than once (header names are case-insensitive)"),
            ));
        }
    }
    Ok(map)
}

fn resolve_url(
    cfg: &ClientConfig,
    url: &str,
    query: Option<&HashMap<String, String>>,
) -> HttpResult<Url> {
    if url.is_empty() {
        return Err(http_error(
            "HTTP_INVALID_URL",
            "Request URL cannot be empty",
        ));
    }
    let base = cfg.base_url.as_deref();
    let mut resolved = if url.starts_with("http://") || url.starts_with("https://") {
        Url::parse(url).map_err(|e| http_error("HTTP_INVALID_URL", format!("Invalid URL: {e}")))?
    } else {
        match base {
            Some(base) => base.join(url).map_err(|e| {
                http_error(
                    "HTTP_INVALID_URL",
                    format!("Failed to join URL with baseUrl: {e}"),
                )
            })?,
            None => Url::parse(url).map_err(|e| {
                http_error(
                    "HTTP_INVALID_URL",
                    format!("Invalid URL (no baseUrl set): {e}"),
                )
            })?,
        }
    };
    if cfg.restrict_to_base_origin {
        if let Some(base) = base {
            if resolved.origin() != base.origin() {
                return Err(http_error(
                    "HTTP_ORIGIN_RESTRICTED",
                    format!(
                        "Refusing request to {}: outside the baseUrl origin (restrictToBaseOrigin is set)",
                        redact_url(&resolved)
                    ),
                ));
            }
        }
    }
    if let Some(query) = query.filter(|q| !q.is_empty()) {
        let mut pairs = resolved.query_pairs_mut();
        // Sorted so identical input always produces the identical URL.
        let mut entries: Vec<_> = query.iter().collect();
        entries.sort();
        for (k, v) in entries {
            pairs.append_pair(k, v);
        }
    }
    Ok(resolved)
}

fn is_idempotent(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE | Method::TRACE
    )
}

#[inline]
fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

/// `Retry-After` as delta-seconds (the HTTP-date form is not supported).
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

/// Header values may contain obs-text (bytes >= 0x80); decode them as Latin-1 like browsers do
/// instead of dropping the header.
fn header_value_string(v: &HeaderValue) -> String {
    match v.to_str() {
        Ok(s) => s.to_owned(),
        Err(_) => v.as_bytes().iter().map(|&b| char::from(b)).collect(),
    }
}

async fn read_body_limited(
    mut resp: reqwest::Response,
    max_bytes: Option<usize>,
    url: &Url,
) -> HttpResult<Vec<u8>> {
    if let (Some(limit), Some(len)) = (max_bytes, resp.content_length()) {
        if usize::try_from(len).map_or(true, |len| len > limit) {
            return Err(http_error(
                "HTTP_MAX_RESPONSE_BYTES",
                format!("Response Content-Length ({len}) exceeds maxResponseBytes limit ({limit})"),
            ));
        }
    }

    let initial_cap = resp
        .content_length()
        .map(|n| {
            usize::try_from(n)
                .unwrap_or(usize::MAX)
                .min(max_bytes.unwrap_or(usize::MAX))
                .min(1024 * 1024)
        })
        .unwrap_or(0);
    let mut out = Vec::with_capacity(initial_cap);

    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        let e = e.without_url();
        http_error(
            if e.is_timeout() {
                "HTTP_TIMEOUT"
            } else {
                "HTTP_BODY"
            },
            format!(
                "Failed to read HTTP response body: {} ({})",
                error_chain(&e),
                redact_url(url)
            ),
        )
    })? {
        if let Some(limit) = max_bytes {
            if out.len().saturating_add(chunk.len()) > limit {
                return Err(http_error(
                    "HTTP_MAX_RESPONSE_BYTES",
                    format!("Response body exceeds maxResponseBytes limit ({limit})"),
                ));
            }
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn backoff(cfg: &ClientConfig, attempt: u32, server_hint: Option<Duration>) -> Duration {
    let exponential = cfg
        .retry_delay_ms
        .saturating_mul(1u64 << (attempt - 1).min(6));
    let wait = server_hint.map_or(Duration::from_millis(exponential), |hint| {
        hint.max(Duration::from_millis(exponential))
    });
    wait.min(Duration::from_millis(cfg.max_retry_delay_ms))
}

async fn execute_request(
    client: &Client,
    cfg: &ClientConfig,
    spec: RequestSpec,
) -> HttpResult<RawResponse> {
    let may_retry_sent = is_idempotent(&spec.method) || cfg.retry_non_idempotent;
    let mut attempt: u32 = 0;
    loop {
        let mut builder = client.request(spec.method.clone(), spec.url.clone());
        if let Some(h) = &spec.headers {
            builder = builder.headers(h.clone());
        }
        if let Some(timeout) = spec.timeout {
            builder = builder.timeout(timeout);
        }
        if let Some(b) = &spec.body {
            builder = builder.body(b.clone());
        }

        match builder.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if attempt < spec.retries && may_retry_sent && is_retryable_status(status) {
                    attempt += 1;
                    let wait = backoff(cfg, attempt, retry_after(resp.headers()));
                    drop(resp);
                    tokio::time::sleep(wait).await;
                    continue;
                }

                let ok = resp.status().is_success();
                let final_url = resp.url().clone();
                let mut headers: HashMap<String, String> =
                    HashMap::with_capacity(resp.headers().len());
                let mut set_cookies = Vec::new();
                for (k, v) in resp.headers() {
                    let val = header_value_string(v);
                    if k == SET_COOKIE {
                        set_cookies.push(val);
                    } else {
                        headers
                            .entry(k.as_str().to_owned())
                            .and_modify(|existing| {
                                existing.push_str(", ");
                                existing.push_str(&val);
                            })
                            .or_insert(val);
                    }
                }

                let body = read_body_limited(resp, spec.max_bytes, &final_url).await?;
                return Ok(RawResponse {
                    status,
                    ok,
                    url: final_url.to_string(),
                    headers,
                    set_cookies,
                    body,
                });
            }
            Err(e) => {
                // A failed connect never reached the server, so any method may be retried.
                let safe_to_retry =
                    e.is_connect() || (may_retry_sent && (e.is_timeout() || e.is_request()));
                if attempt < spec.retries && safe_to_retry {
                    attempt += 1;
                    tokio::time::sleep(backoff(cfg, attempt, None)).await;
                    continue;
                }
                return Err(request_error(e, &spec.url));
            }
        }
    }
}

/// Run `fut`, but resolve to an `AbortError` as soon as the signal fires.
async fn with_abort<T>(
    fut: impl std::future::Future<Output = HttpResult<T>>,
    abort: Abort,
) -> HttpResult<T> {
    let Some(mut rx) = abort else {
        return fut.await;
    };
    futures::pin_mut!(fut);
    match future::select(fut.as_mut(), &mut rx).await {
        FutEither::Left((result, _)) => result,
        FutEither::Right((Ok(()), _)) => Err(aborted()),
        // The JS listener was dropped without firing: nothing can abort this request anymore.
        FutEither::Right((Err(_), _)) => fut.await,
    }
}

/// Hook an `AbortSignal` up to a oneshot channel. Returns a receiver that fires on abort.
fn watch_signal(env: &Env, signal: JsObject) -> HttpResult<oneshot::Receiver<()>> {
    let bad = || http_error("HTTP_INVALID_SIGNAL", "`signal` must be an AbortSignal");
    let (tx, rx) = oneshot::channel::<()>();
    let aborted_now = signal
        .get_named_property::<JsBoolean>("aborted")
        .and_then(|b| b.get_value())
        .map_err(|_| bad())?;
    if aborted_now {
        let _ = tx.send(());
        return Ok(rx);
    }
    let tx = Arc::new(Mutex::new(Some(tx)));
    let listener = env
        .create_function_from_closure("onAbort", move |ctx| {
            if let Some(tx) = tx.lock().ok().and_then(|mut g| g.take()) {
                let _ = tx.send(());
            }
            ctx.env.get_undefined()
        })
        .map_err(|e| http_error("HTTP_INVALID_SIGNAL", e.reason))?;
    let add: JsFunction = signal
        .get_named_property("addEventListener")
        .map_err(|_| bad())?;
    let mut once = env
        .create_object()
        .map_err(|e| http_error("HTTP_INVALID_SIGNAL", e.reason))?;
    once.set_named_property("once", true)
        .map_err(|e| http_error("HTTP_INVALID_SIGNAL", e.reason))?;
    let args: [JsUnknown; 3] = [
        env.create_string("abort")
            .map_err(|e| http_error("HTTP_INVALID_SIGNAL", e.reason))?
            .into_unknown(),
        listener.into_unknown(),
        once.into_unknown(),
    ];
    add.call(Some(&signal), &args).map_err(|_| bad())?;
    Ok(rx)
}

fn invalid_ca(e: impl std::fmt::Display) -> Error {
    Error::from_reason(format!("Invalid `ca` certificate: {e}"))
}

/// Pooled, multi-threaded HTTP/1.1 + HTTP/2 client backed by `reqwest`, `rustls`, and `tokio`.
/// TLS, compression (gzip/brotli/deflate/zstd), retries, JSON parsing, and connection pooling
/// all execute off Node's event loop across Tokio worker threads.
///
/// Failed calls reject with an `Error` carrying a `.code`: `HTTP_TIMEOUT`, `HTTP_CONNECT`,
/// `HTTP_REQUEST`, `HTTP_MAX_RESPONSE_BYTES`, `HTTP_JSON_PARSE` (with `.status`),
/// `HTTP_INVALID_URL`, `HTTP_ORIGIN_RESTRICTED`, `ABORT_ERR`, ... URLs in messages never include
/// credentials or query strings. Non-2xx statuses are not errors: check `ok` / `status`.
#[napi]
pub struct HttpClient {
    client: Client,
    cfg: ClientConfig,
}

impl HttpClient {
    fn prepare(
        &self,
        env: &Env,
        mut options: HttpRequestOptions,
    ) -> HttpResult<(RequestSpec, Abort)> {
        let method_str = options.method.as_deref().unwrap_or("GET");
        let method =
            Method::from_bytes(method_str.to_ascii_uppercase().as_bytes()).map_err(|e| {
                http_error(
                    "HTTP_INVALID_METHOD",
                    format!("Invalid HTTP method '{method_str}': {e}"),
                )
            })?;
        let url = resolve_url(&self.cfg, &options.url, options.query.as_ref())?;
        let headers = options.headers.as_ref().map(build_header_map).transpose()?;
        let body = match options.body_buffer.take() {
            Some(buf) => Some(Bytes::from(buf.to_vec())),
            None => options.body.take().map(Bytes::from),
        };
        let max_bytes = match options.max_response_bytes {
            Some(v) if v < 0 => {
                return Err(http_error(
                    "HTTP_PARAM",
                    "maxResponseBytes must be >= 0 (0 disables the limit)",
                ))
            }
            Some(0) => None,
            Some(v) => Some(v as usize),
            None => self.cfg.max_response_bytes,
        };
        let abort = options
            .signal
            .take()
            .map(|s| watch_signal(env, s))
            .transpose()?;
        Ok((
            RequestSpec {
                method,
                url,
                headers,
                body,
                timeout: options
                    .timeout_ms
                    .map(|t| Duration::from_millis(u64::from(t))),
                max_bytes,
                retries: options.retries.unwrap_or(self.cfg.retries),
            },
            abort,
        ))
    }

    /// Validate on the JS thread, then run on Tokio and resolve a promise with `finish(response)`.
    fn launch<T, F>(&self, env: &Env, options: HttpRequestOptions, finish: F) -> Result<JsObject>
    where
        T: Send + ToNapiValue + 'static,
        F: FnOnce(RawResponse) -> HttpResult<T> + Send + 'static,
    {
        let prepared = self.prepare(env, options);
        let client = self.client.clone();
        let cfg = self.cfg.clone();
        env.spawn_future(async move {
            let result = match prepared {
                Ok((spec, abort)) => with_abort(execute_request(&client, &cfg, spec), abort)
                    .await
                    .and_then(finish),
                Err(e) => Err(e),
            };
            Ok(Outcome::from(result))
        })
    }

    fn simple(
        &self,
        env: &Env,
        method: &str,
        url: String,
        headers: Option<HashMap<String, String>>,
        body: Option<Either<String, Buffer>>,
    ) -> Result<JsObject> {
        let mut options = HttpRequestOptions {
            method: Some(method.to_owned()),
            url,
            headers,
            ..Default::default()
        };
        match body {
            Some(Either::A(s)) => options.body = Some(s),
            Some(Either::B(b)) => options.body_buffer = Some(b),
            None => {}
        }
        self.launch(env, options, into_response)
    }
}

fn into_response(raw: RawResponse) -> HttpResult<HttpResponse> {
    Ok(HttpResponse {
        status: raw.status,
        ok: raw.ok,
        url: raw.url,
        headers: raw.headers,
        set_cookies: raw.set_cookies,
        body: Buffer::from(raw.body),
    })
}

fn into_json_response(raw: RawResponse) -> HttpResult<HttpJsonResponse> {
    let data = if raw.status == 204 || raw.body.iter().all(u8::is_ascii_whitespace) {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&raw.body).map_err(|e| {
            let url =
                Url::parse(&raw.url).map_or_else(|_| "<response>".to_owned(), |u| redact_url(&u));
            http_error(
                "HTTP_JSON_PARSE",
                format!(
                    "Failed to parse JSON response (HTTP {}) from {url}: {e}",
                    raw.status
                ),
            )
            .with_prop("status", raw.status.to_string())
        })?
    };
    Ok(HttpJsonResponse {
        status: raw.status,
        ok: raw.ok,
        url: raw.url,
        headers: raw.headers,
        set_cookies: raw.set_cookies,
        data,
    })
}

#[napi]
impl HttpClient {
    #[napi(constructor, catch_unwind)]
    pub fn new(options: Option<HttpClientOptions>) -> Result<Self> {
        let opts = options.as_ref();
        let timeout = opts
            .and_then(|o| o.timeout_ms)
            .map_or(DEFAULT_TIMEOUT_MS, u64::from);
        let connect_timeout = opts
            .and_then(|o| o.connect_timeout_ms)
            .map_or(DEFAULT_CONNECT_TIMEOUT_MS, u64::from);
        let pool_idle = opts
            .and_then(|o| o.pool_max_idle_per_host)
            .map_or(32, |v| v as usize);

        let max_response_bytes = match opts.and_then(|o| o.max_response_bytes) {
            Some(v) if v < 0 => {
                return Err(Error::from_reason(
                    "maxResponseBytes must be >= 0 (0 disables the limit)",
                ))
            }
            Some(0) => None,
            Some(v) => Some(v as usize),
            None => Some(DEFAULT_MAX_RESPONSE_BYTES),
        };

        let base_url = match opts.and_then(|o| o.base_url.as_deref()) {
            Some(raw) => {
                let normalized = if raw.ends_with('/') {
                    raw.to_owned()
                } else {
                    format!("{raw}/")
                };
                let parsed = Url::parse(&normalized)
                    .map_err(|e| Error::from_reason(format!("Invalid baseUrl: {e}")))?;
                Some(Arc::new(parsed))
            }
            None => None,
        };
        let restrict = opts
            .and_then(|o| o.restrict_to_base_origin)
            .unwrap_or(false);
        if restrict && base_url.is_none() {
            return Err(Error::from_reason("restrictToBaseOrigin requires baseUrl"));
        }

        let mut builder = Client::builder()
            .timeout(Duration::from_millis(timeout))
            .connect_timeout(Duration::from_millis(connect_timeout))
            .pool_max_idle_per_host(pool_idle)
            .tcp_nodelay(true);

        if opts.and_then(|o| o.follow_redirects) == Some(false) {
            builder = builder.redirect(redirect::Policy::none());
        } else if restrict {
            let origin = base_url.as_ref().map(|b| b.origin());
            builder = builder.redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if Some(attempt.url().origin()) == origin {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        }
        if let Some(ua) = opts.and_then(|o| o.user_agent.as_deref()) {
            builder = builder.user_agent(ua);
        }
        if let Some(headers) = opts.and_then(|o| o.headers.as_ref()) {
            builder = builder.default_headers(
                build_header_map(headers).map_err(|e| Error::from_reason(e.message))?,
            );
        }
        if let Some(proxy) = opts.and_then(|o| o.proxy.as_deref()) {
            let proxy = Proxy::all(proxy).map_err(|e| {
                Error::from_reason(format!("Invalid proxy URL: {}", e.without_url()))
            })?;
            builder = builder.proxy(proxy);
        }
        if let Some(pem) = opts.and_then(|o| o.ca.as_deref()) {
            let certs = Certificate::from_pem_bundle(pem.as_bytes()).map_err(invalid_ca)?;
            if certs.is_empty() {
                return Err(Error::from_reason(
                    "`ca` contains no PEM certificates (expected -----BEGIN CERTIFICATE-----)",
                ));
            }
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        if opts.and_then(|o| o.use_system_certs).unwrap_or(false) {
            let loaded = rustls_native_certs::load_native_certs();
            if loaded.certs.is_empty() {
                let why = loaded
                    .errors
                    .first()
                    .map_or_else(|| "none found".to_owned(), ToString::to_string);
                return Err(Error::from_reason(format!(
                    "Failed to load system certificates: {why}"
                )));
            }
            // Individual unparsable system certs are skipped, like every other TLS client does.
            for der in &loaded.certs {
                if let Ok(cert) = Certificate::from_der(der.as_ref()) {
                    builder = builder.add_root_certificate(cert);
                }
            }
        }

        let client = builder.build().map_err(|e| {
            Error::from_reason(format!("Failed to build HttpClient: {}", e.without_url()))
        })?;

        let cfg = ClientConfig {
            base_url,
            restrict_to_base_origin: restrict,
            max_response_bytes,
            retries: opts.and_then(|o| o.retries).unwrap_or(0),
            retry_non_idempotent: opts.and_then(|o| o.retry_non_idempotent).unwrap_or(false),
            retry_delay_ms: opts
                .and_then(|o| o.retry_delay_ms)
                .map_or(DEFAULT_RETRY_DELAY_MS, u64::from),
            max_retry_delay_ms: opts
                .and_then(|o| o.max_retry_delay_ms)
                .map_or(DEFAULT_MAX_RETRY_DELAY_MS, u64::from),
        };
        Ok(Self { client, cfg })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn request(&self, env: Env, options: HttpRequestOptions) -> Result<JsObject> {
        self.launch(&env, options, into_response)
    }

    /// Execute an HTTP request and parse the JSON response directly in Rust off Node's event loop.
    /// An empty body or `204` resolves with `data: null`; invalid JSON rejects with
    /// `HTTP_JSON_PARSE` and the HTTP status.
    #[napi(catch_unwind, ts_return_type = "Promise<HttpJsonResponse>")]
    pub fn request_json(&self, env: Env, options: HttpRequestOptions) -> Result<JsObject> {
        self.launch(&env, options, into_json_response)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn get(
        &self,
        env: Env,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        self.simple(&env, "GET", url, headers, None)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpJsonResponse>")]
    pub fn get_json(
        &self,
        env: Env,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        let options = HttpRequestOptions {
            url,
            headers,
            ..Default::default()
        };
        self.launch(&env, options, into_json_response)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn post(
        &self,
        env: Env,
        url: String,
        #[napi(ts_arg_type = "string | Buffer | undefined | null")] body: Option<
            Either<String, Buffer>,
        >,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        self.simple(&env, "POST", url, headers, body)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpJsonResponse>")]
    pub fn post_json(
        &self,
        env: Env,
        url: String,
        #[napi(ts_arg_type = "any")] body: Json,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        let mut headers = headers.unwrap_or_default();
        if !headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case(CONTENT_TYPE.as_str()))
        {
            headers.insert(
                CONTENT_TYPE.as_str().to_owned(),
                "application/json".to_owned(),
            );
        }
        let serialized = serde_json::to_string(&body.0).ok();
        let options = HttpRequestOptions {
            method: Some("POST".to_owned()),
            url,
            headers: Some(headers),
            body: serialized,
            ..Default::default()
        };
        self.launch(&env, options, into_json_response)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn put(
        &self,
        env: Env,
        url: String,
        #[napi(ts_arg_type = "string | Buffer | undefined | null")] body: Option<
            Either<String, Buffer>,
        >,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        self.simple(&env, "PUT", url, headers, body)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn patch(
        &self,
        env: Env,
        url: String,
        #[napi(ts_arg_type = "string | Buffer | undefined | null")] body: Option<
            Either<String, Buffer>,
        >,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        self.simple(&env, "PATCH", url, headers, body)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<HttpResponse>")]
    pub fn delete(
        &self,
        env: Env,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<JsObject> {
        self.simple(&env, "DELETE", url, headers, None)
    }

    /// Execute a batch of HTTP requests in parallel across Tokio's multi-threaded worker pool
    /// with bounded concurrency, preserving input order in the returned array. Each item can carry
    /// its own `signal`; failures are reported per item (`error`, `code`) and never reject the batch.
    #[napi(catch_unwind, ts_return_type = "Promise<Array<BatchItemResult>>")]
    pub fn request_batch(
        &self,
        env: Env,
        requests: Vec<HttpRequestOptions>,
        options: Option<BatchOptions>,
    ) -> Result<JsObject> {
        let concurrency = options
            .and_then(|o| o.concurrency)
            .map_or(DEFAULT_BATCH_CONCURRENCY, |c| c as usize)
            .clamp(1, MAX_BATCH_CONCURRENCY);

        let prepared: Vec<(usize, HttpResult<(RequestSpec, Abort)>)> = requests
            .into_iter()
            .enumerate()
            .map(|(idx, req)| (idx, self.prepare(&env, req)))
            .collect();
        let client = self.client.clone();
        let cfg = self.cfg.clone();

        env.spawn_future(async move {
            let mut results: Vec<BatchItemResult> = stream::iter(prepared)
                .map(|(idx, prepared)| {
                    let client = client.clone();
                    let cfg = cfg.clone();
                    async move {
                        let outcome = match prepared {
                            Ok((spec, abort)) => {
                                with_abort(execute_request(&client, &cfg, spec), abort).await
                            }
                            Err(e) => Err(e),
                        };
                        match outcome.and_then(into_response) {
                            Ok(response) => BatchItemResult {
                                index: idx as u32,
                                response: Some(response),
                                error: None,
                                code: None,
                            },
                            Err(e) => BatchItemResult {
                                index: idx as u32,
                                response: None,
                                error: Some(e.message),
                                code: Some(e.code),
                            },
                        }
                    }
                })
                .buffer_unordered(concurrency)
                .collect()
                .await;
            results.sort_unstable_by_key(|r| r.index);
            Ok(results)
        })
    }
}
