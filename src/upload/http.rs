//! Shared HTTP helpers for uploaders (blocking reqwest; uploads run on worker threads).

use super::{FileRequest, UploadContext};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::{Body, Client, RequestBuilder, Response, multipart};
use std::io::Read;
use std::sync::RwLock;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("WaylandShot/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Default)]
struct HttpOptions {
    proxy: String,
    timeout_secs: u64,
}

static OPTIONS: RwLock<Option<HttpOptions>> = RwLock::new(None);

/// Configure proxy/timeout for all clients (called whenever settings change).
pub fn configure(proxy: &str, timeout_secs: u64) {
    *OPTIONS.write().unwrap() = Some(HttpOptions {
        proxy: proxy.to_string(),
        timeout_secs,
    });
}

pub fn client() -> Client {
    builder().build().expect("http client")
}

/// Client that does not follow redirects (needed by some shorteners and custom uploaders).
pub fn client_no_redirect() -> Client {
    builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("http client")
}

fn builder() -> reqwest::blocking::ClientBuilder {
    let opts = OPTIONS.read().unwrap().clone().unwrap_or_default();
    let timeout = if opts.timeout_secs == 0 {
        300
    } else {
        opts.timeout_secs
    };
    let mut b = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(timeout.max(30)));
    if !opts.proxy.trim().is_empty() {
        match reqwest::Proxy::all(opts.proxy.trim()) {
            Ok(p) => b = b.proxy(p),
            Err(e) => log::warn!("Invalid proxy '{}': {e}", opts.proxy),
        }
    }
    b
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
    let resp = rb.send().context("request failed")?;
    text_ok(resp)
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
