//! A caching HTTP client shared by every provider. Owned by stream S3.
//!
//! `CachedClient` sends conditional GETs (`If-None-Match`, `If-Modified-Since`) from an
//! [`HttpCache`], tracks rate-limit headers and refuses to send while paused. The wire is
//! behind [`HttpTransport`] so tests swap in a fake and never touch the network.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use pabrica_core::{RateState, Timestamp};
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;

pub use pabrica_store::{CacheEntry, HttpCache};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("status {status}: {body}")]
    Status { status: u16, body: String },
    /// 401: the token is missing, wrong or expired.
    #[error("sign-in failed")]
    Auth,
    /// The server asked us to wait, or we are still inside a pause it asked for.
    #[error("rate limited until {until:?}")]
    RateLimited { until: Option<Timestamp> },
    #[error("request failed: {0}")]
    Transport(String),
    #[error("bad response: {0}")]
    Decode(String),
    #[error("bad client setup: {0}")]
    Setup(String),
}

/// Sends one request. The real one is [`ReqwestTransport`]; tests use a fake.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError>;

    /// Sends without following redirects and fails once the body passes `max_bytes`.
    async fn send_raw(
        &self,
        req: HttpRequest,
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        let resp = self.send(req).await?;
        if resp.body.len() > max_bytes {
            return Err(too_large(max_bytes));
        }
        Ok(resp)
    }
}

fn too_large(max_bytes: usize) -> HttpError {
    HttpError::Decode(format!("the body is over {max_bytes} bytes"))
}

#[derive(Clone, Debug)]
pub struct TransportOptions {
    pub user_agent: String,
    pub timeout: Duration,
    /// Extra PEM roots for a private certificate authority (on-prem ADO, self-hosted GitLab).
    pub ca_file: Option<PathBuf>,
}

impl Default for TransportOptions {
    fn default() -> Self {
        Self {
            user_agent: concat!("pabrica/", env!("CARGO_PKG_VERSION")).into(),
            timeout: Duration::from_secs(30),
            ca_file: None,
        }
    }
}

pub struct ReqwestTransport {
    client: reqwest::Client,
    /// Follows no redirects, so the caller decides which host sees the token.
    raw: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new(opts: &TransportOptions) -> Result<Self, HttpError> {
        let build = |redirects: reqwest::redirect::Policy| {
            let mut builder = reqwest::Client::builder()
                .user_agent(opts.user_agent.clone())
                .timeout(opts.timeout)
                .redirect(redirects);
            if let Some(path) = &opts.ca_file {
                let pem = std::fs::read(path)
                    .map_err(|e| HttpError::Setup(format!("{}: {e}", path.display())))?;
                let certs = reqwest::Certificate::from_pem_bundle(&pem)
                    .map_err(|e| HttpError::Setup(format!("{}: {e}", path.display())))?;
                builder = builder.tls_certs_merge(certs);
            }
            builder.build().map_err(|e| HttpError::Setup(e.to_string()))
        };
        Ok(Self {
            client: build(reqwest::redirect::Policy::default())?,
            raw: build(reqwest::redirect::Policy::none())?,
        })
    }

    async fn exchange(
        client: &reqwest::Client,
        req: HttpRequest,
        max_bytes: Option<usize>,
    ) -> Result<HttpResponse, HttpError> {
        let method = match req.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let mut rb = client.request(method, &req.url);
        for (k, v) in &req.headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        if let Some(body) = req.body {
            rb = rb.body(body);
        }
        let mut resp = rb
            .send()
            .await
            .map_err(|e| HttpError::Transport(e.to_string()))?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect();
        let transport = |e: reqwest::Error| HttpError::Transport(e.to_string());
        let body = match max_bytes {
            None => resp.bytes().await.map_err(transport)?.to_vec(),
            Some(max) => {
                if resp.content_length().is_some_and(|n| n > max as u64) {
                    return Err(too_large(max));
                }
                let mut body = Vec::new();
                while let Some(chunk) = resp.chunk().await.map_err(transport)? {
                    body.extend_from_slice(&chunk);
                    if body.len() > max {
                        return Err(too_large(max));
                    }
                }
                body
            }
        };
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[async_trait]
impl HttpTransport for ReqwestTransport {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        Self::exchange(&self.client, req, None).await
    }

    async fn send_raw(
        &self,
        req: HttpRequest,
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        Self::exchange(&self.raw, req, Some(max_bytes)).await
    }
}

/// How requests prove who we are. The secret never appears in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    None,
    /// `Authorization: Bearer <token>` (GitHub).
    Bearer(String),
    /// HTTP Basic (ADO sends a PAT with an empty user name).
    Basic {
        user: String,
        password: String,
    },
    /// A custom header, e.g. GitLab's `PRIVATE-TOKEN`.
    Header {
        name: String,
        value: String,
    },
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Auth::None => "None",
            Auth::Bearer(_) => "Bearer(***)",
            Auth::Basic { .. } => "Basic(***)",
            Auth::Header { .. } => "Header(***)",
        };
        f.write_str(kind)
    }
}

