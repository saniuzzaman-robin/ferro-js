use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, SET_COOKIE};
use reqwest::{Client, Method, Url};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_BATCH_CONCURRENCY: usize = 32;
const MAX_BATCH_CONCURRENCY: usize = 1024;
const DEFAULT_RETRY_DELAY_MS: u64 = 200;

#[napi(object)]
pub struct HttpClientOptions {
    /// Base URL prepended to relative request paths (e.g. `"https://api.example.com"`).
    pub base_url: Option<String>,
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
    /// Maximum response body size in bytes (protects against OOM from huge responses).
    pub max_response_bytes: Option<i64>,
    /// Default number of automatic retries on network errors or 429/502/503/504 (default: 0).
    pub retries: Option<u32>,
    /// Base exponential backoff delay in ms between retries (default: 200).
    pub retry_delay_ms: Option<u32>,
}

#[napi(object)]
pub struct HttpRequestOptions {
    pub method: Option<String>,
    pub url: String,
    pub headers: Option<HashMap<String, String>>,
    /// Raw string or JSON body.
    pub body: Option<String>,
    /// Raw binary body (takes precedence over `body` if both are set).
    pub body_buffer: Option<Buffer>,
    /// Per-request timeout override in milliseconds.
    pub timeout_ms: Option<u32>,
    /// Per-request max response body bytes override.
    pub max_response_bytes: Option<i64>,
    /// Per-request retry count override.
    pub retries: Option<u32>,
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
}

#[derive(Clone)]
struct ClientConfig {
    base_url: Option<Arc<Url>>,
    max_response_bytes: Option<usize>,
    retries: u32,
    retry_delay_ms: u64,
}

fn build_header_map(headers: &HashMap<String, String>) -> Result<HeaderMap> {
    let mut map = HeaderMap::with_capacity(headers.len());
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| Error::from_reason(format!("Invalid header name '{k}': {e}")))?;
        let val = HeaderValue::from_str(v)
            .map_err(|e| Error::from_reason(format!("Invalid header value for '{k}': {e}")))?;
        map.insert(name, val);
    }
    Ok(map)
}

fn resolve_url(base_url: Option<&Url>, url: &str) -> Result<Url> {
    if url.is_empty() {
        return Err(Error::from_reason("Request URL cannot be empty"));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return Url::parse(url)
            .map_err(|e| Error::from_reason(format!("Invalid URL '{url}': {e}")));
    }
    match base_url {
        Some(base) => base
            .join(url)
            .map_err(|e| Error::from_reason(format!("Failed to join URL '{url}' with base: {e}"))),
        None => {
            Url::parse(url).map_err(|e| Error::from_reason(format!("Invalid URL '{url}': {e}")))
        }
    }
}

#[inline]
fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

async fn read_body_limited(
    mut resp: reqwest::Response,
    max_bytes: Option<usize>,
) -> Result<Vec<u8>> {
    if let (Some(limit), Some(len)) = (max_bytes, resp.content_length()) {
        if len as usize > limit {
            return Err(Error::from_reason(format!(
                "Response Content-Length ({len}) exceeds maxResponseBytes limit ({limit})"
            )));
        }
    }

    let initial_cap = resp
        .content_length()
        .map(|n| {
            (n as usize)
                .min(max_bytes.unwrap_or(usize::MAX))
                .min(1024 * 1024)
        })
        .unwrap_or(0);
    let mut out = Vec::with_capacity(initial_cap);

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| Error::from_reason(format!("Failed to read HTTP response body: {e}")))?
    {
        if let Some(limit) = max_bytes {
            if out.len().saturating_add(chunk.len()) > limit {
                return Err(Error::from_reason(format!(
                    "Response body exceeds maxResponseBytes limit ({limit})"
                )));
            }
        }
        out.extend_from_slice(&chunk);
    }

    Ok(out)
}

