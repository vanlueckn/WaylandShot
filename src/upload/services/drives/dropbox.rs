//! Dropbox (API v2, OAuth2 PKCE with offline refresh tokens).

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use serde_json::json;

const TOKEN_URL: &str = "https://api.dropboxapi.com/oauth2/token";
/// Files above this size use upload sessions (single-request limit is 150 MB).
const SESSION_THRESHOLD: usize = 150 * 1024 * 1024;
const SESSION_CHUNK: usize = 32 * 1024 * 1024;

pub struct Dropbox;

fn endpoints(cfg: &Value) -> OAuthEndpoints<'static> {
    OAuthEndpoints {
        auth_url: "https://www.dropbox.com/oauth2/authorize",
        token_url: TOKEN_URL,
        scope: "",
        extra_auth_params: &[("token_access_type", "offline")],
        use_pkce: true,
        fixed_port: redirect_port(cfg),
    }
}

/// JSON for the `Dropbox-API-Arg` header: HTTP headers must be ASCII, so escape the rest.
fn ascii_json(v: &Value) -> String {
    let s = v.to_string();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

/// Rewrite a shared link for the requested mode: "page" (dl=0), "direct" (dl=1), "raw" (raw=1).
pub(super) fn link_for_mode(link: &str, mode: &str) -> String {
    let Ok(mut url) = url::Url::parse(link) else {
        return link.to_string();
    };
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "dl" && k != "raw")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut q = url.query_pairs_mut();
        q.clear();
        for (k, v) in &pairs {
            q.append_pair(k, v);
        }
        match mode {
            "direct" => q.append_pair("dl", "1"),
            "raw" => q.append_pair("raw", "1"),
            _ => q.append_pair("dl", "0"),
        };
    }
    url.to_string()
}

fn content_post(token: &str, endpoint: &str, arg: &Value) -> RequestBuilder {
    http::client()
        .post(format!("https://content.dropboxapi.com/2/{endpoint}"))
        .bearer_auth(token)
        .header("Dropbox-API-Arg", ascii_json(arg))
        .header("Content-Type", "application/octet-stream")
}

fn upload(token: &str, path: &str, req: &FileRequest, ctx: &UploadContext) -> Result<Value> {
    let commit = json!({ "path": path, "mode": "add", "autorename": true, "mute": false });
    let total = req.data.len() as u64;
    if req.data.len() <= SESSION_THRESHOLD {
        let text = http::send_text(
            content_post(token, "files/upload", &commit).body(http::body(req.data, ctx)),
        )?;
        return parse_json(&text);
    }
    // Upload session: start with the first chunk, append the rest, finish with commit.
    let first = &req.data[..SESSION_CHUNK];
    let v = http::send_json(
        content_post(
            token,
            "files/upload_session/start",
            &json!({ "close": false }),
        )
        .body(chunk_body(first, 0, total, ctx)),
    )?;
    let session_id =
        json_str(&v, "session_id").context("no session_id from upload_session/start")?;
    let mut offset = first.len();
    while req.data.len() - offset > SESSION_CHUNK {
        check_cancel(ctx)?;
        let chunk = &req.data[offset..offset + SESSION_CHUNK];
        let arg =
            json!({ "cursor": { "session_id": session_id, "offset": offset }, "close": false });
        http::send_text(
            content_post(token, "files/upload_session/append_v2", &arg).body(chunk_body(
                chunk,
                offset as u64,
                total,
                ctx,
            )),
        )?;
        offset += chunk.len();
    }
    check_cancel(ctx)?;
    let rest = &req.data[offset..];
    let arg = json!({ "cursor": { "session_id": session_id, "offset": offset }, "commit": commit });
    let text = http::send_text(
        content_post(token, "files/upload_session/finish", &arg).body(chunk_body(
            rest,
            offset as u64,
            total,
            ctx,
        )),
    )?;
    parse_json(&text)
}

fn shared_link(token: &str, path: &str) -> Result<String> {
    let (status, text, _) = send_raw(
        http::client()
            .post("https://api.dropboxapi.com/2/sharing/create_shared_link_with_settings")
            .bearer_auth(token)
            .json(&json!({ "path": path })),
    )?;
    if (200..300).contains(&status) {
        return json_str(&parse_json(&text)?, "url").context("no url in shared link response");
    }
    if status == 409 && text.contains("shared_link_already_exists") {
        if let Some(url) = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| json_str(&v, "error.shared_link_already_exists.metadata.url"))
        {
            return Ok(url);
        }
        let v = http::send_json(
            http::client()
                .post("https://api.dropboxapi.com/2/sharing/list_shared_links")
                .bearer_auth(token)
                .json(&json!({ "path": path, "direct_only": true })),
        )?;
        return json_str(&v, "links.0.url").context("shared link exists but could not be listed");
    }
    bail!(
        "Creating shared link failed: HTTP {status}: {}",
        http::truncate(&text, 500)
    )
}

impl Service for Dropbox {
    fn id(&self) -> &str {
        "dropbox"
    }
    fn name(&self) -> &str {
        "Dropbox"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = oauth_fields(
            "Create an app at dropbox.com/developers/apps (Scoped access, App folder or Full Dropbox) with the \
             permissions files.content.write and sharing.write. Add the redirect URI \
             http://127.0.0.1:53682/ (must match the redirect port below exactly, including the trailing slash). \
             The client secret is optional (PKCE is used).",
            53682,
            "Dropbox requires the exact redirect URI http://127.0.0.1:<port>/ to be registered in the app console",
        );
        f.push(Field::text("upload_path", "Upload path", "/WaylandShot/%y/%mo").help(
            "Folder in your Dropbox. Supports %y, %mo, %d, %h, %mi, %s and other name pattern tokens",
        ));
        f.push(Field::bool(
            "create_shared_link",
            "Create shared link",
            true,
        ));
        f.push(Field::choice(
            "link_type",
            "Link type",
            vec![
                ("page", "Preview page (dl=0)"),
                ("direct", "Direct download (dl=1)"),
                ("raw", "Raw file (raw=1)"),
            ],
            "page",
        ));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        let ep = endpoints(cfg);
        oauth_action(cfg, action, &ep)
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = oauth::access_token(cfg, TOKEN_URL)?;
        let folder = expand_pattern(&cfg.str("upload_path"));
        let path = format!("/{}", join_path(&[&folder, req.file_name]));
        let meta = upload(&token, &path, req, ctx)?;
        let stored = json_str(&meta, "path_display").unwrap_or(path);
        if !cfg.bool("create_shared_link") {
            return Ok(UploadResult {
                url: String::new(),
                response: meta.to_string(),
                ..Default::default()
            });
        }
        let link = shared_link(&token, &stored)?;
        let mut r = UploadResult::url(link_for_mode(&link, &cfg.str("link_type")));
        r.response = meta.to_string();
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_modes() {
        let l = "https://www.dropbox.com/scl/fi/abc/shot.png?rlkey=xyz&dl=0";
        assert_eq!(
            link_for_mode(l, "direct"),
            "https://www.dropbox.com/scl/fi/abc/shot.png?rlkey=xyz&dl=1"
        );
        assert_eq!(
            link_for_mode(l, "raw"),
            "https://www.dropbox.com/scl/fi/abc/shot.png?rlkey=xyz&raw=1"
        );
        assert_eq!(link_for_mode(l, "page"), l);
    }

    #[test]
    fn api_arg_is_ascii() {
        let s = ascii_json(&json!({ "path": "/Bilder/größe 😀.png" }));
        assert!(s.is_ascii());
        let back: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(back["path"], "/Bilder/größe 😀.png");
    }
}