impl Auth {
    fn header(&self) -> Option<(String, String)> {
        match self {
            Auth::None => None,
            Auth::Bearer(t) => Some(("Authorization".into(), format!("Bearer {t}"))),
            Auth::Basic { user, password } => Some((
                "Authorization".into(),
                format!("Basic {}", base64(format!("{user}:{password}").as_bytes())),
            )),
            Auth::Header { name, value } => Some((name.clone(), value.clone())),
        }
    }
}

/// A GET that may be answered from cache.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl CachedRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cached<T> {
    pub value: T,
    /// True when the server said 304 (or we never asked), so the body is the stored one.
    pub from_cache: bool,
    pub fetched_at: Timestamp,
    /// Headers of the response that produced this value; empty when served without a request.
    pub headers: Vec<(String, String)>,
}

impl<T> Cached<T> {
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

/// The rate-limit view: one bucket per `x-ratelimit-resource` (GitHub has core, graphql,
/// search), and one pause that holds every request.
#[derive(Default)]
struct RateBook {
    buckets: HashMap<String, RateState>,
    paused_until: Option<Timestamp>,
}

impl RateBook {
    /// The tightest bucket, with the pause folded in.
    fn view(&self) -> RateState {
        let mut out = self
            .buckets
            .values()
            .min_by(|a, b| fraction(a).total_cmp(&fraction(b)))
            .cloned()
            .unwrap_or_default();
        out.paused_until = self.paused_until;
        out
    }
}

/// Remaining quota as 0.0..=1.0; unknown counts as full.
pub fn fraction(r: &RateState) -> f64 {
    match (r.remaining, r.limit) {
        (Some(rem), Some(lim)) if lim > 0 => f64::from(rem) / f64::from(lim),
        _ => 1.0,
    }
}

pub struct CachedClient {
    transport: Arc<dyn HttpTransport>,
    cache: Arc<dyn HttpCache>,
    auth: Auth,
    /// Prefix for cache keys, so two accounts on one host never share entries.
    namespace: String,
    default_headers: Vec<(String, String)>,
    rate: Mutex<RateBook>,
    limit: Option<Semaphore>,
}

impl CachedClient {
    pub fn new(
        transport: Arc<dyn HttpTransport>,
        cache: Arc<dyn HttpCache>,
        auth: Auth,
        namespace: impl Into<String>,
    ) -> Self {
        Self {
            transport,
            cache,
            auth,
            namespace: namespace.into(),
            default_headers: Vec::new(),
            rate: Mutex::new(RateBook::default()),
            limit: None,
        }
    }

    /// A header sent on every request, e.g. `Accept`.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.default_headers.push((name.into(), value.into()));
        self
    }

    /// Caps requests in flight at once (ADO asks for two).
    pub fn with_max_concurrent(mut self, n: usize) -> Self {
        self.limit = Some(Semaphore::new(n.max(1)));
        self
    }

    pub fn rate(&self) -> RateState {
        self.rate.lock().map(|r| r.view()).unwrap_or_default()
    }

    fn cache_key(&self, url: &str) -> String {
        format!("{} {url}", self.namespace)
    }