async fn execute_request_raw(
    client: &Client,
    cfg: &ClientConfig,
    req: HttpRequestOptions,
) -> Result<(
    u16,
    bool,
    String,
    HashMap<String, String>,
    Vec<String>,
    Vec<u8>,
)> {
    let method_str = req.method.as_deref().unwrap_or("GET");
    let method = Method::from_bytes(method_str.to_ascii_uppercase().as_bytes())
        .map_err(|e| Error::from_reason(format!("Invalid HTTP method '{method_str}': {e}")))?;

    let full_url = resolve_url(cfg.base_url.as_deref(), &req.url)?;
    let header_map = match &req.headers {
        Some(h) => Some(build_header_map(h)?),
        None => None,
    };

    let body_bytes: Option<Vec<u8>> = if let Some(buf) = req.body_buffer {
        Some(buf.to_vec())
    } else {
        req.body.map(String::into_bytes)
    };

    let max_bytes = match req.max_response_bytes {
        Some(v) if v > 0 => Some(v as usize),
        Some(_) => return Err(Error::from_reason("maxResponseBytes must be > 0")),
        None => cfg.max_response_bytes,
    };
    let max_retries = req.retries.unwrap_or(cfg.retries);

    let mut attempt: u32 = 0;
    loop {
        let mut builder = client.request(method.clone(), full_url.clone());
        if let Some(h) = &header_map {
            builder = builder.headers(h.clone());
        }
        if let Some(timeout) = req.timeout_ms {
            builder = builder.timeout(Duration::from_millis(u64::from(timeout)));
        }
        if let Some(b) = &body_bytes {
            builder = builder.body(b.clone());
        }

        match builder.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if attempt < max_retries && is_retryable_status(status) {
                    attempt += 1;
                    let delay = cfg
                        .retry_delay_ms
                        .saturating_mul(1u64 << (attempt - 1).min(6));
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    continue;
                }

                let ok = resp.status().is_success();
                let final_url = resp.url().to_string();

                let mut resp_headers: HashMap<String, String> =
                    HashMap::with_capacity(resp.headers().len());
                let mut set_cookies = Vec::new();

                for (k, v) in resp.headers() {
                    if let Ok(val) = v.to_str() {
                        if k == SET_COOKIE {
                            set_cookies.push(val.to_owned());
                        } else {
                            resp_headers
                                .entry(k.as_str().to_owned())
                                .and_modify(|existing| {
                                    existing.push_str(", ");
                                    existing.push_str(val);
                                })
                                .or_insert_with(|| val.to_owned());
                        }
                    }
                }

                let bytes = read_body_limited(resp, max_bytes).await?;
                return Ok((status, ok, final_url, resp_headers, set_cookies, bytes));
            }
            Err(e) => {
                if attempt < max_retries && (e.is_connect() || e.is_timeout() || e.is_request()) {
                    attempt += 1;
                    let delay = cfg
                        .retry_delay_ms
                        .saturating_mul(1u64 << (attempt - 1).min(6));
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    continue;
                }
                return Err(Error::from_reason(format!("HTTP request failed: {e}")));
            }
        }
    }
}

/// Pooled, multi-threaded HTTP/1.1 + HTTP/2 client backed by `reqwest`, `rustls`, and `tokio`.
/// TLS, compression (gzip/brotli/deflate/zstd), retries, JSON parsing, and connection pooling
/// all execute off Node's event loop across Tokio worker threads.
#[napi]
pub struct HttpClient {
    client: Client,
    cfg: ClientConfig,
}

#[napi]
impl HttpClient {
    #[napi(constructor, catch_unwind)]
    pub fn new(options: Option<HttpClientOptions>) -> Result<Self> {
        let timeout = options
            .as_ref()
            .and_then(|o| o.timeout_ms)
            .map(u64::from)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let connect_timeout = options
            .as_ref()
            .and_then(|o| o.connect_timeout_ms)
            .map(u64::from)
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS);
        let pool_idle = options
            .as_ref()
            .and_then(|o| o.pool_max_idle_per_host)
            .map(|v| v as usize)
            .unwrap_or(32);

        let max_response_bytes = match options.as_ref().and_then(|o| o.max_response_bytes) {
            Some(v) if v > 0 => Some(v as usize),
            Some(_) => return Err(Error::from_reason("maxResponseBytes must be > 0")),
            None => None,
        };

        let base_url = match options.as_ref().and_then(|o| o.base_url.as_deref()) {
            Some(raw) => {
                let normalized = if raw.ends_with('/') {
                    raw.to_owned()
                } else {
                    format!("{raw}/")
                };
                let parsed = Url::parse(&normalized)
                    .map_err(|e| Error::from_reason(format!("Invalid baseUrl '{raw}': {e}")))?;
                Some(Arc::new(parsed))
            }
            None => None,
        };

        let mut builder = Client::builder()
            .timeout(Duration::from_millis(timeout))
            .connect_timeout(Duration::from_millis(connect_timeout))
            .pool_max_idle_per_host(pool_idle)
            .tcp_nodelay(true);

        if let Some(false) = options.as_ref().and_then(|o| o.follow_redirects) {
            builder = builder.redirect(reqwest::redirect::Policy::none());
        }
        if let Some(ua) = options.as_ref().and_then(|o| o.user_agent.as_deref()) {
            builder = builder.user_agent(ua);
        }
        if let Some(headers) = options.as_ref().and_then(|o| o.headers.as_ref()) {
            builder = builder.default_headers(build_header_map(headers)?);
        }

        let client = builder
            .build()
            .map_err(|e| Error::from_reason(format!("Failed to build HttpClient: {e}")))?;

