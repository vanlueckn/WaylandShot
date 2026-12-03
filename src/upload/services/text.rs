//! Text/paste hosts: Pastebin, Paste.ee, GitHub Gist, Hastebin, OneTimeSecret, dpaste.org.
//!
//! Each service implements `upload_file` for text files (UTF-8 is required); the default
//! `upload_text` of the trait routes plain text through it.

use crate::upload::http::{self, json_str};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

const TEXT: &[Category] = &[Category::Text];

fn as_text<'a>(req: &FileRequest<'a>) -> Result<&'a str> {
    std::str::from_utf8(req.data)
        .with_context(|| format!("{} is not a UTF-8 text file", req.file_name))
}

fn extension(file_name: &str) -> Option<&str> {
    file_name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .filter(|e| !e.is_empty() && !e.contains('/'))
}

fn or_default(v: String, default: &str) -> String {
    if v.trim().is_empty() {
        default.to_string()
    } else {
        v.trim().to_string()
    }
}

fn pasted(url: String, response: String) -> UploadResult {
    UploadResult {
        url,
        response,
        is_url_expected: true,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------------------------
// Pastebin

struct Pastebin;

/// `https://pastebin.com/<key>` → `https://pastebin.com/raw/<key>`.
fn pastebin_raw(url: &str) -> String {
    match url.rsplit_once('/') {
        Some((base, key)) => format!("{base}/raw/{key}"),
        None => url.to_string(),
    }
}

impl Service for Pastebin {
    fn id(&self) -> &str {
        "pastebin"
    }
    fn name(&self) -> &str {
        "Pastebin"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("api_dev_key", "Developer API key")
                .help("Shown at https://pastebin.com/doc_api while logged in"),
            Field::text("username", "Username (optional)", ""),
            Field::password("password", "Password"),
            Field::action("login", "Log in")
                .help("Stores a user key so pastes are created in your account"),
            Field::choice(
                "privacy",
                "Privacy",
                vec![
                    ("0", "Public"),
                    ("1", "Unlisted"),
                    ("2", "Private (requires login)"),
                ],
                "1",
            ),
            Field::choice(
                "expiration",
                "Expiration",
                vec![
                    ("N", "Never"),
                    ("10M", "10 minutes"),
                    ("1H", "1 hour"),
                    ("1D", "1 day"),
                    ("1W", "1 week"),
                    ("2W", "2 weeks"),
                    ("1M", "1 month"),
                    ("6M", "6 months"),
                    ("1Y", "1 year"),
                ],
                "N",
            ),
            Field::text("syntax", "Syntax highlighting", "text")
                .help("Pastebin format name, e.g. text, rust, python, bash"),
            Field::text("title", "Title (empty = file name)", ""),
            Field::bool("raw_url", "Return raw URL", false),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_dev_key").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let text = as_text(req)?;
        let mut form = vec![
            ("api_dev_key", cfg.str("api_dev_key")),
            ("api_option", "paste".into()),
            ("api_paste_code", text.to_string()),
            ("api_paste_private", or_default(cfg.str("privacy"), "1")),
            (
                "api_paste_expire_date",
                or_default(cfg.str("expiration"), "N"),
            ),
            ("api_paste_format", or_default(cfg.str("syntax"), "text")),
            (
                "api_paste_name",
                or_default(cfg.str("title"), req.file_name),
            ),
        ];
        let user_key = cfg.str("api_user_key");
        if !user_key.is_empty() {
            form.push(("api_user_key", user_key));
        }
        let resp = http::send_text(
            http::client()
                .post("https://pastebin.com/api/api_post.php")
                .form(&form),
        )?;
        let url = resp.trim().to_string();
        if !url.starts_with("http") {
            bail!("Pastebin: {url}");
        }
        Ok(pasted(
            if cfg.bool("raw_url") {
                pastebin_raw(&url)
            } else {
                url
            },
            resp,
        ))
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        if action != "login" {
            bail!("unknown action {action}");
        }
        let resp = http::send_text(
            http::client()
                .post("https://pastebin.com/api/api_login.php")
                .form(&[
                    ("api_dev_key", cfg.str("api_dev_key")),
                    ("api_user_name", cfg.str("username")),
                    ("api_user_password", cfg.str("password")),
                ]),
        )?;
        let key = resp.trim();
        if key.is_empty() || key.starts_with("Bad API request") {
            bail!("Pastebin login failed: {key}");
        }
        cfg.set("api_user_key", key);
        Ok("Logged in to Pastebin".into())
    }
}

// ---------------------------------------------------------------------------------------------
// Paste.ee

struct PasteEe;
impl Service for PasteEe {
    fn id(&self) -> &str {
        "pasteee"
    }
    fn name(&self) -> &str {
        "Paste.ee"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("api_key", "User API key")
                .help("Create one at https://paste.ee/account/api"),
            Field::text("description", "Description", ""),
            Field::text("syntax", "Syntax", "autodetect"),
            Field::bool("encrypted", "Encrypted", false),
            Field::bool("raw_url", "Return raw URL", false),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let body = json!({
            "encrypted": cfg.bool("encrypted"),
            "description": cfg.str("description"),
            "sections": [{ "name": req.file_name, "syntax": or_default(cfg.str("syntax"), "autodetect"), "contents": as_text(req)? }],
        });
        let resp = http::send_text(
            http::client()
                .post("https://api.paste.ee/v1/pastes")
                .header("X-Auth-Token", cfg.str("api_key"))
                .json(&body),
        )?;
        let v: Value = serde_json::from_str(&resp)
            .with_context(|| format!("invalid response: {}", http::truncate(&resp, 300)))?;
        let id = json_str(&v, "id").ok_or_else(|| {
            anyhow!(
                "Paste.ee: {}",
                v.get("errors")
                    .map(Value::to_string)
                    .unwrap_or(resp.clone())
            )
        })?;
        let url = if cfg.bool("raw_url") {
            format!("https://paste.ee/r/{id}")
        } else {
            json_str(&v, "link").unwrap_or(format!("https://paste.ee/p/{id}"))
        };
        Ok(pasted(url, resp))
    }
}

// ---------------------------------------------------------------------------------------------
// GitHub Gist

struct Gist;
impl Service for Gist {
    fn id(&self) -> &str {
        "gist"
    }
    fn name(&self) -> &str {
        "GitHub Gist"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("access_token", "Personal access token").help(
                "Create at https://github.com/settings/tokens (classic token with \"gist\" scope, or fine-grained with Gists read/write)",
            ),
            Field::text("description", "Description", ""),
            Field::bool("public", "Public gist", false),
            Field::bool("raw_url", "Return raw URL", false),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = cfg.str("access_token");
        if token.is_empty() {
            bail!("GitHub requires a personal access token to create gists");
        }
        let name = or_default(req.file_name.to_string(), "paste.txt");
        let body = json!({
            "description": cfg.str("description"),
            "public": cfg.bool("public"),
            "files": { name.as_str(): { "content": as_text(req)? } },
        });
        let resp = http::send_text(
            http::client()
                .post("https://api.github.com/gists")
                .bearer_auth(token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .json(&body),
        )?;
        let v: Value = serde_json::from_str(&resp)?;
        let raw = v["files"][name.as_str()]["raw_url"]
            .as_str()
            .map(str::to_string);
        let url = if cfg.bool("raw_url") { raw } else { None }
            .or_else(|| json_str(&v, "html_url"))
            .ok_or_else(|| anyhow!("No gist URL in response: {}", http::truncate(&resp, 300)))?;
        Ok(pasted(url, resp))
    }
}

// ---------------------------------------------------------------------------------------------
// Hastebin

struct Hastebin;

/// Document URL for a hastebin `key`. Toptal's hastebin.com serves documents under `/share/`,
/// self-hosted haste-server at the root.
fn hastebin_url(
    server: &str,
    key: &str,
    file_name: &str,
    raw: bool,
    use_extension: bool,
) -> String {
    let server = server.trim_end_matches('/');
    if raw {
        return format!("{server}/raw/{key}");
    }
    let host = url::Url::parse(server)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    let prefix = if host == "hastebin.com" || host == "www.toptal.com" {
        "share/"
    } else {
        ""
    };
    match extension(file_name).filter(|_| use_extension) {
        Some(ext) => format!("{server}/{prefix}{key}.{ext}"),
        None => format!("{server}/{prefix}{key}"),
    }
}

impl Service for Hastebin {
    fn id(&self) -> &str {
        "hastebin"
    }
    fn name(&self) -> &str {
        "Hastebin"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("server", "Server", "https://hastebin.com"),
            Field::password("token", "Bearer token").help("Required by hastebin.com (Toptal): https://www.toptal.com/developers/hastebin/documentation"),
            Field::bool("use_extension", "Append file extension (syntax highlighting)", true),
            Field::bool("raw_url", "Return raw URL", false),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let server = or_default(cfg.str("server"), "https://hastebin.com");
        let mut rb = http::client()
            .post(format!("{}/documents", server.trim_end_matches('/')))
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(as_text(req)?.to_string());
        let token = cfg.str("token");
        if !token.is_empty() {
            rb = rb.bearer_auth(token);
        }
        let resp = http::send_text(rb)?;
        let v: Value = serde_json::from_str(&resp)
            .with_context(|| format!("invalid response: {}", http::truncate(&resp, 300)))?;
        let key = json_str(&v, "key").ok_or_else(|| {
            anyhow!(
                "Hastebin: {}",
                json_str(&v, "message").unwrap_or(resp.clone())
            )
        })?;
        Ok(pasted(
            hastebin_url(
                &server,
                &key,
                req.file_name,
                cfg.bool("raw_url"),
                cfg.bool("use_extension"),
            ),
            resp,
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// OneTimeSecret

struct OneTimeSecret;
impl Service for OneTimeSecret {
    fn id(&self) -> &str {
        "onetimesecret"
    }
    fn name(&self) -> &str {
        "OneTimeSecret"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("server", "Server", "https://onetimesecret.com")
                .help("e.g. https://eu.onetimesecret.com or a self-hosted instance"),
            Field::text("username", "Username / email (optional)", ""),
            Field::password("api_key", "API key").help(
                "Generate at https://onetimesecret.com/account; leave empty for anonymous secrets",
            ),
            Field::number("ttl", "Lifetime (seconds)", 604_800),
            Field::password("passphrase", "Passphrase (optional)"),
            Field::text("recipient", "Email recipient (optional)", ""),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let server = or_default(cfg.str("server"), "https://onetimesecret.com");
        let server = server.trim_end_matches('/');
        let mut form = vec![("secret", as_text(req)?.to_string())];
        let ttl = cfg.int("ttl");
        if ttl > 0 {
            form.push(("ttl", ttl.to_string()));
        }
        for k in ["passphrase", "recipient"] {
            let v = cfg.str(k);
            if !v.is_empty() {
                form.push((k, v));
            }
        }
        let mut rb = http::client()
            .post(format!("{server}/api/v1/share"))
            .form(&form);
        let (user, key) = (cfg.str("username"), cfg.str("api_key"));
        if !user.is_empty() && !key.is_empty() {
            rb = rb.basic_auth(user, Some(key));
        }
        let resp = http::send_text(rb)?;
        let v: Value = serde_json::from_str(&resp)
            .with_context(|| format!("invalid response: {}", http::truncate(&resp, 300)))?;
        let secret = json_str(&v, "secret_key").ok_or_else(|| {
            anyhow!(
                "OneTimeSecret: {}",
                json_str(&v, "message").unwrap_or(resp.clone())
            )
        })?;
        Ok(UploadResult {
            url: format!("{server}/secret/{secret}"),
            deletion_url: json_str(&v, "metadata_key")
                .map(|m| format!("{server}/private/{m}"))
                .unwrap_or_default(),
            response: resp,
            is_url_expected: true,
            ..Default::default()
        })
    }
}

// ---------------------------------------------------------------------------------------------
// dpaste.org

struct Dpaste;
impl Service for Dpaste {
    fn id(&self) -> &str {
        "dpaste"
    }
    fn name(&self) -> &str {
        "dpaste.org"
    }
    fn categories(&self) -> &[Category] {
        TEXT
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("lexer", "Lexer", "_text")
                .help("Pygments lexer name (python, rust, …), _text for plain text or _markdown"),
            Field::choice(
                "expires",
                "Expires",
                vec![
                    ("onetime", "After one view"),
                    ("3600", "1 hour"),
                    ("86400", "1 day"),
                    ("604800", "1 week"),
                    ("2592000", "1 month"),
                    ("never", "Never"),
                ],
                "2592000",
            ),
            Field::bool("raw_url", "Return raw URL", false),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let resp = http::send_text(http::client().post("https://dpaste.org/api/").form(&[
            ("content", as_text(req)?.to_string()),
            ("lexer", or_default(cfg.str("lexer"), "_text")),
            ("expires", or_default(cfg.str("expires"), "2592000")),
            ("filename", req.file_name.to_string()),
            ("format", "url".into()),
        ]))?;
        let url = resp.trim().trim_matches('"').to_string();
        if !url.starts_with("http") {
            bail!("dpaste: {}", http::truncate(&url, 300));
        }
        Ok(pasted(
            if cfg.bool("raw_url") {
                format!("{}/raw", url.trim_end_matches('/'))
            } else {
                url
            },
            resp,
        ))
    }
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(Pastebin),
        Box::new(PasteEe),
        Box::new(Gist),
        Box::new(Hastebin),
        Box::new(OneTimeSecret),
        Box::new(Dpaste),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pastebin_raw_url() {
        assert_eq!(
            pastebin_raw("https://pastebin.com/AbCd1234"),
            "https://pastebin.com/raw/AbCd1234"
        );
    }

    #[test]
    fn hastebin_urls() {
        assert_eq!(
            hastebin_url("https://hastebin.com/", "abc", "x.rs", false, true),
            "https://hastebin.com/share/abc.rs"
        );
        assert_eq!(
            hastebin_url("https://hastebin.com", "abc", "x.rs", true, true),
            "https://hastebin.com/raw/abc"
        );
        assert_eq!(
            hastebin_url("https://paste.example.org", "abc", "notes", false, true),
            "https://paste.example.org/abc"
        );
        assert_eq!(
            hastebin_url("https://paste.example.org", "abc", "x.py", false, false),
            "https://paste.example.org/abc"
        );
    }

    #[test]
    fn rejects_binary() {
        let req = FileRequest {
            data: &[0xff, 0xfe, 0x00],
            file_name: "a.bin",
            mime: "application/octet-stream".into(),
        };
        assert!(as_text(&req).is_err());
        assert_eq!(extension("archive.tar.gz"), Some("gz"));
        assert_eq!(extension("README"), None);
    }
}