    /// GET with `If-None-Match` / `If-Modified-Since` from the cache. On 304 returns the cached body.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        req: CachedRequest,
    ) -> Result<Cached<T>, HttpError> {
        let key = self.cache_key(&req.url);
        let stored = self.cache.get(&key);
        let mut headers = req.headers;
        if let Some(entry) = &stored {
            if let Some(etag) = &entry.etag {
                headers.push(("If-None-Match".into(), etag.clone()));
            }
            if let Some(lm) = &entry.last_modified {
                headers.push(("If-Modified-Since".into(), lm.clone()));
            }
        }
        let resp = self.exchange(Method::Get, &req.url, headers, None).await?;
        let now = Utc::now();
        if resp.status == 304 {
            let Some(mut entry) = stored else {
                return Err(HttpError::Status {
                    status: 304,
                    body: "not modified, but nothing cached".into(),
                });
            };
            entry.fetched_at = now;
            let value = decode(&entry.body)?;
            self.cache.put(&key, entry);
            return Ok(Cached {
                value,
                from_cache: true,
                fetched_at: now,
                headers: resp.headers,
            });
        }
        let resp = check(resp)?;
        let value = decode(&resp.body)?;
        let etag = resp.header("etag").map(str::to_owned);
        let last_modified = resp.header("last-modified").map(str::to_owned);
        if etag.is_some() || last_modified.is_some() {
            self.cache.put(
                &key,
                CacheEntry {
                    etag,
                    last_modified,
                    body: resp.body,
                    fetched_at: now,
                },
            );
        }
        Ok(Cached {
            value,
            from_cache: false,
            fetched_at: now,
            headers: resp.headers,
        })
    }

    /// GETs a list and the pages after it, at most `max_pages`. The `Link` header's `rel="next"`
    /// leads on; a 304 may drop that header, so a full cached page then leads to `page=N+1`.
    pub async fn get_pages<T: DeserializeOwned>(
        &self,
        url: &str,
        per_page: usize,
        max_pages: usize,
    ) -> Result<Vec<T>, HttpError> {
        let mut out = Vec::new();
        let mut next = Some(url.to_owned());
        for page in 1..=max_pages.max(1) {
            let Some(u) = next.take() else { break };
            let got = self.get_json::<Vec<T>>(CachedRequest::new(u)).await?;
            let full = got.from_cache && got.value.len() >= per_page;
            next = got.header("link").and_then(next_link).or_else(|| {
                let sep = if url.contains('?') { '&' } else { '?' };
                full.then(|| format!("{url}{sep}page={}", page + 1))
            });
            out.extend(got.value);
        }
        if next.is_some() {
            tracing::debug!(url, max_pages, "list cut at the page cap");
        }
        Ok(out)
    }

    /// The stored body for `url`, without any request.
    pub fn cached_json<T: DeserializeOwned>(&self, url: &str) -> Option<Cached<T>> {
        let entry = self.cache.get(&self.cache_key(url))?;
        Some(Cached {
            value: decode(&entry.body).ok()?,
            from_cache: true,
            fetched_at: entry.fetched_at,
            headers: Vec::new(),
        })
    }

    /// Stores a value the provider built itself (e.g. a GraphQL detail) under `key`.
    pub fn remember<T: serde::Serialize>(&self, key: &str, value: &T) {
        if let Ok(body) = serde_json::to_vec(value) {
            self.cache.put(
                &self.cache_key(key),
                CacheEntry {
                    etag: None,
                    last_modified: None,
                    body,
                    fetched_at: Utc::now(),
                },
            );
        }
    }

    /// A non-cached request with an optional JSON body, decoded as JSON.
    pub async fn send_json<T: DeserializeOwned>(
        &self,
        method: Method,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T, HttpError> {
        let resp = self.send(method, url, body).await?;
        decode(&resp.body)
    }

    /// A non-cached request; any non-2xx status is an error.
    pub async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<HttpResponse, HttpError> {
        let mut headers = Vec::new();
        let bytes = match body {
            Some(b) => {
                headers.push(("Content-Type".into(), "application/json".into()));
                Some(serde_json::to_vec(b).map_err(|e| HttpError::Decode(e.to_string()))?)
            }
            None => None,
        };
        check(self.exchange(method, url, headers, bytes).await?)
    }

    /// Sends one request: honours a pause, adds auth, records rate headers.
    async fn exchange(
        &self,
        method: Method,
        url: &str,
        extra: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse, HttpError> {
        if let Some(until) = self.paused() {
            return Err(HttpError::RateLimited { until: Some(until) });
        }
        let _permit = match &self.limit {
            Some(s) => Some(
                s.acquire()
                    .await
                    .map_err(|e| HttpError::Transport(e.to_string()))?,
            ),
            None => None,
        };
        let mut headers = self.default_headers.clone();
        headers.extend(self.auth.header());
        headers.extend(extra);
        let resp = self
            .transport
            .send(HttpRequest {
                method,
                url: url.to_owned(),
                headers,
                body,
            })
            .await?;
        self.observe(&resp)
    }

    /// GETs an image from `url`, following up to five redirects by hand. The token goes only
    /// to `hosts.signed_in`; any other hop is sent without it. Bodies are capped at
    /// [`MAX_IMAGE_BYTES`] and cached by URL, since attachment URLs never change content.
    pub async fn get_image(
        &self,
        url: &str,
        hosts: &ImageHosts,
    ) -> Result<FetchedImage, HttpError> {
        let mut next = url::Url::parse(url).map_err(|e| HttpError::Setup(format!("{url}: {e}")))?;
        if !hosts.allows(&next) {
            return Err(HttpError::Setup(format!(
                "{} is not this account's host",
                next.host_str().unwrap_or("?")
            )));
        }
        let key = self.cache_key(&format!("image {url}"));
        if let Some(entry) = self.cache.get(&key)
            && let Some(img) = FetchedImage::sniffed(entry.body)
        {
            return Ok(img);
        }
        for _ in 0..=5 {
            if !matches!(next.scheme(), "https" | "http") {
                return Err(HttpError::Setup(format!("{next}: not a web address")));
            }
            let resp = self.image_hop(next.as_str(), hosts.signs(&next)).await?;
            if (300..400).contains(&resp.status)
                && let Some(loc) = resp.header("location")
            {
                next = next
                    .join(loc)
                    .map_err(|e| HttpError::Decode(format!("redirect {loc}: {e}")))?;
                continue;
            }
            let resp = check(resp)?;
            let img = FetchedImage::sniffed(resp.body)
                .ok_or_else(|| HttpError::Decode(format!("{url} is not an image")))?;
            self.cache.put(
                &key,
                CacheEntry {
                    etag: None,
                    last_modified: None,
                    body: img.bytes.clone(),
                    fetched_at: Utc::now(),
                },
            );
            return Ok(img);
        }
        Err(HttpError::Transport(format!("{url}: too many redirects")))
    }

    async fn image_hop(&self, url: &str, sign: bool) -> Result<HttpResponse, HttpError> {
        if let Some(until) = self.paused() {
            return Err(HttpError::RateLimited { until: Some(until) });
        }
        let _permit = match &self.limit {
            Some(s) => Some(
                s.acquire()
                    .await
                    .map_err(|e| HttpError::Transport(e.to_string()))?,
            ),
            None => None,
        };
        let mut headers = vec![("Accept".to_owned(), "image/*,*/*;q=0.5".to_owned())];
        if sign {
            headers.extend(self.auth.header());
        }
        let req = HttpRequest {
            method: Method::Get,
            url: url.to_owned(),
            headers,
            body: None,
        };
        let resp = self.transport.send_raw(req, MAX_IMAGE_BYTES).await?;
        if sign { self.observe(&resp) } else { Ok(resp) }
    }

    fn paused(&self) -> Option<Timestamp> {
        let mut book = self.rate.lock().ok()?;
        match book.paused_until {
            Some(t) if t > Utc::now() => Some(t),
            Some(_) => {
                book.paused_until = None;
                None
            }
            None => None,
        }
    }

    /// Records rate headers; turns a throttling response into `RateLimited` and a pause.
    fn observe(&self, resp: &HttpResponse) -> Result<HttpResponse, HttpError> {
        let now = Utc::now();
        let seen = parse_rate(resp);
        let throttled = resp.status == 429
            || (resp.status == 403
                && (resp.header("retry-after").is_some()
                    || seen.as_ref().and_then(|r| r.remaining) == Some(0)));
        let mut until = None;
        if let Ok(mut book) = self.rate.lock() {
            if let Some(state) = seen.clone() {
                let resource = resp
                    .header("x-ratelimit-resource")
                    .unwrap_or("default")
                    .to_owned();
                book.buckets.insert(resource, state);
            }
            if throttled {
                let t = retry_after(resp, now)
                    .or_else(|| seen.as_ref().and_then(|r| r.reset_at))
                    .filter(|t| *t > now)
                    .unwrap_or(now + chrono::Duration::seconds(60));
                book.paused_until = Some(t);
                until = Some(t);
            }
        }
        if throttled {
            tracing::warn!(status = resp.status, ?until, "rate limited; pausing");
            return Err(HttpError::RateLimited { until });
        }
        Ok(resp.clone())
    }
}

/// Images larger than this are refused (10 MB).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Which hosts a provider's images may come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageHosts {
    /// `host` or `host:port` of the provider's own roots. Only these get the token.
    pub signed_in: Vec<String>,
    /// Host suffixes fetched without the token, e.g. `.githubusercontent.com`.
    pub anonymous: Vec<String>,
}