        let cfg = ClientConfig {
            base_url,
            max_response_bytes,
            retries: options.as_ref().and_then(|o| o.retries).unwrap_or(0),
            retry_delay_ms: options
                .as_ref()
                .and_then(|o| o.retry_delay_ms)
                .map(u64::from)
                .unwrap_or(DEFAULT_RETRY_DELAY_MS),
        };

        Ok(Self { client, cfg })
    }

    #[napi(catch_unwind)]
    pub async fn request(&self, options: HttpRequestOptions) -> Result<HttpResponse> {
        let (status, ok, url, headers, set_cookies, bytes) =
            execute_request_raw(&self.client, &self.cfg, options).await?;
        Ok(HttpResponse {
            status,
            ok,
            url,
            headers,
            set_cookies,
            body: Buffer::from(bytes),
        })
    }

    /// Execute an HTTP request and parse the JSON response directly in Rust off Node's event loop.
    #[napi(catch_unwind)]
    pub async fn request_json(&self, options: HttpRequestOptions) -> Result<HttpJsonResponse> {
        let (status, ok, url, headers, set_cookies, bytes) =
            execute_request_raw(&self.client, &self.cfg, options).await?;
        let data: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::from_reason(format!("Failed to parse JSON response: {e}")))?;
        Ok(HttpJsonResponse {
            status,
            ok,
            url,
            headers,
            set_cookies,
            data,
        })
    }

    #[napi(catch_unwind)]
    pub async fn get(
        &self,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpResponse> {
        self.request(HttpRequestOptions {
            method: Some("GET".to_owned()),
            url,
            headers,
            body: None,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn get_json(
        &self,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpJsonResponse> {
        self.request_json(HttpRequestOptions {
            method: Some("GET".to_owned()),
            url,
            headers,
            body: None,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn post(
        &self,
        url: String,
        body: Option<String>,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpResponse> {
        self.request(HttpRequestOptions {
            method: Some("POST".to_owned()),
            url,
            headers,
            body,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn post_json(
        &self,
        url: String,
        body: serde_json::Value,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpJsonResponse> {
        let mut merged = headers.unwrap_or_default();
        merged
            .entry("content-type".to_owned())
            .or_insert_with(|| "application/json".to_owned());
        let serialized = serde_json::to_string(&body)
            .map_err(|e| Error::from_reason(format!("Failed to serialize JSON body: {e}")))?;
        self.request_json(HttpRequestOptions {
            method: Some("POST".to_owned()),
            url,
            headers: Some(merged),
            body: Some(serialized),
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn put(
        &self,
        url: String,
        body: Option<String>,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpResponse> {
        self.request(HttpRequestOptions {
            method: Some("PUT".to_owned()),
            url,
            headers,
            body,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn patch(
        &self,
        url: String,
        body: Option<String>,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpResponse> {
        self.request(HttpRequestOptions {
            method: Some("PATCH".to_owned()),
            url,
            headers,
            body,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    #[napi(catch_unwind)]
    pub async fn delete(
        &self,
        url: String,
        headers: Option<HashMap<String, String>>,
    ) -> Result<HttpResponse> {
        self.request(HttpRequestOptions {
            method: Some("DELETE".to_owned()),
            url,
            headers,
            body: None,
            body_buffer: None,
            timeout_ms: None,
            max_response_bytes: None,
            retries: None,
        })
        .await
    }

    /// Execute a batch of HTTP requests in parallel across Tokio's multi-threaded worker pool
    /// with bounded concurrency, preserving input order in the returned array.
    #[napi(catch_unwind)]
    pub async fn request_batch(
        &self,
        requests: Vec<HttpRequestOptions>,
        options: Option<BatchOptions>,
    ) -> Result<Vec<BatchItemResult>> {
        let concurrency = options
            .and_then(|o| o.concurrency)
            .map(|c| c as usize)
            .unwrap_or(DEFAULT_BATCH_CONCURRENCY)
            .clamp(1, MAX_BATCH_CONCURRENCY);

        let client = self.client.clone();
        let cfg = self.cfg.clone();

        let mut results: Vec<BatchItemResult> = stream::iter(requests.into_iter().enumerate())
            .map(|(idx, req)| {
                let client = client.clone();
                let cfg = cfg.clone();
                async move {
                    match execute_request_raw(&client, &cfg, req).await {
                        Ok((status, ok, url, headers, set_cookies, bytes)) => BatchItemResult {
                            index: idx as u32,
                            response: Some(HttpResponse {
                                status,
                                ok,
                                url,
                                headers,
                                set_cookies,
                                body: Buffer::from(bytes),
                            }),
                            error: None,
                        },
                        Err(err) => BatchItemResult {
                            index: idx as u32,
                            response: None,
                            error: Some(err.reason),
                        },
                    }
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;

        results.sort_unstable_by_key(|r| r.index);
        Ok(results)
    }
}
