//! Cloud drive uploaders: Dropbox, Google Drive, OneDrive, Box, Nextcloud/ownCloud, MEGA, Put.io.

// The upload module is not wired into the UI/worker yet, so everything here is dead code for now.
#![allow(dead_code)]

mod boxcom;
mod dropbox;
mod gdrive;
mod mega;
mod nextcloud;
mod onedrive;
mod putio;

use crate::upload::Service;
use crate::upload::oauth::{self, OAuthEndpoints};
use crate::upload::{Category, Field, SettingsExt, UploadContext};
use anyhow::{Context, Result, bail};
use rand::Rng;
use reqwest::blocking::{Body, RequestBuilder};
use serde_json::Value;
use std::io::Read;

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(dropbox::Dropbox),
        Box::new(gdrive::GoogleDrive),
        Box::new(onedrive::OneDrive),
        Box::new(boxcom::BoxCom),
        Box::new(nextcloud::Nextcloud),
        Box::new(mega::Mega),
        Box::new(putio::PutIo),
    ]
}

pub(crate) const CATS: &[Category] = &[Category::Image, Category::Text, Category::File];

/// Expand the ShareX-style date/random tokens used in upload paths:
/// `%y %yy %mo %mon %mon2 %d %h %mi %s %ms %pm %w %w2 %unix %guid %ra{n} %rn{n}`.
pub(crate) fn expand_pattern(pattern: &str) -> String {
    expand_pattern_at(pattern, &jiff::ZonedDateTime::now())
}

pub(crate) fn expand_pattern_at(pattern: &str, now: &jiff::ZonedDateTime) -> String {
    // Longest tokens first so `%mon` wins over `%mo`.
    const TOKENS: &[&str] = &[
        "guid", "unix", "mon2", "mon", "yy", "mo", "ms", "mi", "pm", "w2", "ra", "rn", "y", "d",
        "h", "s", "w",
    ];
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut rest = pattern;
    while let Some(pos) = rest.find('%') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let Some(tok) = TOKENS.iter().find(|t| after.starts_with(**t)) else {
            out.push('%');
            rest = after;
            continue;
        };
        let mut tail = &after[tok.len()..];
        // Optional repeat count for random tokens: %ra{10}
        let mut count = 1usize;
        if matches!(*tok, "ra" | "rn")
            && tail.starts_with('{')
            && let Some(end) = tail.find('}')
            && let Ok(n) = tail[1..end].parse::<usize>()
        {
            count = n.clamp(1, 256);
            tail = &tail[end + 1..];
        }
        let mut rng = rand::thread_rng();
        let v = match *tok {
            "y" => now.strftime("%Y").to_string(),
            "yy" => now.strftime("%y").to_string(),
            "mo" => now.strftime("%m").to_string(),
            "mon" => now.strftime("%B").to_string(),
            "mon2" => now.strftime("%b").to_string(),
            "d" => now.strftime("%d").to_string(),
            "h" => now.strftime("%H").to_string(),
            "mi" => now.strftime("%M").to_string(),
            "s" => now.strftime("%S").to_string(),
            "ms" => now.strftime("%3f").to_string(),
            "pm" => now.strftime("%p").to_string(),
            "w" => now.strftime("%A").to_string(),
            "w2" => now.strftime("%a").to_string(),
            "unix" => now.timestamp().as_second().to_string(),
            "guid" => uuid::Uuid::new_v4().to_string(),
            "ra" => {
                const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
                (0..count)
                    .map(|_| A[rng.gen_range(0..A.len())] as char)
                    .collect()
            }
            "rn" => (0..count)
                .map(|_| char::from(b'0' + rng.gen_range(0..10u8)))
                .collect(),
            _ => unreachable!(),
        };
        out.push_str(&v);
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Join path segments with '/', dropping empty segments and duplicate slashes.
pub(crate) fn join_path(parts: &[&str]) -> String {
    parts
        .iter()
        .flat_map(|p| p.split('/'))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Percent-encode each segment of a '/'-separated path.
pub(crate) fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Common OAuth settings fields (client id/secret, redirect port, login/logout buttons).
pub(crate) fn oauth_fields(
    client_help: &'static str,
    default_port: i64,
    port_help: &'static str,
) -> Vec<Field> {
    vec![
        Field::text("client_id", "Client ID", "").help(client_help),
        Field::password("client_secret", "Client secret"),
        Field::number("redirect_port", "Redirect port", default_port).help(port_help),
        Field::action("authorize", "Log in…"),
        Field::action("logout", "Log out"),
    ]
}

pub(crate) fn redirect_port(cfg: &Value) -> Option<u16> {
    match cfg.int("redirect_port") {
        p if (1..=65535).contains(&p) => Some(p as u16),
        _ => None,
    }
}

/// Handle the standard `authorize` / `logout` actions of OAuth services.
pub(crate) fn oauth_action(cfg: &mut Value, action: &str, ep: &OAuthEndpoints) -> Result<String> {
    match action {
        "authorize" => oauth::authorize(cfg, ep),
        "logout" => {
            for k in ["access_token", "refresh_token", "expires_at"] {
                cfg.set(k, "");
            }
            Ok("Logged out".into())
        }
        _ => bail!("unknown action {action}"),
    }
}

/// Send and return (status code, body text) without failing on error statuses.
pub(crate) fn send_raw(rb: RequestBuilder) -> Result<(u16, String, reqwest::header::HeaderMap)> {
    let resp = rb.send().context("request failed")?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    Ok((status, resp.text().unwrap_or_default(), headers))
}

pub(crate) fn parse_json(text: &str) -> Result<Value> {
    serde_json::from_str(text).with_context(|| {
        format!(
            "invalid JSON response: {}",
            crate::upload::http::truncate(text, 300)
        )
    })
}

/// Reader over one chunk of a larger upload that reports overall progress.
struct ChunkReader {
    data: std::io::Cursor<Vec<u8>>,
    base: u64,
    total: u64,
    ctx: UploadContext,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ctx.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "upload cancelled",
            ));
        }
        let len = buf.len().min(64 * 1024);
        let n = self.data.read(&mut buf[..len])?;
        self.ctx
            .report(self.base + self.data.position(), self.total);
        Ok(n)
    }
}