impl ImageHosts {
    /// The hosts of these root URLs, e.g. the API and web roots.
    pub fn roots(roots: &[&str]) -> Self {
        Self {
            signed_in: roots
                .iter()
                .filter_map(|r| url::Url::parse(r).ok().as_ref().and_then(authority))
                .collect(),
            anonymous: Vec::new(),
        }
    }

    pub fn anonymous(mut self, suffix: &str) -> Self {
        self.anonymous.push(suffix.to_owned());
        self
    }

    pub fn signs(&self, url: &url::Url) -> bool {
        authority(url).is_some_and(|a| self.signed_in.contains(&a))
    }

    pub fn allows(&self, url: &url::Url) -> bool {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        self.signs(url)
            || self
                .anonymous
                .iter()
                .any(|s| host.ends_with(s.as_str()) || Some(host.as_str()) == s.strip_prefix('.'))
    }
}

/// `host` or `host:port`, lower case, with the scheme's default port left out.
fn authority(url: &url::Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedImage {
    /// Read from the bytes, not the response header.
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

impl FetchedImage {
    /// `None` unless the bytes are an image (a sign-in page comes back as HTML).
    pub fn sniffed(bytes: Vec<u8>) -> Option<Self> {
        let b = bytes.as_slice();
        let head = String::from_utf8_lossy(&b[..b.len().min(512)]).to_ascii_lowercase();
        let content_type = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "image/jpeg"
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            "image/gif"
        } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
            "image/webp"
        } else if b.starts_with(b"BM") {
            "image/bmp"
        } else if head.trim_start().starts_with("<svg")
            || (head.trim_start().starts_with("<?xml") && head.contains("<svg"))
        {
            "image/svg+xml"
        } else {
            return None;
        };
        Some(Self {
            content_type,
            bytes,
        })
    }
}

