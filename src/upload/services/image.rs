//! Image hosts: Imgur, Chevereto, vgy.me, Flickr, Google Photos, ImgBB.

use crate::upload::http::{self, json_str};
use crate::upload::oauth::{self, OAuthEndpoints};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::multipart::Form;
use serde_json::{Value, json};

const IMAGE: &[Category] = &[Category::Image];

/// Result with the direct link or the page link as main URL, depending on `direct_link`.
fn image_result(
    cfg: &Value,
    direct: Option<String>,
    page: Option<String>,
    thumb: Option<String>,
    delete: Option<String>,
    response: String,
) -> Result<UploadResult> {
    let (first, second) = if cfg.bool("direct_link") {
        (direct, page)
    } else {
        (page, direct)
    };
    let url = first
        .or(second)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow!("No URL in response: {}", http::truncate(&response, 300)))?;
    Ok(UploadResult {
        url,
        thumbnail_url: thumb.unwrap_or_default(),
        deletion_url: delete.unwrap_or_default(),
        response,
        is_url_expected: true,
        ..Default::default()
    })
}

fn parse_json(text: &str) -> Result<Value> {
    serde_json::from_str(text)
        .with_context(|| format!("invalid JSON response: {}", http::truncate(text, 300)))
}

// ---------------------------------------------------------------------------------------------
// Imgur

const IMGUR_TOKEN_URL: &str = "https://api.imgur.com/oauth2/token";
const IMGUR_REDIRECT_PORT: u16 = 53682;

struct Imgur;

/// Build the result from an Imgur `/3/image` response (`data.link`, `data.id`, `data.deletehash`).
fn imgur_result(cfg: &Value, v: &Value, response: String) -> Result<UploadResult> {
    let id = json_str(v, "data.id").ok_or_else(|| {
        anyhow!(
            "Imgur: {}",
            json_str(v, "data.error.message")
                .or_else(|| json_str(v, "data.error"))
                .unwrap_or(response.clone())
        )
    })?;
    let thumb_type = cfg.str("thumbnail_type");
    let thumb =
        (!thumb_type.is_empty()).then(|| format!("https://i.imgur.com/{id}{thumb_type}.jpg"));
    let delete = json_str(v, "data.deletehash").map(|h| format!("https://imgur.com/delete/{h}"));
    image_result(
        cfg,
        json_str(v, "data.link"),
        Some(format!("https://imgur.com/{id}")),
        thumb,
        delete,
        response,
    )
}

