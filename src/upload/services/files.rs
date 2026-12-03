//! File hosts: Catbox, Litterbox, Uguu, Pomf clones, 0x0.st, Pixeldrain, Gofile, SendSpace,
//! Plik, Streamable, Pushbullet, Jira, YouTube and generic PUT hosts (transfer.sh / oshi.at).

use crate::upload::custom::xml_select;
use crate::upload::http::{self, json_str, truncate};
use crate::upload::oauth::{self, OAuthEndpoints};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::multipart::Form;
use serde_json::{Value, json};

const FILE: &[Category] = &[Category::File];
/// Hosts that serve uploaded files directly (usable as image destinations too).
const IMAGE_FILE: &[Category] = &[Category::Image, Category::File];

fn result(url: impl Into<String>, response: String) -> UploadResult {
    UploadResult {
        url: url.into(),
        response,
        is_url_expected: true,
        ..Default::default()
    }
}

/// Plain-text responses that should be a URL (Catbox, 0x0.st, ...).
fn expect_url(text: &str, host: &str) -> Result<String> {
    let t = text.trim();
    if t.starts_with("http://") || t.starts_with("https://") {
        Ok(t.to_string())
    } else if t.is_empty() {
        bail!("{host} returned an empty response")
    } else {
        bail!("{host}: {}", truncate(t, 300))
    }
}

fn trim_base(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn cancelled(ctx: &UploadContext) -> Result<()> {
    if ctx.is_cancelled() {
        bail!("upload cancelled");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------
// Catbox / Litterbox
// ------------------------------------------------------------------------------------------

struct Catbox;
impl Service for Catbox {
    fn id(&self) -> &str {
        "catbox"
    }
    fn name(&self) -> &str {
        "Catbox"
    }
    fn categories(&self) -> &[Category] {
        IMAGE_FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("userhash", "User hash (optional)")
                .help("Found on catbox.moe → Manage account. Uploads are anonymous when empty."),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut form = Form::new().text("reqtype", "fileupload");
        let hash = cfg.str("userhash");
        if !hash.trim().is_empty() {
            form = form.text("userhash", hash.trim().to_string());
        }
        let form = form.part("fileToUpload", http::file_part(req, ctx)?);
        let text = http::send_text(
            http::client()
                .post("https://catbox.moe/user/api.php")
                .multipart(form),
        )?;
        Ok(result(expect_url(&text, "Catbox")?, text))
    }
}

struct Litterbox;
impl Service for Litterbox {
    fn id(&self) -> &str {
        "litterbox"
    }
    fn name(&self) -> &str {
        "Litterbox (temporary)"
    }
    fn categories(&self) -> &[Category] {
        IMAGE_FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::choice(
                "time",
                "Expires after",
                vec![
                    ("1h", "1 hour"),
                    ("12h", "12 hours"),
                    ("24h", "24 hours"),
                    ("72h", "72 hours"),
                ],
                "24h",
            )
            .help("Litterbox deletes the file automatically after this time."),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let time = match cfg.str("time").as_str() {
            t @ ("1h" | "12h" | "24h" | "72h") => t.to_string(),
            _ => "24h".to_string(),
        };
        let form = Form::new()
            .text("reqtype", "fileupload")
            .text("time", time)
            .part("fileToUpload", http::file_part(req, ctx)?);
        let text = http::send_text(
            http::client()
                .post("https://litterbox.catbox.moe/resources/internals/api.php")
                .multipart(form),
        )?;
        Ok(result(expect_url(&text, "Litterbox")?, text))
    }
}

// ------------------------------------------------------------------------------------------
// Pomf-style hosts (Uguu + generic)
// ------------------------------------------------------------------------------------------

/// Upload to a pomf-compatible endpoint (`files[]` field, `{"success":true,"files":[{"url":..}]}`).
fn pomf_upload(
    endpoint: &str,
    ctx: &UploadContext,
    req: &FileRequest,
    host: &str,
) -> Result<UploadResult> {
    let form = Form::new().part("files[]", http::file_part(req, ctx)?);
    let text = http::send_text(
        http::client()
            .post(endpoint)
            .header("Accept", "application/json")
            .multipart(form),
    )?;
    let url = parse_pomf(&text).with_context(|| format!("{host} upload failed"))?;
    Ok(result(url, text))
}

fn parse_pomf(text: &str) -> Result<String> {
    let v: Value = serde_json::from_str(text)
        .map_err(|_| anyhow!("unexpected response: {}", truncate(text, 300)))?;
    if v.get("success").and_then(Value::as_bool) == Some(false) {
        let msg = json_str(&v, "description")
            .or_else(|| json_str(&v, "error"))
            .unwrap_or_else(|| v.to_string());
        bail!("{msg}");
    }
    json_str(&v, "files.0.url")
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow!("no URL in response: {}", truncate(text, 300)))
}

struct Uguu;
impl Service for Uguu {
    fn id(&self) -> &str {
        "uguu"
    }
    fn name(&self) -> &str {
        "Uguu"
    }
    fn categories(&self) -> &[Category] {
        IMAGE_FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::info(
            "Anonymous temporary hosting on uguu.se (files are kept for 3 hours).",
        )]
    }
    fn upload_file(
        &self,
        _cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        pomf_upload("https://uguu.se/upload", ctx, req, "Uguu")
    }
}

const POMF_DEFAULT: &str = "https://pomf2.lain.la/upload.php";

struct Pomf;
impl Service for Pomf {
    fn id(&self) -> &str {
        "pomf"
    }
    fn name(&self) -> &str {
        "Pomf (compatible host)"
    }
    fn categories(&self) -> &[Category] {
        IMAGE_FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("upload_url", "Upload URL", POMF_DEFAULT)
            .help("Upload endpoint of any pomf clone, e.g. https://pomf2.lain.la/upload.php or https://qu.ax/upload.php")]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        cfg.get("upload_url").is_none() || !cfg.str("upload_url").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut url = cfg.str("upload_url").trim().to_string();
        if url.is_empty() {
            url = POMF_DEFAULT.into();
        }
        pomf_upload(&url, ctx, req, "Pomf")
    }
}