/// The `rel="next"` URL of a `Link` header (GitHub and GitLab both send one).
pub fn next_link(link: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| p.trim() == "rel=\"next\"")
            .then(|| {
                url.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_owned()
            })
    })
}

fn check(resp: HttpResponse) -> Result<HttpResponse, HttpError> {
    match resp.status {
        s if (200..300).contains(&s) => Ok(resp),
        401 => Err(HttpError::Auth),
        status => Err(HttpError::Status {
            status,
            body: String::from_utf8_lossy(&resp.body)
                .chars()
                .take(500)
                .collect(),
        }),
    }
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, HttpError> {
    // An empty 2xx body (e.g. 204) decodes as JSON null.
    let body: &[u8] = if body.is_empty() { b"null" } else { body };
    serde_json::from_slice(body).map_err(|e| HttpError::Decode(e.to_string()))
}

/// Reads `x-ratelimit-*` (GitHub) or `ratelimit-*` (GitLab) headers.
pub fn parse_rate(resp: &HttpResponse) -> Option<RateState> {
    let get = |name: &str| {
        resp.header(&format!("x-ratelimit-{name}"))
            .or_else(|| resp.header(&format!("ratelimit-{name}")))
    };
    let remaining = get("remaining").and_then(|v| v.trim().parse().ok());
    let limit = get("limit").and_then(|v| v.trim().parse().ok());
    let reset_at = get("reset")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0));
    (remaining.is_some() || limit.is_some()).then_some(RateState {
        remaining,
        limit,
        reset_at,
        paused_until: None,
    })
}