impl Service for Imgur {
    fn id(&self) -> &str {
        "imgur"
    }
    fn name(&self) -> &str {
        "Imgur"
    }
    fn categories(&self) -> &[Category] {
        &[Category::Image, Category::File]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::choice("account_type", "Account", vec![("anonymous", "Anonymous"), ("user", "User account (OAuth)")], "anonymous"),
            Field::text("client_id", "Client ID", "").help(
                "Register an application at https://api.imgur.com/oauth2/addclient (type \"OAuth 2 authorization with a callback URL\", callback http://127.0.0.1:53682/).",
            ),
            Field::password("client_secret", "Client secret").help("Only needed for user account uploads"),
            Field::action("authorize", "Log in to Imgur"),
            Field::text("album_id", "Album ID (optional)", "").help("Album ID for account uploads, album deletehash for anonymous ones"),
            Field::bool("direct_link", "Use direct link (i.imgur.com)", true),
            Field::choice(
                "thumbnail_type",
                "Thumbnail",
                vec![
                    ("s", "Small square (90×90)"),
                    ("b", "Big square (160×160)"),
                    ("t", "Small (160)"),
                    ("m", "Medium (320)"),
                    ("l", "Large (640)"),
                    ("h", "Huge (1024)"),
                ],
                "l",
            ),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("client_id").is_empty()
            && (cfg.str("account_type") != "user" || !cfg.str("access_token").is_empty())
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let auth = if cfg.str("account_type") == "user" {
            format!("Bearer {}", oauth::access_token(cfg, IMGUR_TOKEN_URL)?)
        } else {
            let id = cfg.str("client_id");
            if id.is_empty() {
                bail!("Imgur client ID is not set");
            }
            format!("Client-ID {id}")
        };
        let field = if req.mime.starts_with("video/") {
            "video"
        } else {
            "image"
        };
        let mut form = Form::new()
            .text("type", "file")
            .text("name", req.file_name.to_string())
            .part(field, http::file_part(req, ctx)?);
        let album = cfg.str("album_id");
        if !album.is_empty() {
            form = form.text("album", album);
        }
        let text = http::send_text(
            http::client()
                .post("https://api.imgur.com/3/image")
                .header("Authorization", auth)
                .multipart(form),
        )?;
        imgur_result(cfg, &parse_json(&text)?, text)
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "authorize" => {
                oauth::authorize(
                    cfg,
                    &OAuthEndpoints {
                        auth_url: "https://api.imgur.com/oauth2/authorize",
                        token_url: IMGUR_TOKEN_URL,
                        scope: "",
                        extra_auth_params: &[],
                        use_pkce: false,
                        fixed_port: Some(IMGUR_REDIRECT_PORT),
                    },
                )?;
                cfg.set("account_type", "user");
                Ok("Logged in to Imgur".into())
            }
            _ => bail!("unknown action {action}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Chevereto

struct Chevereto;
impl Service for Chevereto {
    fn id(&self) -> &str {
        "chevereto"
    }
    fn name(&self) -> &str {
        "Chevereto"
    }
    fn categories(&self) -> &[Category] {
        IMAGE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("host", "Website URL", "https://example.com").help("Base URL of the Chevereto installation; the API key is in Dashboard → Settings → API"),
            Field::password("api_key", "API key"),
            Field::bool("direct_link", "Use direct link", true),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("host").is_empty() && !cfg.str("api_key").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let api = format!("{}/api/1/upload", cfg.str("host").trim_end_matches('/'));
        // The key goes into the form body (like ShareX does), not the URL.
        let form = Form::new()
            .text("key", cfg.str("api_key"))
            .text("format", "json")
            .part("source", http::file_part(req, ctx)?);
        let text = http::send_text(http::client().post(api).multipart(form))?;
        let v = parse_json(&text)?;
        if let Some(err) = json_str(&v, "error.message") {
            bail!("Chevereto: {err}");
        }
        image_result(
            cfg,
            json_str(&v, "image.url"),
            json_str(&v, "image.url_viewer"),
            json_str(&v, "image.thumb.url"),
            json_str(&v, "image.delete_url"),
            text,
        )
    }
}

// ---------------------------------------------------------------------------------------------
// vgy.me

struct Vgyme;
impl Service for Vgyme {
    fn id(&self) -> &str {
        "vgyme"
    }
    fn name(&self) -> &str {
        "vgy.me"
    }
    fn categories(&self) -> &[Category] {
        IMAGE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("userkey", "User key").help(
                "Optional; find it at https://vgy.me/account/details to upload into your account",
            ),
            Field::bool("direct_link", "Use direct link", true),
        ]
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut form = Form::new().part("file", http::file_part(req, ctx)?);
        let key = cfg.str("userkey");
        if !key.is_empty() {
            form = form.text("userkey", key);
        }
        let text = http::send_text(http::client().post("https://vgy.me/upload").multipart(form))?;
        let v = parse_json(&text)?;
        if v.get("error").and_then(Value::as_bool) == Some(true) {
            bail!(
                "vgy.me: {}",
                v.get("messages").map(Value::to_string).unwrap_or(text)
            );
        }
        image_result(
            cfg,
            json_str(&v, "image"),
            json_str(&v, "url"),
            None,
            json_str(&v, "delete"),
            text,
        )
    }
}

// ---------------------------------------------------------------------------------------------
// ImgBB

struct ImgBb;
impl Service for ImgBb {
    fn id(&self) -> &str {
        "imgbb"
    }
    fn name(&self) -> &str {
        "ImgBB"
    }
    fn categories(&self) -> &[Category] {
        IMAGE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("api_key", "API key").help("Get one at https://api.imgbb.com/"),
            Field::number("expiration", "Auto-delete after (seconds, 0 = never)", 0)
                .help("60 – 15552000 seconds"),
            Field::bool("direct_link", "Use direct link", true),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let mut query = vec![("key", cfg.str("api_key"))];
        let exp = cfg.int("expiration");
        if exp > 0 {
            query.push(("expiration", exp.clamp(60, 15_552_000).to_string()));
        }
        let name = req
            .file_name
            .rsplit_once('.')
            .map_or(req.file_name, |(n, _)| n)
            .to_string();
        let form = Form::new()
            .text("name", name)
            .part("image", http::file_part(req, ctx)?);
        let text = http::send_text(
            http::client()
                .post("https://api.imgbb.com/1/upload")
                .query(&query)
                .multipart(form),
        )?;
        let v = parse_json(&text)?;
        image_result(
            cfg,
            json_str(&v, "data.url"),
            json_str(&v, "data.url_viewer"),
            json_str(&v, "data.thumb.url"),
            json_str(&v, "data.delete_url"),
            text,
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Google Photos

const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const PHOTOS_API: &str = "https://photoslibrary.googleapis.com/v1";

struct GooglePhotos;
impl Service for GooglePhotos {
    fn id(&self) -> &str {
        "googlephotos"
    }
    fn name(&self) -> &str {
        "Google Photos"
    }
    fn categories(&self) -> &[Category] {
        IMAGE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("client_id", "Client ID", "").help(
                "In the Google Cloud console enable the Photos Library API and create an OAuth client ID of type \"Desktop app\".",
            ),
            Field::password("client_secret", "Client secret"),
            Field::action("authorize", "Log in to Google"),
            Field::text("album_id", "Album ID (optional)", "").help("Only albums created by this app can be used"),
            Field::text("album_name", "New album name", "WaylandShot"),
            Field::action("create_album", "Create album and use it"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = oauth::access_token(cfg, GOOGLE_TOKEN_URL)?;
        let upload_token = http::send_text(
            http::client()
                .post(format!("{PHOTOS_API}/uploads"))
                .bearer_auth(&token)
                .header("Content-Type", "application/octet-stream")
                .header("X-Goog-Upload-Content-Type", &req.mime)
                .header("X-Goog-Upload-Protocol", "raw")
                .body(http::body(req.data, ctx)),
        )?;
        let mut body = json!({ "newMediaItems": [{ "simpleMediaItem": { "fileName": req.file_name, "uploadToken": upload_token.trim() } }] });
        let album = cfg.str("album_id");
        if !album.is_empty() {
            body["albumId"] = json!(album);
        }
        let text = http::send_text(
            http::client()
                .post(format!("{PHOTOS_API}/mediaItems:batchCreate"))
                .bearer_auth(&token)
                .json(&body),
        )?;
        let v = parse_json(&text)?;
        let item = &v["newMediaItemResults"][0];
        let url = json_str(item, "mediaItem.productUrl").ok_or_else(|| {
            anyhow!(
                "Google Photos: {}",
                json_str(item, "status.message").unwrap_or_else(|| text.clone())
            )
        })?;
        Ok(UploadResult {
            url,
            response: text,
            is_url_expected: true,
            ..Default::default()
        })
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "authorize" => oauth::authorize(
                cfg,
                &OAuthEndpoints {
                    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                    token_url: GOOGLE_TOKEN_URL,
                    scope: "https://www.googleapis.com/auth/photoslibrary.appendonly",
                    extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
                    use_pkce: true,
                    fixed_port: None,
                },
            ),
            "create_album" => {
                let token = oauth::access_token(cfg, GOOGLE_TOKEN_URL)?;
                let mut title = cfg.str("album_name");
                if title.is_empty() {
                    title = "WaylandShot".into();
                }
                let v = http::send_json(
                    http::client()
                        .post(format!("{PHOTOS_API}/albums"))
                        .bearer_auth(token)
                        .json(&json!({ "album": { "title": title } })),
                )?;
                let id =
                    json_str(&v, "id").ok_or_else(|| anyhow!("No album ID in response: {v}"))?;
                cfg.set("album_id", id.clone());
                Ok(format!("Created album \"{title}\" ({id})"))
            }
            _ => bail!("unknown action {action}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Flickr (OAuth 1.0a)

/// OAuth 1.0a request signing (RFC 5849, HMAC-SHA1).
mod oauth1 {
    use base64::Engine;
    use hmac::{Hmac, Mac};
    use rand::distributions::{Alphanumeric, DistString};

    pub struct Credentials<'a> {
        pub consumer_key: &'a str,
        pub consumer_secret: &'a str,
        pub token: &'a str,
        pub token_secret: &'a str,
    }

    /// RFC 3986 percent-encoding as required by RFC 5849 §3.6.
    pub fn encode(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    /// Signature base string (§3.4.1); `url` must not contain a query (pass those in `params`).
    pub fn base_string(method: &str, url: &str, params: &[(String, String)]) -> String {
        let mut enc: Vec<(String, String)> =
            params.iter().map(|(k, v)| (encode(k), encode(v))).collect();
        enc.sort();
        let joined = enc
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        format!(
            "{}&{}&{}",
            method.to_ascii_uppercase(),
            encode(url),
            encode(&joined)
        )
    }

    pub fn hmac_sha1(base: &str, consumer_secret: &str, token_secret: &str) -> String {
        let key = format!("{}&{}", encode(consumer_secret), encode(token_secret));
        let mut mac = Hmac::<sha1::Sha1>::new_from_slice(key.as_bytes())
            .expect("HMAC accepts any key length");
        mac.update(base.as_bytes());
        base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
    }

    impl Credentials<'_> {
        /// Return `params` plus all `oauth_*` protocol parameters including the signature.
        pub fn sign(
            &self,
            method: &str,
            url: &str,
            params: Vec<(String, String)>,
        ) -> Vec<(String, String)> {
            let nonce = Alphanumeric.sample_string(&mut rand::thread_rng(), 32);
            self.sign_with(
                method,
                url,
                params,
                &nonce,
                &jiff::Timestamp::now().as_second().to_string(),
            )
        }

        pub fn sign_with(
            &self,
            method: &str,
            url: &str,
            mut params: Vec<(String, String)>,
            nonce: &str,
            timestamp: &str,
        ) -> Vec<(String, String)> {
            let mut add = |k: &str, v: &str| params.push((k.to_string(), v.to_string()));
            add("oauth_consumer_key", self.consumer_key);
            add("oauth_nonce", nonce);
            add("oauth_signature_method", "HMAC-SHA1");
            add("oauth_timestamp", timestamp);
            if !self.token.is_empty() {
                add("oauth_token", self.token);
            }
            let sig = hmac_sha1(
                &base_string(method, url, &params),
                self.consumer_secret,
                self.token_secret,
            );
            params.push(("oauth_signature".into(), sig));
            params
        }
    }
}

const FLICKR_OAUTH: &str = "https://www.flickr.com/services/oauth";
const FLICKR_REST: &str = "https://api.flickr.com/services/rest";

fn parse_form(text: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(text.trim().as_bytes())
        .into_owned()
        .collect()
}

/// Extract the photo ID from Flickr's XML upload response.
fn flickr_photo_id(xml: &str) -> Result<String> {
    let re = regex::Regex::new(r#"<photoid[^>]*>\s*([^<\s]+)\s*</photoid>"#).unwrap();
    if let Some(c) = re.captures(xml) {
        return Ok(c[1].to_string());
    }
    let err = regex::Regex::new(r#"<err[^>]*msg="([^"]*)""#).unwrap();
    match err.captures(xml) {
        Some(c) => bail!("Flickr: {}", &c[1]),
        None => bail!("Flickr: unexpected response: {}", http::truncate(xml, 300)),
    }
}

/// (page URL, direct URL, thumbnail URL) from a `flickr.photos.getInfo` JSON response.
fn flickr_urls(v: &Value) -> Result<(String, String, String)> {
    let p = v.get("photo").ok_or_else(|| {
        anyhow!(
            "Flickr: {}",
            json_str(v, "message").unwrap_or_else(|| v.to_string())
        )
    })?;
    let get = |k: &str| json_str(p, k).unwrap_or_default();
    let (id, server, secret) = (get("id"), get("server"), get("secret"));
    let base = format!("https://live.staticflickr.com/{server}/{id}");
    let direct = match (json_str(p, "originalsecret"), json_str(p, "originalformat")) {
        (Some(os), Some(of)) => format!("{base}_{os}_o.{of}"),
        _ => format!("{base}_{secret}_b.jpg"),
    };
    let page = p["urls"]["url"]
        .as_array()
        .and_then(|a| a.iter().find(|u| u["type"] == "photopage"))
        .and_then(|u| json_str(u, "_content"))
        .unwrap_or_else(|| {
            format!(
                "https://www.flickr.com/photos/{}/{id}",
                json_str(p, "owner.nsid").unwrap_or_default()
            )
        });
    Ok((page, direct, format!("{base}_{secret}_m.jpg")))
}

struct Flickr;
impl Flickr {
    fn creds(keys: &[String; 4]) -> oauth1::Credentials<'_> {
        oauth1::Credentials {
            consumer_key: &keys[0],
            consumer_secret: &keys[1],
            token: &keys[2],
            token_secret: &keys[3],
        }
    }
    fn keys(cfg: &Value, token: &str, secret: &str) -> Result<[String; 4]> {
        let (key, sec) = (cfg.str("api_key"), cfg.str("api_secret"));
        if key.is_empty() || sec.is_empty() {
            bail!("Enter the Flickr API key and secret first");
        }
        Ok([key, sec, cfg.str(token), cfg.str(secret)])
    }
}

impl Service for Flickr {
    fn id(&self) -> &str {
        "flickr"
    }
    fn name(&self) -> &str {
        "Flickr"
    }
    fn categories(&self) -> &[Category] {
        IMAGE
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("api_key", "API key", "").help("Create an app at https://www.flickr.com/services/apps/create/ (desktop application)"),
            Field::password("api_secret", "API secret"),
            Field::action("login", "Open Flickr login"),
            Field::text("verifier", "Verification code", "").help("After allowing access, Flickr shows a code; paste it here and click \"Complete login\""),
            Field::action("complete_login", "Complete login"),
            Field::bool("is_public", "Public", true),
            Field::bool("is_friend", "Visible to friends", false),
            Field::bool("is_family", "Visible to family", false),
            Field::bool("hidden", "Hide from public searches", false),
            Field::bool("direct_link", "Use direct link", false),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("oauth_token").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if cfg.str("oauth_token").is_empty() {
            bail!("Not logged in to Flickr");
        }
        let keys = Flickr::keys(cfg, "oauth_token", "oauth_token_secret")?;
        let creds = Flickr::creds(&keys);
        let flag = |k: &str| if cfg.bool(k) { "1" } else { "0" }.to_string();
        let params = vec![
            ("title".to_string(), req.file_name.to_string()),
            ("is_public".into(), flag("is_public")),
            ("is_friend".into(), flag("is_friend")),
            ("is_family".into(), flag("is_family")),
            (
                "hidden".into(),
                if cfg.bool("hidden") { "2" } else { "1" }.into(),
            ),
        ];
        let upload_url = "https://up.flickr.com/services/upload/";
        // The photo itself is not part of the signature; all other arguments are.
        let form = creds
            .sign("POST", upload_url, params)
            .into_iter()
            .fold(Form::new(), |f, (k, v)| f.text(k, v));
        let xml = http::send_text(
            http::client()
                .post(upload_url)
                .multipart(form.part("photo", http::file_part(req, ctx)?)),
        )?;
        let photo_id = flickr_photo_id(&xml)?;

        let query = creds.sign(
            "GET",
            FLICKR_REST,
            [
                ("method", "flickr.photos.getInfo"),
                ("photo_id", &photo_id),
                ("format", "json"),
                ("nojsoncallback", "1"),
            ]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        );
        let text = http::send_text(http::client().get(FLICKR_REST).query(&query))?;
        let (page, direct, thumb) = flickr_urls(&parse_json(&text)?)?;
        image_result(
            cfg,
            Some(direct),
            Some(page),
            Some(thumb),
            None,
            format!("{xml}\n{text}"),
        )
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "login" => {
                let keys = Flickr::keys(cfg, "", "")?;
                let params = Flickr::creds(&keys).sign(
                    "GET",
                    &format!("{FLICKR_OAUTH}/request_token"),
                    vec![("oauth_callback".into(), "oob".into())],
                );
                let resp = parse_form(&http::send_text(
                    http::client()
                        .get(format!("{FLICKR_OAUTH}/request_token"))
                        .query(&params),
                )?);
                let token = resp
                    .get("oauth_token")
                    .ok_or_else(|| anyhow!("Flickr did not return a request token: {resp:?}"))?;
                cfg.set("request_token", token.clone());
                cfg.set(
                    "request_token_secret",
                    resp.get("oauth_token_secret").cloned().unwrap_or_default(),
                );
                oauth::open_browser(&format!(
                    "{FLICKR_OAUTH}/authorize?oauth_token={}&perms=write",
                    oauth1::encode(token)
                ));
                Ok(
                    "Allow access in the browser, then paste the code and click \"Complete login\""
                        .into(),
                )
            }
            "complete_login" => {
                let verifier = cfg.str("verifier").trim().to_string();
                if cfg.str("request_token").is_empty() || verifier.is_empty() {
                    bail!("Click \"Open Flickr login\" first and paste the verification code");
                }
                let keys = Flickr::keys(cfg, "request_token", "request_token_secret")?;
                let url = format!("{FLICKR_OAUTH}/access_token");
                let params = Flickr::creds(&keys).sign(
                    "GET",
                    &url,
                    vec![("oauth_verifier".into(), verifier)],
                );
                let resp = parse_form(&http::send_text(http::client().get(&url).query(&params))?);
                let token = resp
                    .get("oauth_token")
                    .ok_or_else(|| anyhow!("Flickr login failed: {resp:?}"))?;
                cfg.set("oauth_token", token.clone());
                for k in ["oauth_token_secret", "user_nsid", "username"] {
                    cfg.set(k, resp.get(k).cloned().unwrap_or_default());
                }
                for k in ["request_token", "request_token_secret", "verifier"] {
                    cfg.set(k, "");
                }
                Ok(format!("Logged in to Flickr as {}", cfg.str("username")))
            }
            _ => bail!("unknown action {action}"),
        }
    }
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(Imgur),
        Box::new(Chevereto),
        Box::new(Vgyme),
        Box::new(Flickr),
        Box::new(GooglePhotos),
        Box::new(ImgBb),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn oauth1_base_string_rfc5849_3_4_1() {
        // RFC 5849 §3.4.1.1 example (parameters given decoded).
        let params = pairs(&[
            ("b5", "=%3D"),
            ("a3", "a"),
            ("c@", ""),
            ("a2", "r b"),
            ("oauth_consumer_key", "9djdj82h48djs9d2"),
            ("oauth_token", "kkk9d7dh3k39sjv7"),
            ("oauth_signature_method", "HMAC-SHA1"),
            ("oauth_timestamp", "137131201"),
            ("oauth_nonce", "7d8f3e4a"),
            ("c2", ""),
            ("a3", "2 q"),
        ]);
        assert_eq!(
            oauth1::base_string("post", "http://example.com/request", &params),
            "POST&http%3A%2F%2Fexample.com%2Frequest&a2%3Dr%2520b%26a3%3D2%2520q%26a3%3Da%26b5%3D%253D%25253D%26c%2540%3D%26c2%3D%26oauth_consumer_key%3D9djdj82h48djs9d2%26oauth_nonce%3D7d8f3e4a%26oauth_signature_method%3DHMAC-SHA1%26oauth_timestamp%3D137131201%26oauth_token%3Dkkk9d7dh3k39sjv7"
        );
    }

    #[test]
    fn oauth1_signature_rfc5849_1_2() {
        let creds = oauth1::Credentials {
            consumer_key: "dpf43f3p2l4k3l03",
            consumer_secret: "kd94hf93k423kf44",
            token: "nnch734d00sl2jdk",
            token_secret: "pfkkdhi9sl3r4s00",
        };
        let signed = creds.sign_with(
            "GET",
            "http://photos.example.net/photos",
            pairs(&[("file", "vacation.jpg"), ("size", "original")]),
            "chapoH",
            "137131202",
        );
        let sig = signed.iter().find(|(k, _)| k == "oauth_signature").unwrap();
        assert_eq!(sig.1, "MdpQcU8iPSUjWoN/UDMsK2sui9I=");
    }

    #[test]
    fn oauth1_encode() {
        assert_eq!(
            oauth1::encode("Ladies + Gentlemen"),
            "Ladies%20%2B%20Gentlemen"
        );
        assert_eq!(oauth1::encode("a-._~Z9"), "a-._~Z9");
        assert_eq!(oauth1::encode("ä"), "%C3%A4");
    }

    #[test]
    fn flickr_upload_response() {
        let ok = "<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n<rsp stat=\"ok\">\n<photoid>1234</photoid>\n</rsp>";
        assert_eq!(flickr_photo_id(ok).unwrap(), "1234");
        let fail = "<rsp stat=\"fail\"><err code=\"98\" msg=\"Invalid auth token\" /></rsp>";
        assert!(
            flickr_photo_id(fail)
                .unwrap_err()
                .to_string()
                .contains("Invalid auth token")
        );
    }

    #[test]
    fn flickr_info_urls() {
        let v = json!({"photo": {"id": "42", "secret": "abc", "server": "65535", "originalsecret": "def", "originalformat": "png",
            "urls": {"url": [{"type": "photopage", "_content": "https://www.flickr.com/photos/me/42/"}]}}, "stat": "ok"});
        let (page, direct, thumb) = flickr_urls(&v).unwrap();
        assert_eq!(page, "https://www.flickr.com/photos/me/42/");
        assert_eq!(direct, "https://live.staticflickr.com/65535/42_def_o.png");
        assert_eq!(thumb, "https://live.staticflickr.com/65535/42_abc_m.jpg");
        let v = json!({"photo": {"id": "1", "secret": "s", "server": "2", "owner": {"nsid": "N"}}});
        let (page, direct, _) = flickr_urls(&v).unwrap();
        assert_eq!(page, "https://www.flickr.com/photos/N/1");
        assert_eq!(direct, "https://live.staticflickr.com/2/1_s_b.jpg");
    }

    #[test]
    fn imgur_urls() {
        let mut cfg = json!({"direct_link": true, "thumbnail_type": "m"});
        let v = json!({"data": {"id": "AbC", "link": "https://i.imgur.com/AbC.png", "deletehash": "xyz"}, "success": true});
        let r = imgur_result(&cfg, &v, String::new()).unwrap();
        assert_eq!(r.url, "https://i.imgur.com/AbC.png");
        assert_eq!(r.thumbnail_url, "https://i.imgur.com/AbCm.jpg");
        assert_eq!(r.deletion_url, "https://imgur.com/delete/xyz");
        cfg.set("direct_link", false);
        assert_eq!(
            imgur_result(&cfg, &v, String::new()).unwrap().url,
            "https://imgur.com/AbC"
        );
        let err = json!({"data": {"error": "Bad request"}, "success": false});
        assert!(imgur_result(&cfg, &err, String::new()).is_err());
    }
}