/// Body for a chunk at `base` of a `total`-byte upload, with progress reporting.
pub(crate) fn chunk_body(chunk: &[u8], base: u64, total: u64, ctx: &UploadContext) -> Body {
    let reader = ChunkReader {
        data: std::io::Cursor::new(chunk.to_vec()),
        base,
        total,
        ctx: ctx.clone(),
    };
    Body::sized(reader, chunk.len() as u64)
}

pub(crate) fn check_cancel(ctx: &UploadContext) -> Result<()> {
    if ctx.is_cancelled() {
        bail!("upload cancelled");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_tokens() {
        let t = &jiff::civil::date(2024, 3, 7)
            .at(9, 5, 2, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap();
        assert_eq!(expand_pattern_at("/Shots/%y/%mo", t), "/Shots/2024/03");
        assert_eq!(
            expand_pattern_at("%yy-%d_%h%mi%s %mon %mon2", t),
            "24-07_090502 March Mar"
        );
        assert_eq!(expand_pattern_at("100%", t), "100%");
        assert_eq!(expand_pattern_at("%x%y", t), "%x2024");
        let r = expand_pattern_at("a%ra{8}b%rn{3}c", t);
        assert_eq!(r.len(), 1 + 8 + 1 + 3 + 1);
        assert!(r[10..13].chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn paths() {
        assert_eq!(join_path(&["/a/", "", "b//c", "f.png"]), "a/b/c/f.png");
        assert_eq!(join_path(&["", "f.png"]), "f.png");
        assert_eq!(encode_path("a b/ä#.png"), "a%20b/%C3%A4%23.png");
    }
}