/// `Retry-After` as seconds or an HTTP date.
fn retry_after(resp: &HttpResponse, now: Timestamp) -> Option<Timestamp> {
    let v = resp.header("retry-after")?.trim();
    if let Ok(secs) = v.parse::<i64>() {
        return Some(now + chrono::Duration::seconds(secs));
    }
    chrono::DateTime::parse_from_rfc2822(v)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// An `HttpCache` in memory, for tests and until the store backs it.
#[derive(Default)]
pub struct MemoryCache {
    entries: Mutex<HashMap<String, CacheEntry>>,
}

impl MemoryCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl HttpCache for MemoryCache {
    fn get(&self, key: &str) -> Option<CacheEntry> {
        self.entries.lock().ok()?.get(key).cloned()
    }

    fn put(&self, key: &str, entry: CacheEntry) {
        if let Ok(mut m) = self.entries.lock() {
            m.insert(key.to_owned(), entry);
        }
    }
}

/// A scripted transport for tests in this crate (GitHub, ADO, GitLab).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::collections::VecDeque;

    struct Route {
        method: Method,
        url: String,
        replies: VecDeque<HttpResponse>,
    }

    /// Answers by exact method and URL. Replies queue up; the last one repeats.
    #[derive(Default)]
    pub struct FakeTransport {
        routes: Mutex<Vec<Route>>,
        log: Mutex<Vec<HttpRequest>>,
    }

    impl FakeTransport {
        pub fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }

        pub fn on(&self, method: Method, url: &str, reply: HttpResponse) -> &Self {
            let mut routes = self.routes.lock().unwrap();
            match routes
                .iter_mut()
                .find(|r| r.method == method && r.url == url)
            {
                Some(r) => r.replies.push_back(reply),
                None => routes.push(Route {
                    method,
                    url: url.to_owned(),
                    replies: VecDeque::from([reply]),
                }),
            }
            self
        }

        pub fn requests(&self) -> Vec<HttpRequest> {
            self.log.lock().unwrap().clone()
        }

        pub fn count(&self, method: Method, url: &str) -> usize {
            self.requests()
                .iter()
                .filter(|r| r.method == method && r.url == url)
                .count()
        }
    }

    #[async_trait]
    impl HttpTransport for FakeTransport {
        async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
            self.log.lock().unwrap().push(req.clone());
            let mut routes = self.routes.lock().unwrap();
            let route = routes
                .iter_mut()
                .find(|r| r.method == req.method && r.url == req.url)
                .ok_or_else(|| {
                    HttpError::Transport(format!("no fake route for {:?} {}", req.method, req.url))
                })?;
            Ok(if route.replies.len() > 1 {
                route.replies.pop_front().unwrap()
            } else {
                route.replies[0].clone()
            })
        }
    }

    pub fn json(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn with(mut resp: HttpResponse, name: &str, value: &str) -> HttpResponse {
        resp.headers.push((name.into(), value.into()));
        resp
    }

    pub fn not_modified() -> HttpResponse {
        HttpResponse {
            status: 304,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    const URL: &str = "https://api.example.com/thing";

    fn client(fake: Arc<FakeTransport>) -> CachedClient {
        CachedClient::new(
            fake,
            Arc::new(MemoryCache::new()),
            Auth::Bearer("t0k".into()),
            "test",
        )
    }

    #[test]
    fn next_link_finds_the_next_page() {
        let link = r#"<https://h/x?page=1>; rel="prev", <https://h/x?page=3>; rel="next", <https://h/x?page=9>; rel="last""#;
        assert_eq!(next_link(link).as_deref(), Some("https://h/x?page=3"));
        assert_eq!(next_link(r#"<https://h/x?page=1>; rel="first""#), None);
    }

    #[tokio::test]
    async fn get_pages_follows_links_up_to_the_cap() {
        let fake = FakeTransport::new();
        let p2 = "https://api.example.com/thing?per_page=2&page=2";
        let p3 = "https://api.example.com/thing?per_page=2&page=3";
        let first = "https://api.example.com/thing?per_page=2";
        let link = |u: &str| format!("<{u}>; rel=\"next\"");
        fake.on(
            Method::Get,
            first,
            with(json(200, "[1,2]"), "Link", &link(p2)),
        )
        .on(Method::Get, p2, with(json(200, "[3,4]"), "Link", &link(p3)))
        .on(Method::Get, p3, json(200, "[5]"));
        let c = client(fake.clone());
        let all: Vec<u32> = c.get_pages(first, 2, 10).await.unwrap();
        assert_eq!(all, vec![1, 2, 3, 4, 5]);
        let capped: Vec<u32> = c.get_pages(first, 2, 2).await.unwrap();
        assert_eq!(capped, vec![1, 2, 3, 4]);
        assert_eq!(
            fake.count(Method::Get, p3),
            1,
            "the cap stops before page 3"
        );
    }

    #[tokio::test]
    async fn get_pages_makes_one_call_for_a_short_list() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, URL, json(200, "[1,2,3]"));
        let c = client(fake.clone());
        let all: Vec<u32> = c.get_pages(URL, 100, 10).await.unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(fake.requests().len(), 1);
    }

    #[tokio::test]
    async fn get_pages_goes_on_by_page_number_when_a_304_drops_the_link() {
        let fake = FakeTransport::new();
        let first = "https://api.example.com/thing?per_page=2";
        let p2 = "https://api.example.com/thing?per_page=2&page=2";
        let page1 = with(json(200, "[1,2]"), "ETag", "\"a\"");
        fake.on(
            Method::Get,
            first,
            with(page1, "Link", &format!("<{p2}>; rel=\"next\"")),
        )
        .on(Method::Get, first, not_modified())
        .on(Method::Get, p2, json(200, "[3]"));
        let c = client(fake.clone());
        let _: Vec<u32> = c.get_pages(first, 2, 10).await.unwrap();
        let again: Vec<u32> = c.get_pages(first, 2, 10).await.unwrap();
        assert_eq!(again, vec![1, 2, 3]);
    }

    #[tokio::test]
    async fn not_modified_returns_cached_body() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            URL,
            with(json(200, r#"{"n":1}"#), "ETag", "\"v1\""),
        )
        .on(Method::Get, URL, not_modified());
        let c = client(fake.clone());

        let first: Cached<serde_json::Value> = c.get_json(CachedRequest::new(URL)).await.unwrap();
        assert!(!first.from_cache);
        let second: Cached<serde_json::Value> = c.get_json(CachedRequest::new(URL)).await.unwrap();
        assert!(second.from_cache);
        assert_eq!(second.value, serde_json::json!({"n": 1}));

        let reqs = fake.requests();
        assert_eq!(reqs[0].header("if-none-match"), None);
        assert_eq!(reqs[1].header("if-none-match"), Some("\"v1\""));
        assert_eq!(reqs[1].header("authorization"), Some("Bearer t0k"));
    }

    #[tokio::test]
    async fn last_modified_becomes_if_modified_since() {
        let fake = FakeTransport::new();
        let lm = "Wed, 16 Dec 2026 10:00:00 GMT";
        fake.on(Method::Get, URL, with(json(200, "[]"), "Last-Modified", lm))
            .on(Method::Get, URL, not_modified());
        let c = client(fake.clone());
        let _: Cached<Vec<u8>> = c.get_json(CachedRequest::new(URL)).await.unwrap();
        let again: Cached<Vec<u8>> = c.get_json(CachedRequest::new(URL)).await.unwrap();
        assert!(again.from_cache);
        assert_eq!(fake.requests()[1].header("if-modified-since"), Some(lm));
        assert!(c.cached_json::<Vec<u8>>(URL).is_some());
    }

    #[tokio::test]
    async fn rate_headers_are_tracked_per_resource() {
        let fake = FakeTransport::new();
        let r = with(json(200, "{}"), "x-ratelimit-remaining", "100");
        let r = with(r, "x-ratelimit-limit", "5000");
        let r = with(r, "x-ratelimit-reset", "1800000000");
        let r = with(r, "x-ratelimit-resource", "core");
        fake.on(Method::Get, URL, r);
        let c = client(fake);
        let _: Cached<serde_json::Value> = c.get_json(CachedRequest::new(URL)).await.unwrap();
        let rate = c.rate();
        assert_eq!(rate.remaining, Some(100));
        assert_eq!(rate.limit, Some(5000));
        assert_eq!(rate.reset_at.map(|t| t.timestamp()), Some(1_800_000_000));
        assert!((fraction(&rate) - 0.02).abs() < 1e-9);
    }

    #[tokio::test]
    async fn retry_after_pauses_and_stops_sending() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            URL,
            with(json(429, "{}"), "Retry-After", "120"),
        );
        let c = client(fake.clone());
        let err = c
            .get_json::<serde_json::Value>(CachedRequest::new(URL))
            .await
            .unwrap_err();
        assert!(matches!(err, HttpError::RateLimited { until: Some(_) }));
        let paused = c.rate().paused_until.unwrap();
        assert!(paused > Utc::now() + chrono::Duration::seconds(100));

        let again = c
            .get_json::<serde_json::Value>(CachedRequest::new(URL))
            .await;
        assert!(matches!(again, Err(HttpError::RateLimited { .. })));
        assert_eq!(fake.requests().len(), 1, "no request while paused");
    }

    #[tokio::test]
    async fn forbidden_with_zero_remaining_pauses_until_reset() {
        let fake = FakeTransport::new();
        let reset = (Utc::now() + chrono::Duration::seconds(600)).timestamp();
        let r = with(json(403, "{}"), "x-ratelimit-remaining", "0");
        let r = with(r, "x-ratelimit-reset", &reset.to_string());
        fake.on(Method::Get, URL, r);
        let c = client(fake);
        let err = c
            .get_json::<serde_json::Value>(CachedRequest::new(URL))
            .await;
        assert!(matches!(err, Err(HttpError::RateLimited { .. })));
        assert_eq!(c.rate().paused_until.map(|t| t.timestamp()), Some(reset));
    }

    #[tokio::test]
    async fn unauthorized_is_auth_error() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            URL,
            json(401, r#"{"message":"Bad credentials"}"#),
        );
        let c = client(fake);
        let err = c
            .get_json::<serde_json::Value>(CachedRequest::new(URL))
            .await;
        assert!(matches!(err, Err(HttpError::Auth)));
    }

    #[tokio::test]
    async fn basic_and_header_auth() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, URL, json(204, ""));
        let basic = CachedClient::new(
            fake.clone(),
            Arc::new(MemoryCache::new()),
            Auth::Basic {
                user: String::new(),
                password: "pat".into(),
            },
            "ado",
        );
        let v: serde_json::Value = basic
            .send_json(Method::Post, URL, Some(&serde_json::json!({"a": 1})))
            .await
            .unwrap();
        assert_eq!(v, serde_json::Value::Null);
        let req = &fake.requests()[0];
        assert_eq!(req.header("authorization"), Some("Basic OnBhdA=="));
        assert_eq!(req.header("content-type"), Some("application/json"));

        let gl = CachedClient::new(
            fake.clone(),
            Arc::new(MemoryCache::new()),
            Auth::Header {
                name: "PRIVATE-TOKEN".into(),
                value: "glpat".into(),
            },
            "gl",
        );
        gl.send(Method::Post, URL, None).await.unwrap();
        assert_eq!(fake.requests()[1].header("private-token"), Some("glpat"));
        assert!(!format!("{:?}", Auth::Bearer("secret".into())).contains("secret"));
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn gitlab_rate_headers_parse() {
        let r = HttpResponse {
            status: 200,
            headers: vec![
                ("RateLimit-Remaining".into(), "5".into()),
                ("RateLimit-Limit".into(), "600".into()),
            ],
            body: Vec::new(),
        };
        let s = parse_rate(&r).unwrap();
        assert_eq!((s.remaining, s.limit), (Some(5), Some(600)));
    }

    fn raw(status: u16, body: &[u8]) -> HttpResponse {
        HttpResponse {
            status,
            headers: Vec::new(),
            body: body.to_vec(),
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    #[tokio::test]
    async fn images_send_the_token_only_to_the_providers_host() {
        let fake = FakeTransport::new();
        let start = "https://git.example.com/user-attachments/assets/a1";
        let cdn = "https://cdn.example.net/a1.png?sig=x";
        fake.on(Method::Get, start, with(raw(302, b""), "Location", cdn))
            .on(Method::Get, cdn, raw(200, PNG));
        let c = client(fake.clone());
        let hosts = ImageHosts::roots(&["https://git.example.com"]);
        let img = c.get_image(start, &hosts).await.unwrap();
        assert_eq!((img.content_type, img.bytes.as_slice()), ("image/png", PNG));
        let reqs = fake.requests();
        assert_eq!(reqs[0].header("authorization"), Some("Bearer t0k"));
        assert_eq!(
            reqs[1].header("authorization"),
            None,
            "the CDN hop is unsigned"
        );
        c.get_image(start, &hosts).await.unwrap();
        assert_eq!(
            fake.requests().len(),
            2,
            "the second read comes from the cache"
        );
    }

    #[tokio::test]
    async fn images_on_other_hosts_are_refused_without_a_request() {
        let fake = FakeTransport::new();
        let c = client(fake.clone());
        let hosts = ImageHosts::roots(&["https://git.example.com"]).anonymous(".cdn.example.net");
        for url in [
            "https://evil.example.org/a.png",
            "https://git.example.com.evil.example.org/a.png",
            "https://git.example.com:8443/a.png",
            "file:///C:/secret.png",
        ] {
            assert!(c.get_image(url, &hosts).await.is_err(), "{url}");
        }
        assert!(fake.requests().is_empty());
        let open = "https://img.cdn.example.net/a.png";
        fake.on(Method::Get, open, raw(200, PNG));
        c.get_image(open, &hosts).await.unwrap();
        assert_eq!(fake.requests()[0].header("authorization"), None);
    }

    #[tokio::test]
    async fn a_sign_in_page_is_not_an_image_and_is_not_cached() {
        let fake = FakeTransport::new();
        let url = "https://git.example.com/_apis/wit/attachments/1";
        fake.on(
            Method::Get,
            url,
            raw(203, b"<!DOCTYPE html><html>Sign in</html>"),
        )
        .on(Method::Get, url, raw(200, PNG));
        let c = client(fake.clone());
        let hosts = ImageHosts::roots(&["https://git.example.com/tfs/Coll"]);
        assert!(c.get_image(url, &hosts).await.is_err());
        assert!(
            c.get_image(url, &hosts).await.is_ok(),
            "the failure was not cached"
        );
    }

    #[tokio::test]
    async fn oversized_images_are_refused() {
        let fake = FakeTransport::new();
        let url = "https://git.example.com/big.png";
        let mut big = PNG.to_vec();
        big.resize(MAX_IMAGE_BYTES + 1, 0);
        fake.on(Method::Get, url, raw(200, &big));
        let c = client(fake);
        let hosts = ImageHosts::roots(&["https://git.example.com"]);
        assert!(c.get_image(url, &hosts).await.is_err());
    }

    #[test]
    fn sniffs_image_types() {
        let t = |b: &[u8]| FetchedImage::sniffed(b.to_vec()).map(|i| i.content_type);
        assert_eq!(t(b"GIF89a.."), Some("image/gif"));
        assert_eq!(t(b"\xFF\xD8\xFF\xE0"), Some("image/jpeg"));
        assert_eq!(t(b"<?xml version=\"1.0\"?><svg/>"), Some("image/svg+xml"));
        assert_eq!(t(b"<html>"), None);
    }
}