// ------------------------------------------------------------------------------------------
// 0x0.st
// ------------------------------------------------------------------------------------------

struct NullPointer;
impl Service for NullPointer {
    fn id(&self) -> &str {
        "0x0"
    }
    fn name(&self) -> &str {
        "0x0.st (The Null Pointer)"
    }
    fn categories(&self) -> &[Category] {
        IMAGE_FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("instance", "Instance URL", "https://0x0.st").help("Any instance running The Null Pointer"),
            Field::bool("secret", "Hard-to-guess URL", false).help("Generates a longer, secret file URL"),
            Field::text("expires", "Expires", "")
                .help("Hours until expiry (e.g. 24) or a Unix timestamp in milliseconds. Empty = default retention."),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        cfg.get("instance").is_none() || !cfg.str("instance").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut base = trim_base(&cfg.str("instance"));
        if base.is_empty() {
            base = "https://0x0.st".into();
        }
        let mut form = Form::new().part("file", http::file_part(req, ctx)?);
        if cfg.bool("secret") {
            form = form.text("secret", "");
        }
        let expires = cfg.str("expires").trim().to_string();
        if !expires.is_empty() {
            if expires.parse::<u64>().is_err() {
                bail!("0x0.st: 'Expires' must be a number (hours or epoch milliseconds)");
            }
            form = form.text("expires", expires);
        }
        let resp = http::client()
            .post(format!("{base}/"))
            .header(reqwest::header::USER_AGENT, http::USER_AGENT)
            .multipart(form)
            .send()
            .context("request failed")?;
        let token = resp
            .headers()
            .get("X-Token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let text = http::text_ok(resp)?;
        let url = expect_url(&text, "0x0.st")?;
        let response = match token {
            Some(t) => format!("{}\nManagement token (X-Token): {t}", text.trim()),
            None => text,
        };
        Ok(result(url, response))
    }
}

// ------------------------------------------------------------------------------------------
// Pixeldrain
// ------------------------------------------------------------------------------------------

struct Pixeldrain;
impl Service for Pixeldrain {
    fn id(&self) -> &str {
        "pixeldrain"
    }
    fn name(&self) -> &str {
        "Pixeldrain"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::password("api_key", "API key")
            .help("Create one at pixeldrain.com/user/api_keys. Pixeldrain no longer accepts anonymous uploads.")]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let url = format!(
            "https://pixeldrain.com/api/file/{}",
            urlencoding::encode(req.file_name)
        );
        let mut rb = http::client()
            .put(url)
            .header(reqwest::header::CONTENT_TYPE, &req.mime)
            .body(http::body(req.data, ctx));
        let key = cfg.str("api_key");
        if !key.trim().is_empty() {
            rb = rb.basic_auth("", Some(key.trim()));
        }
        let text = http::send_text(rb)?;
        let v: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        let id = json_str(&v, "id")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "Pixeldrain: {}",
                    json_str(&v, "message").unwrap_or_else(|| truncate(&text, 300))
                )
            })?;
        let mut r = result(format!("https://pixeldrain.com/u/{id}"), text);
        if req.mime.starts_with("image/") {
            r.thumbnail_url = format!("https://pixeldrain.com/api/file/{id}/thumbnail");
        }
        Ok(r)
    }
}

