use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_BATCH_CONCURRENCY: usize = 32;
const MAX_BATCH_CONCURRENCY: usize = 1024;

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
}

#[napi(object)]
pub struct HttpResponse {
    pub status: u16,
    pub ok: bool,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: Buffer,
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

fn resolve_url(base_url: Option<&str>, url: &str) -> String {
    match base_url {
        Some(base) if !url.starts_with("http://") && !url.starts_with("https://") => {
            let trimmed_base = base.trim_end_matches('/');
            let trimmed_path = url.trim_start_matches('/');
            format!("{trimmed_base}/{trimmed_path}")
        }
        _ => url.to_owned(),
    }
}

async fn execute_request(
    client: &Client,
    base_url: Option<&str>,
    req: HttpRequestOptions,
) -> Result<HttpResponse> {
    let method_str = req.method.as_deref().unwrap_or("GET");
    let method = Method::from_bytes(method_str.to_ascii_uppercase().as_bytes())
        .map_err(|e| Error::from_reason(format!("Invalid HTTP method '{method_str}': {e}")))?;

    let full_url = resolve_url(base_url, &req.url);
    let mut builder = client.request(method, &full_url);

    if let Some(headers) = &req.headers {
        builder = builder.headers(build_header_map(headers)?);
    }
    if let Some(timeout) = req.timeout_ms {
        builder = builder.timeout(Duration::from_millis(u64::from(timeout)));
    }
    if let Some(buf) = req.body_buffer {
        builder = builder.body(buf.to_vec());
    } else if let Some(text) = req.body {
        builder = builder.body(text);
    }

    let resp = builder
        .send()
        .await
        .map_err(|e| Error::from_reason(format!("HTTP request failed: {e}")))?;

    let status = resp.status().as_u16();
    let ok = resp.status().is_success();
    let final_url = resp.url().to_string();

    let mut resp_headers = HashMap::with_capacity(resp.headers().len());
    for (k, v) in resp.headers() {
        if let Ok(val) = v.to_str() {
            resp_headers.insert(k.as_str().to_owned(), val.to_owned());
        }
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| Error::from_reason(format!("Failed to read HTTP response body: {e}")))?;

    Ok(HttpResponse {
        status,
        ok,
        url: final_url,
        headers: resp_headers,
        body: Buffer::from(bytes.as_ref()),
    })
}

/// Pooled, multi-threaded HTTP/1.1 + HTTP/2 client backed by `reqwest`, `rustls`, and `tokio`.
/// All TLS, decompression (gzip/brotli/deflate/zstd), and connection pooling run off Node's event loop.
#[napi]
pub struct HttpClient {
    client: Client,
    base_url: Option<Arc<String>>,
}

#[napi]
impl HttpClient {
    #[napi(constructor)]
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

        let mut builder = Client::builder()
            .timeout(Duration::from_millis(timeout))
            .connect_timeout(Duration::from_millis(connect_timeout))
            .pool_max_idle_per_host(pool_idle);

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

        let base_url = options.and_then(|o| o.base_url).map(Arc::new);

        Ok(Self { client, base_url })
    }

    /// Send a single HTTP request on Tokio's thread pool.
    #[napi]
    pub async fn request(&self, options: HttpRequestOptions) -> Result<HttpResponse> {
        execute_request(&self.client, self.base_url.as_deref().map(String::as_str), options).await
    }

    /// Convenience GET request.
    #[napi]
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
        })
        .await
    }

    /// Convenience POST request with a string/JSON body.
    #[napi]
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
        })
        .await
    }

    /// Execute a batch of HTTP requests in parallel across Tokio's multi-threaded worker pool
    /// with bounded concurrency, preserving input order in the returned array.
    #[napi]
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

        let total = requests.len();
        let client = self.client.clone();
        let base_url = self.base_url.clone();

        let mut results: Vec<BatchItemResult> = stream::iter(requests.into_iter().enumerate())
            .map(|(idx, req)| {
                let client = client.clone();
                let base_url = base_url.clone();
                async move {
                    match execute_request(&client, base_url.as_deref().map(String::as_str), req).await
                    {
                        Ok(response) => BatchItemResult {
                            index: idx as u32,
                            response: Some(response),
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
        debug_assert_eq!(results.len(), total);
        Ok(results)
    }
}
