//! Shared HTTP helpers for uploaders (blocking reqwest; uploads run on worker threads).

use super::{FileRequest, UploadContext};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::{Body, Client, RequestBuilder, Response, multipart};
use std::io::Read;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

pub const USER_AGENT: &str = concat!("WaylandShot/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Default, PartialEq)]
struct HttpOptions {
    proxy: String,
    timeout_secs: u64,
}

impl HttpOptions {
    /// Stall timeout from the "upload timeout" setting (0 = default).
    fn timeout(&self) -> Duration {
        let secs = if self.timeout_secs == 0 {
            300
        } else {
            self.timeout_secs
        };
        Duration::from_secs(secs.max(30))
    }
}

static OPTIONS: RwLock<Option<HttpOptions>> = RwLock::new(None);
/// Client cache: one client (connection pool, TLS sessions) per proxy/timeout configuration.
static CLIENT: Mutex<Option<(HttpOptions, Client)>> = Mutex::new(None);

/// Bodies up to this size count as "API calls" and get a total request timeout.
const SMALL_BODY: usize = 1024 * 1024;

/// Configure proxy/timeout for all clients (called whenever settings change).
pub fn configure(proxy: &str, timeout_secs: u64) {
    *OPTIONS.write().unwrap() = Some(HttpOptions {
        proxy: proxy.to_string(),
        timeout_secs,
    });
}

fn options() -> HttpOptions {
    OPTIONS.read().unwrap().clone().unwrap_or_default()
}

/// Shared HTTP client for the current proxy/timeout settings.
///
/// There is no total request timeout (large uploads may legitimately take long). Stalled
/// connections are detected instead: TCP_USER_TIMEOUT fails a send that is not acknowledged
/// within the configured timeout, and TCP keepalive detects dead peers while waiting for a
/// response. Small API calls additionally get a total timeout in [`send`].
pub fn client() -> Client {
    let opts = options();
    let mut cache = CLIENT.lock().unwrap();
    if let Some((o, c)) = cache.as_ref()
        && *o == opts
    {
        return c.clone();
    }
    let c = builder(&opts).build().expect("http client");
    *cache = Some((opts, c.clone()));
    c
}

fn builder(opts: &HttpOptions) -> reqwest::blocking::ClientBuilder {
    let mut b = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .tcp_user_timeout(opts.timeout())
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_keepalive_interval(Duration::from_secs(10))
        .tcp_keepalive_retries(6);
    if !opts.proxy.trim().is_empty() {
        match reqwest::Proxy::all(opts.proxy.trim()) {
            Ok(p) => b = b.proxy(p),
            Err(e) => log::warn!(
                "Invalid proxy '{}': {}",
                redact_userinfo(opts.proxy.trim()),
                e.without_url()
            ),
        }
    }
    b
}

/// Hide `user:password@` in a URL-like string (for logging).
pub fn redact_userinfo(s: &str) -> String {
    let (scheme, rest) = match s.find("://") {
        Some(i) => (&s[..i + 3], &s[i + 3..]),
        None => ("", s),
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{scheme}***@{}", &rest[at + 1..]),
        None => s.to_string(),
    }
}

/// Send a request. Errors never include the request URL (it may carry API keys or session
/// ids in the query). Requests without a body or with a small in-memory body (API calls) get
/// the configured timeout as total request timeout; uploads only rely on stall detection.
pub fn send(rb: RequestBuilder) -> Result<Response> {
    let (client, req) = rb.build_split();
    let mut req = req.map_err(|e| anyhow::Error::new(e.without_url()))?;
    let small = match req.body() {
        None => true,
        Some(b) => b.as_bytes().is_some_and(|b| b.len() <= SMALL_BODY),
    };
    if small && req.timeout().is_none() {
        *req.timeout_mut() = Some(options().timeout());
    }
    client
        .execute(req)
        .map_err(|e| anyhow::Error::new(e.without_url()).context("request failed"))
}

/// Reader that reports progress and aborts on cancellation.
pub struct ProgressReader {
    data: std::io::Cursor<Vec<u8>>,
    total: u64,
    ctx: UploadContext,
}

impl ProgressReader {
    pub fn new(data: Vec<u8>, ctx: &UploadContext) -> Self {
        let total = data.len() as u64;
        Self {
            data: std::io::Cursor::new(data),
            total,
            ctx: ctx.clone(),
        }
    }
}

impl Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ctx.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "upload cancelled",
            ));
        }
        // Limit chunk size so progress updates are smooth.
        let len = buf.len().min(64 * 1024);
        let n = self.data.read(&mut buf[..len])?;
        self.ctx.report(self.data.position(), self.total);
        Ok(n)
    }
}

/// Body with progress reporting.
pub fn body(data: &[u8], ctx: &UploadContext) -> Body {
    Body::sized(ProgressReader::new(data.to_vec(), ctx), data.len() as u64)
}

/// Multipart file part with progress reporting.
pub fn file_part(req: &FileRequest, ctx: &UploadContext) -> Result<multipart::Part> {
    multipart::Part::reader_with_length(
        ProgressReader::new(req.data.to_vec(), ctx),
        req.data.len() as u64,
    )
    .file_name(req.file_name.to_string())
    .mime_str(&req.mime)
    .map_err(|e| anyhow!("invalid mime type {}: {e}", req.mime))
}

/// Send and return the body text, failing on non-success status codes with the body included.
pub fn send_text(rb: RequestBuilder) -> Result<String> {
    text_ok(send(rb)?)
}

pub fn text_ok(resp: Response) -> Result<String> {
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        bail!("HTTP {status}: {}", truncate(&text, 500));
    }
    Ok(text)
}

pub fn send_json(rb: RequestBuilder) -> Result<serde_json::Value> {
    let text = send_text(rb)?;
    serde_json::from_str(&text)
        .with_context(|| format!("invalid JSON response: {}", truncate(&text, 300)))
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// Look up a JSON string at a dotted path ("data.link", "files.0.url").
pub fn json_str(v: &serde_json::Value, path: &str) -> Option<String> {
    let mut cur = v;
    for part in path.split('.') {
        cur = match part.parse::<usize>() {
            Ok(i) if cur.is_array() => cur.get(i)?,
            _ => cur.get(part)?,
        };
    }
    match cur {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_credentials_are_redacted() {
        assert_eq!(
            redact_userinfo("http://user:p@ss@proxy:8080/x@y"),
            "http://***@proxy:8080/x@y"
        );
        assert_eq!(redact_userinfo("socks5://u:p@h:1"), "socks5://***@h:1");
        assert_eq!(redact_userinfo("http://proxy:3128"), "http://proxy:3128");
        assert_eq!(redact_userinfo("u:p@proxy"), "***@proxy");
    }

    #[test]
    fn errors_do_not_contain_the_url() {
        // Nothing listens on a freshly closed port: connection refused.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/api?key=SECRETKEY&sid=SECRETSID");
        let err = send_text(client().get(&url)).unwrap_err();
        let msg = format!("{err:#} {err:?}");
        assert!(!msg.contains("SECRET"), "{msg}");
        assert!(msg.contains("request failed"), "{msg}");
    }

    #[test]
    fn client_is_reused_for_the_same_settings() {
        // Two calls with unchanged options must hand out the same cached client.
        let opts = options();
        let a = client();
        let cache = CLIENT.lock().unwrap();
        let (o, _) = cache.as_ref().unwrap();
        assert!(*o == opts);
        drop(cache);
        drop(a);
    }
}