// ------------------------------------------------------------------------------------------
// Gofile
// ------------------------------------------------------------------------------------------

struct Gofile;
impl Service for Gofile {
    fn id(&self) -> &str {
        "gofile"
    }
    fn name(&self) -> &str {
        "Gofile"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("token", "Account token (optional)")
                .help("From gofile.io → My profile. Without a token a guest account is created per upload."),
            Field::text("folder_id", "Folder ID (optional)", "")
                .help("Upload into this folder (requires the account token)"),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = cfg.str("token").trim().to_string();
        let folder = cfg.str("folder_id").trim().to_string();
        let mut form = Form::new();
        if !folder.is_empty() {
            if token.is_empty() {
                bail!("Gofile: uploading into a folder requires an account token");
            }
            form = form.text("folderId", folder);
        }
        let form = form.part("file", http::file_part(req, ctx)?);
        let mut rb = http::client()
            .post("https://upload.gofile.io/uploadfile")
            .multipart(form);
        if !token.is_empty() {
            rb = rb.bearer_auth(token);
        }
        let text = http::send_text(rb)?;
        let v: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        if json_str(&v, "status").as_deref() != Some("ok") {
            bail!("Gofile: {}", truncate(&text, 300));
        }
        let url = json_str(&v, "data.downloadPage")
            .ok_or_else(|| anyhow!("Gofile: no downloadPage in response"))?;
        Ok(result(url, text))
    }
}

// ------------------------------------------------------------------------------------------
// SendSpace
// ------------------------------------------------------------------------------------------

/// Check a SendSpace `<result status=..>` response, extracting the error text on failure.
fn sendspace_check(xml: &str) -> Result<()> {
    match xml_select(xml, "/result/@status").as_deref() {
        Some("ok") => Ok(()),
        _ => {
            let err = xml_select(xml, "//error/@text")
                .or_else(|| xml_select(xml, "//error/@code").map(|c| format!("error code {c}")))
                .unwrap_or_else(|| truncate(xml.trim(), 300));
            bail!("SendSpace: {err}")
        }
    }
}

#[derive(Debug)]
struct SendSpaceUploadInfo {
    url: String,
    max_file_size: String,
    upload_identifier: String,
    extra_info: String,
}

fn sendspace_upload_info(xml: &str) -> Result<SendSpaceUploadInfo> {
    sendspace_check(xml)?;
    let attr = |a: &str| xml_select(xml, &format!("/result/upload/@{a}")).unwrap_or_default();
    let info = SendSpaceUploadInfo {
        url: attr("url"),
        max_file_size: attr("max_file_size"),
        upload_identifier: attr("upload_identifier"),
        extra_info: attr("extra_info"),
    };
    if info.url.is_empty() {
        bail!("SendSpace: no upload URL in response");
    }
    Ok(info)
}

struct SendSpace;
impl Service for SendSpace {
    fn id(&self) -> &str {
        "sendspace"
    }
    fn name(&self) -> &str {
        "SendSpace"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("api_key", "API key")
                .help("Request a free API key at sendspace.com/dev_apikeys.html"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let key = cfg.str("api_key").trim().to_string();
        if key.is_empty() {
            bail!("SendSpace API key is not set");
        }
        let xml = http::send_text(
            http::client()
                .get("https://api.sendspace.com/rest/")
                .query(&[
                    ("method", "anonymous.uploadGetInfo"),
                    ("api_key", key.as_str()),
                    ("api_version", "1.0"),
                    ("speed_limit", "0"),
                ]),
        )?;
        let info = sendspace_upload_info(&xml)?;
        if let Ok(max) = info.max_file_size.parse::<u64>()
            && max > 0
            && req.data.len() as u64 > max
        {
            bail!("SendSpace: file is larger than the allowed {max} bytes");
        }
        cancelled(ctx)?;
        let form = Form::new()
            .text("MAX_FILE_SIZE", info.max_file_size)
            .text("UPLOAD_IDENTIFIER", info.upload_identifier)
            .text("extra_info", info.extra_info)
            .part("userfile", http::file_part(req, ctx)?);
        let text = http::send_text(http::client().post(&info.url).multipart(form))?;
        sendspace_check(&text)?;
        let url = xml_select(&text, "//download_url")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("SendSpace: no download URL in response"))?;
        let mut r = result(url, text.clone());
        r.deletion_url = xml_select(&text, "//delete_url")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        Ok(r)
    }
}

// ------------------------------------------------------------------------------------------
// Plik
// ------------------------------------------------------------------------------------------

fn plik_upload_params(one_shot: bool, removable: bool, ttl: i64) -> Value {
    let mut v = json!({ "oneShot": one_shot, "removable": removable });
    if ttl != 0 {
        v["ttl"] = json!(ttl);
    }
    v
}

struct Plik;
impl Service for Plik {
    fn id(&self) -> &str {
        "plik"
    }
    fn name(&self) -> &str {
        "Plik"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("server", "Server URL", "")
                .help("Base URL of your Plik server, e.g. https://plik.example.com"),
            Field::password("token", "User token (optional)")
                .help("Plik → Tokens; required if the server needs authentication"),
            Field::bool("one_shot", "One shot (delete after first download)", false),
            Field::bool("removable", "Removable (anyone can delete)", false),
            Field::number("ttl", "Time to live (seconds)", 0)
                .help("0 = server default, -1 = never expire (if allowed)"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("server").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let base = trim_base(&cfg.str("server"));
        if base.is_empty() {
            bail!("Plik server URL is not set");
        }
        let token = cfg.str("token").trim().to_string();
        let client = http::client();
        let auth = |rb: reqwest::blocking::RequestBuilder| {
            if token.is_empty() {
                rb
            } else {
                rb.header("X-PlikToken", token.as_str())
            }
        };
        let params =
            plik_upload_params(cfg.bool("one_shot"), cfg.bool("removable"), cfg.int("ttl"));
        let upload = http::send_json(auth(client.post(format!("{base}/upload")).json(&params)))
            .context("Plik: creating upload")?;
        let upload_id =
            json_str(&upload, "id").ok_or_else(|| anyhow!("Plik: no upload id in response"))?;
        let upload_token = json_str(&upload, "uploadToken").unwrap_or_default();
        cancelled(ctx)?;

        let form = Form::new().part("file", http::file_part(req, ctx)?);
        let mut rb = auth(
            client
                .post(format!("{base}/file/{upload_id}"))
                .multipart(form),
        );
        if !upload_token.is_empty() {
            rb = rb.header("X-UploadToken", upload_token.as_str());
        }
        let text = http::send_text(rb)?;
        let file: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        let file_id =
            json_str(&file, "id").ok_or_else(|| anyhow!("Plik: no file id in response"))?;
        let name = json_str(&file, "fileName").unwrap_or_else(|| req.file_name.to_string());
        let url = format!(
            "{base}/file/{upload_id}/{file_id}/{}",
            urlencoding::encode(&name)
        );
        let mut r = result(url, text);
        if cfg.bool("removable") || !upload_token.is_empty() {
            // Web UI page of the upload (management incl. delete when the token is present).
            r.deletion_url = if upload_token.is_empty() {
                format!("{base}/#/?id={upload_id}")
            } else {
                format!("{base}/#/?id={upload_id}&uploadToken={upload_token}")
            };
        }
        Ok(r)
    }
}

// ------------------------------------------------------------------------------------------
// Streamable
// ------------------------------------------------------------------------------------------

struct Streamable;
impl Service for Streamable {
    fn id(&self) -> &str {
        "streamable"
    }
    fn name(&self) -> &str {
        "Streamable"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::info("Video files only."),
            Field::text("email", "Email", "").help("Your Streamable account email"),
            Field::password("password", "Password"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("email").trim().is_empty() && !cfg.str("password").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !req.mime.starts_with("video/") {
            bail!("Streamable only accepts video files");
        }
        let form = Form::new().part("file", http::file_part(req, ctx)?);
        let mut rb = http::client()
            .post("https://api.streamable.com/upload")
            .multipart(form);
        let email = cfg.str("email").trim().to_string();
        if !email.is_empty() {
            rb = rb.basic_auth(email, Some(cfg.str("password")));
        }
        let text = http::send_text(rb)?;
        let v: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        let code = json_str(&v, "shortcode")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Streamable: {}", truncate(&text, 300)))?;
        Ok(result(format!("https://streamable.com/{code}"), text))
    }
}

// ------------------------------------------------------------------------------------------
// Pushbullet
// ------------------------------------------------------------------------------------------

struct Pushbullet;
impl Service for Pushbullet {
    fn id(&self) -> &str {
        "pushbullet"
    }
    fn name(&self) -> &str {
        "Pushbullet"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("access_token", "Access token")
                .help("pushbullet.com → Settings → Account → Create access token"),
            Field::text("device_iden", "Device identifier (empty = all devices)", "")
                .help("The iden of the target device (see GET /v2/devices)"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = cfg.str("access_token").trim().to_string();
        if token.is_empty() {
            bail!("Pushbullet access token is not set");
        }
        let client = http::client();
        let up = http::send_json(
            client
                .post("https://api.pushbullet.com/v2/upload-request")
                .header("Access-Token", token.as_str())
                .json(&json!({ "file_name": req.file_name, "file_type": req.mime })),
        )?;
        let upload_url = json_str(&up, "upload_url")
            .ok_or_else(|| anyhow!("Pushbullet: no upload_url in response"))?;
        let file_url = json_str(&up, "file_url")
            .ok_or_else(|| anyhow!("Pushbullet: no file_url in response"))?;
        cancelled(ctx)?;

        // Legacy responses carry S3 form fields in `data`; they must precede the file part.
        let mut form = Form::new();
        if let Some(data) = up.get("data").and_then(Value::as_object) {
            for (k, v) in data {
                form = form.text(
                    k.clone(),
                    v.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string()),
                );
            }
        }
        let form = form.part("file", http::file_part(req, ctx)?);
        http::send_text(client.post(&upload_url).multipart(form))
            .context("Pushbullet: uploading file")?;

        let mut push = json!({
            "type": "file",
            "file_name": json_str(&up, "file_name").unwrap_or_else(|| req.file_name.to_string()),
            "file_type": json_str(&up, "file_type").unwrap_or_else(|| req.mime.clone()),
            "file_url": file_url,
        });
        let dev = cfg.str("device_iden").trim().to_string();
        if !dev.is_empty() {
            push["device_iden"] = json!(dev);
        }
        let text = http::send_text(
            client
                .post("https://api.pushbullet.com/v2/pushes")
                .header("Access-Token", token.as_str())
                .json(&push),
        )?;
        Ok(result(file_url, text))
    }
}

// ------------------------------------------------------------------------------------------
// Jira
// ------------------------------------------------------------------------------------------

/// Build an issue key from user input: a full key ("PROJ-12") is kept, a bare number is
/// appended to the prefix ("PROJ-" + "12").
fn jira_issue_key(prefix: &str, input: &str) -> String {
    let input = input.trim();
    let prefix = prefix.trim();
    let is_full_key = input
        .split_once('-')
        .map(|(p, n)| {
            !p.is_empty()
                && p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && !n.is_empty()
        })
        .unwrap_or(false);
    if is_full_key || prefix.is_empty() {
        input.to_uppercase()
    } else if prefix.ends_with('-') {
        format!("{}{input}", prefix.to_uppercase())
    } else {
        format!("{}-{input}", prefix.to_uppercase())
    }
}

struct Jira;
impl Service for Jira {
    fn id(&self) -> &str {
        "jira"
    }
    fn name(&self) -> &str {
        "Jira (attachment)"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("base_url", "Site URL", "").help("e.g. https://your-team.atlassian.net"),
            Field::text("email", "Account email", ""),
            Field::password("api_token", "API token")
                .help("Create at id.atlassian.com/manage-profile/security/api-tokens"),
            Field::text("issue_prefix", "Issue key prefix", "")
                .help("Project key such as PROJ-; a bare issue number is appended to it"),
            Field::text("issue", "Default issue", "")
                .help("Issue number or full key (e.g. 42 or PROJ-42)"),
            Field::bool("ask_issue", "Ask for the issue on every upload", true),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        ["base_url", "email", "api_token"]
            .iter()
            .all(|k| !cfg.str(k).trim().is_empty())
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let base = trim_base(&cfg.str("base_url"));
        if base.is_empty() {
            bail!("Jira site URL is not set");
        }
        let prefix = cfg.str("issue_prefix");
        let mut issue = cfg.str("issue");
        if cfg.bool("ask_issue")
            && let Some(p) = &ctx.prompt
        {
            let default = jira_issue_key(&prefix, &issue);
            match p(
                "Jira issue key",
                if issue.trim().is_empty() {
                    prefix.trim()
                } else {
                    &default
                },
            ) {
                Some(v) => issue = v,
                None => bail!("upload cancelled"),
            }
        }
        let key = jira_issue_key(&prefix, &issue);
        if key.is_empty() || key.ends_with('-') {
            bail!("No Jira issue key given");
        }
        let form = Form::new().part("file", http::file_part(req, ctx)?);
        let text = http::send_text(
            http::client()
                .post(format!(
                    "{base}/rest/api/3/issue/{}/attachments",
                    urlencoding::encode(&key)
                ))
                .basic_auth(cfg.str("email").trim(), Some(cfg.str("api_token").trim()))
                .header("X-Atlassian-Token", "no-check")
                .header("Accept", "application/json")
                .multipart(form),
        )?;
        let v: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        let url = json_str(&v, "0.content")
            .ok_or_else(|| anyhow!("Jira: no attachment URL in response"))?;
        let mut r = result(url, text);
        r.thumbnail_url = json_str(&v, "0.thumbnail").unwrap_or_default();
        Ok(r)
    }
}

// ------------------------------------------------------------------------------------------
// YouTube
// ------------------------------------------------------------------------------------------

const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

fn youtube_metadata(file_name: &str, description: &str, privacy: &str) -> Value {
    let title = std::path::Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "WaylandShot recording".into());
    // YouTube limits titles to 100 characters and forbids angle brackets.
    let title: String = title.replace(['<', '>'], "").chars().take(100).collect();
    let privacy = match privacy {
        "public" | "unlisted" | "private" => privacy,
        _ => "unlisted",
    };
    json!({
        "snippet": { "title": title, "description": description },
        "status": { "privacyStatus": privacy },
    })
}

struct YouTube;
impl Service for YouTube {
    fn id(&self) -> &str {
        "youtube"
    }
    fn name(&self) -> &str {
        "YouTube"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("client_id", "OAuth client ID", "")
                .help("Google Cloud Console → APIs & Services → Credentials → OAuth client ID (type: Desktop app), with the YouTube Data API v3 enabled"),
            Field::password("client_secret", "OAuth client secret"),
            Field::action("authorize", "Log in with Google"),
            Field::choice(
                "privacy",
                "Privacy",
                vec![("public", "Public"), ("unlisted", "Unlisted"), ("private", "Private")],
                "unlisted",
            ),
            Field::text("description", "Description", "Uploaded with WaylandShot"),
            Field::bool("short_link", "Use short youtu.be link", true),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("client_id").is_empty() && !cfg.str("access_token").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "authorize" => oauth::authorize(
                cfg,
                &OAuthEndpoints {
                    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                    token_url: GOOGLE_TOKEN_URL,
                    scope: "https://www.googleapis.com/auth/youtube.upload",
                    extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
                    use_pkce: true,
                    fixed_port: None,
                },
            ),
            other => bail!("unknown action {other}"),
        }
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !req.mime.starts_with("video/") {
            bail!("YouTube only accepts video files");
        }
        let token = oauth::access_token(cfg, GOOGLE_TOKEN_URL)?;
        let client = http::client();
        let meta = youtube_metadata(req.file_name, &cfg.str("description"), &cfg.str("privacy"));
        let resp = client
            .post("https://www.googleapis.com/upload/youtube/v3/videos")
            .query(&[("uploadType", "resumable"), ("part", "snippet,status")])
            .bearer_auth(&token)
            .header("X-Upload-Content-Length", req.data.len().to_string())
            .header("X-Upload-Content-Type", &req.mime)
            .json(&meta)
            .send()
            .context("request failed")?;
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let text = http::text_ok(resp)?;
        let location = location.ok_or_else(|| {
            anyhow!(
                "YouTube: no resumable session URL ({})",
                truncate(&text, 300)
            )
        })?;
        cancelled(ctx)?;

        let text = http::send_text(
            client
                .put(&location)
                .bearer_auth(&token)
                .header(reqwest::header::CONTENT_TYPE, &req.mime)
                .body(http::body(req.data, ctx)),
        )?;
        let v: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid response: {}", truncate(&text, 300)))?;
        let id = json_str(&v, "id").ok_or_else(|| anyhow!("YouTube: no video id in response"))?;
        let url = if cfg.get("short_link").is_none() || cfg.bool("short_link") {
            format!("https://youtu.be/{id}")
        } else {
            format!("https://www.youtube.com/watch?v={id}")
        };
        let mut r = result(url, text);
        r.thumbnail_url = format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg");
        Ok(r)
    }
}

// ------------------------------------------------------------------------------------------
// Generic PUT host (transfer.sh, oshi.at, ...)
// ------------------------------------------------------------------------------------------

/// Pick the file URL out of a PUT host response: transfer.sh returns just the URL, oshi.at
/// returns lines like `MANAGE: <url>` / `DL: <url>`.
fn put_host_url(text: &str) -> Option<String> {
    let urls: Vec<(&str, &str)> = text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let start = line.find("http://").or_else(|| line.find("https://"))?;
            let url = line[start..].split_whitespace().next()?;
            Some((line[..start].trim().trim_end_matches(':').trim(), url))
        })
        .collect();
    urls.iter()
        .find(|(label, _)| {
            label.eq_ignore_ascii_case("DL") || label.eq_ignore_ascii_case("download")
        })
        .or_else(|| urls.iter().find(|(label, _)| label.is_empty()))
        .or_else(|| {
            urls.iter()
                .find(|(label, _)| !label.eq_ignore_ascii_case("MANAGE"))
        })
        .or(urls.first())
        .map(|(_, u)| u.to_string())
}

struct PutHost;
impl Service for PutHost {
    fn id(&self) -> &str {
        "put-host"
    }
    fn name(&self) -> &str {
        "Generic PUT host (transfer.sh, oshi.at)"
    }
    fn categories(&self) -> &[Category] {
        FILE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("base_url", "Base URL", "https://transfer.sh")
                .help("Files are uploaded with HTTP PUT to <base URL>/<file name>; the response must contain the URL"),
            Field::number("max_days", "Max days (0 = server default)", 0).help("Sent as the Max-Days header (transfer.sh)"),
            Field::number("max_downloads", "Max downloads (0 = unlimited)", 0).help("Sent as the Max-Downloads header (transfer.sh)"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        cfg.get("base_url").is_none() || !cfg.str("base_url").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut base = trim_base(&cfg.str("base_url"));
        if base.is_empty() {
            base = "https://transfer.sh".into();
        }
        let mut rb = http::client()
            .put(format!("{base}/{}", urlencoding::encode(req.file_name)))
            .header(reqwest::header::CONTENT_TYPE, &req.mime)
            .body(http::body(req.data, ctx));
        if cfg.int("max_days") > 0 {
            rb = rb.header("Max-Days", cfg.int("max_days").to_string());
        }
        if cfg.int("max_downloads") > 0 {
            rb = rb.header("Max-Downloads", cfg.int("max_downloads").to_string());
        }
        let resp = rb.send().context("request failed")?;
        let delete = resp
            .headers()
            .get("X-Url-Delete")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let text = http::text_ok(resp)?;
        let url = put_host_url(&text)
            .ok_or_else(|| anyhow!("no URL in response: {}", truncate(text.trim(), 300)))?;
        let mut r = result(url, text);
        r.deletion_url = delete.unwrap_or_default();
        Ok(r)
    }
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(Catbox),
        Box::new(Litterbox),
        Box::new(Uguu),
        Box::new(Pomf),
        Box::new(NullPointer),
        Box::new(Pixeldrain),
        Box::new(Gofile),
        Box::new(SendSpace),
        Box::new(Plik),
        Box::new(Streamable),
        Box::new(Pushbullet),
        Box::new(Jira),
        Box::new(YouTube),
        Box::new(PutHost),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let s = services();
        let mut ids: Vec<&str> = s.iter().map(|s| s.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), s.len());
        assert!(
            s.iter()
                .any(|s| s.id() == "catbox" && s.is_configured(&json!({})))
        );
    }

    #[test]
    fn expect_url_accepts_urls_only() {
        assert_eq!(
            expect_url(" https://files.catbox.moe/abc.png\n", "x").unwrap(),
            "https://files.catbox.moe/abc.png"
        );
        assert!(expect_url("No file uploaded", "x").is_err());
        assert!(expect_url("", "x").is_err());
    }

    #[test]
    fn pomf_response() {
        let ok = r#"{"success":true,"files":[{"hash":"h","name":"a.png","url":"https://a.b/x.png","size":3}]}"#;
        assert_eq!(parse_pomf(ok).unwrap(), "https://a.b/x.png");
        let err = r#"{"success":false,"errorcode":400,"description":"No input file(s)"}"#;
        assert!(
            parse_pomf(err)
                .unwrap_err()
                .to_string()
                .contains("No input file")
        );
        assert!(parse_pomf("<html>").is_err());
    }

    #[test]
    fn sendspace_xml() {
        let info = r#"<?xml version="1.0" encoding="UTF-8"?>
<result method="anonymous.uploadGetInfo" status="ok">
  <upload url="https://fs08u.sendspace.com/upload?SPEED_LIMIT=0" progress_url="https://p" max_file_size="314572800" upload_identifier="123.abc" extra_info="xyz" />
</result>"#;
        let i = sendspace_upload_info(info).unwrap();
        assert_eq!(i.url, "https://fs08u.sendspace.com/upload?SPEED_LIMIT=0");
        assert_eq!(i.max_file_size, "314572800");
        assert_eq!(i.upload_identifier, "123.abc");
        assert_eq!(i.extra_info, "xyz");

        let fail = r#"<result method="anonymous.uploadGetInfo" status="fail"><error code="6" text="API_KEY_INVALID" /></result>"#;
        assert!(
            sendspace_upload_info(fail)
                .unwrap_err()
                .to_string()
                .contains("API_KEY_INVALID")
        );

        let done = r#"<result method="upload" status="ok"><download_url>https://www.sendspace.com/file/abc</download_url><delete_url>https://www.sendspace.com/delete/abc/def</delete_url></result>"#;
        assert!(sendspace_check(done).is_ok());
        assert_eq!(
            xml_select(done, "//download_url").unwrap(),
            "https://www.sendspace.com/file/abc"
        );
    }

    #[test]
    fn plik_params() {
        assert_eq!(
            plik_upload_params(true, false, 0),
            json!({"oneShot": true, "removable": false})
        );
        assert_eq!(plik_upload_params(false, true, 3600)["ttl"], json!(3600));
    }

    #[test]
    fn jira_keys() {
        assert_eq!(jira_issue_key("PROJ-", "42"), "PROJ-42");
        assert_eq!(jira_issue_key("proj", "42"), "PROJ-42");
        assert_eq!(jira_issue_key("PROJ-", "OTHER-7"), "OTHER-7");
        assert_eq!(jira_issue_key("", "abc-1"), "ABC-1");
        assert_eq!(jira_issue_key("PROJ-", ""), "PROJ-");
    }

    #[test]
    fn youtube_meta() {
        let m = youtube_metadata("clip <1>.mp4", "d", "bogus");
        assert_eq!(m["snippet"]["title"], "clip 1");
        assert_eq!(m["status"]["privacyStatus"], "unlisted");
        assert_eq!(
            youtube_metadata(".mp4", "", "private")["status"]["privacyStatus"],
            "private"
        );
        let long = format!("{}.webm", "a".repeat(150));
        assert_eq!(
            youtube_metadata(&long, "", "public")["snippet"]["title"]
                .as_str()
                .unwrap()
                .len(),
            100
        );
    }

    #[test]
    fn put_host_responses() {
        assert_eq!(
            put_host_url("https://transfer.sh/abc/a.png\n").unwrap(),
            "https://transfer.sh/abc/a.png"
        );
        let oshi = "MANAGE: https://oshi.at/a/0123abcd\nDL: https://oshi.at/xyz/a.png\n";
        assert_eq!(put_host_url(oshi).unwrap(), "https://oshi.at/xyz/a.png");
        assert_eq!(
            put_host_url("MANAGE: https://h/m\n").unwrap(),
            "https://h/m"
        );
        assert!(put_host_url("error").is_none());
    }
}
