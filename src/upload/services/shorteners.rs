//! URL shorteners: bit.ly, is.gd, v.gd, TinyURL, YOURLS, Polr, Kutt, Zero Width Shortener.

use crate::upload::http::{self, json_str};
use crate::upload::{Category, Field, Service, SettingsExt, UploadContext, UploadResult};
use anyhow::{Result, bail};
use serde_json::{Value, json};

const CATS: &[Category] = &[Category::UrlShortener];

/// Build the result; the short link must be a non-empty http(s) URL, otherwise the response
/// (`body`, truncated) is reported as an error.
fn shortened(service: &str, url: &str, short: Option<String>, body: &str) -> Result<UploadResult> {
    let short = short.unwrap_or_default().trim().to_string();
    if !is_http_url(&short) {
        bail!(
            "{service}: unexpected response: {}",
            http::truncate(body.trim(), 300)
        );
    }
    Ok(UploadResult {
        url: url.to_string(),
        shortened_url: short,
        response: body.to_string(),
        is_url_expected: true,
        ..Default::default()
    })
}

fn is_http_url(s: &str) -> bool {
    !s.contains(char::is_whitespace)
        && url::Url::parse(s)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

/// is.gd and v.gd share the same API.
struct Gd {
    id: &'static str,
    name: &'static str,
    host: &'static str,
}

impl Service for Gd {
    fn id(&self) -> &str {
        self.id
    }
    fn name(&self) -> &str {
        self.name
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn shorten_url(
        &self,
        _cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let text = http::send_text(
            http::client()
                .get(format!("https://{}/create.php", self.host))
                .query(&[("format", "simple"), ("url", url)]),
        )?;
        if text.starts_with("Error") {
            bail!("{text}");
        }
        shortened(self.name(), url, Some(text.clone()), &text)
    }
}

struct Bitly;
impl Service for Bitly {
    fn id(&self) -> &str {
        "bitly"
    }
    fn name(&self) -> &str {
        "bit.ly"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("access_token", "Access token")
                .help("Generate at bitly.com → Settings → API"),
            Field::text("domain", "Domain", "bit.ly"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let mut domain = cfg.str("domain");
        if domain.is_empty() {
            domain = "bit.ly".into();
        }
        let v = http::send_json(
            http::client()
                .post("https://api-ssl.bitly.com/v4/shorten")
                .bearer_auth(cfg.str("access_token"))
                .json(&json!({ "long_url": url, "domain": domain })),
        )?;
        shortened(self.name(), url, json_str(&v, "link"), &v.to_string())
    }
}

struct TinyUrl;
impl Service for TinyUrl {
    fn id(&self) -> &str {
        "tinyurl"
    }
    fn name(&self) -> &str {
        "TinyURL"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("api_token", "API token (optional)")
                .help("Without a token the legacy anonymous API is used"),
        ]
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let token = cfg.str("api_token");
        if token.is_empty() {
            let text = http::send_text(
                http::client()
                    .get("https://tinyurl.com/api-create.php")
                    .query(&[("url", url)]),
            )?;
            return shortened(self.name(), url, Some(text.clone()), &text);
        }
        let v = http::send_json(
            http::client()
                .post("https://api.tinyurl.com/create")
                .bearer_auth(token)
                .json(&json!({ "url": url })),
        )?;
        shortened(
            self.name(),
            url,
            json_str(&v, "data.tiny_url"),
            &v.to_string(),
        )
    }
}

struct Yourls;
impl Service for Yourls {
    fn id(&self) -> &str {
        "yourls"
    }
    fn name(&self) -> &str {
        "YOURLS"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("api_url", "API URL", "https://example.com/yourls-api.php"),
            Field::password("signature", "Signature token"),
            Field::text("username", "Username (if no signature)", ""),
            Field::password("password", "Password"),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_url").is_empty()
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let mut q = vec![
            ("action", "shorturl".to_string()),
            ("format", "simple".into()),
            ("url", url.to_string()),
        ];
        let sig = cfg.str("signature");
        if !sig.is_empty() {
            q.push(("signature", sig));
        } else {
            q.push(("username", cfg.str("username")));
            q.push(("password", cfg.str("password")));
        }
        // POST (supported by the YOURLS API) keeps the credentials out of the URL.
        let text = http::send_text(http::client().post(cfg.str("api_url")).form(&q))?;
        shortened(self.name(), url, Some(text.clone()), &text)
    }
}

struct Polr;
impl Service for Polr {
    fn id(&self) -> &str {
        "polr"
    }
    fn name(&self) -> &str {
        "Polr"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("api_url", "Host", "https://example.com"),
            Field::password("api_key", "API key"),
            Field::bool("is_secret", "Secret URL", false),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").is_empty()
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let api = format!(
            "{}/api/v2/action/shorten",
            cfg.str("api_url").trim_end_matches('/')
        );
        let text = http::send_text(http::client().get(api).query(&[
            ("key", cfg.str("api_key")),
            ("url", url.to_string()),
            ("is_secret", cfg.bool("is_secret").to_string()),
            ("response_type", "plain_text".into()),
        ]))?;
        shortened(self.name(), url, Some(text.clone()), &text)
    }
}

struct Kutt;
impl Service for Kutt {
    fn id(&self) -> &str {
        "kutt"
    }
    fn name(&self) -> &str {
        "Kutt"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("host", "Host", "https://kutt.it"),
            Field::password("api_key", "API key"),
            Field::password("password", "Link password (optional)"),
            Field::bool("reuse", "Reuse existing link", false),
            Field::text("domain", "Custom domain (optional)", ""),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("api_key").is_empty()
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let mut body = json!({ "target": url, "reuse": cfg.bool("reuse") });
        for k in ["password", "domain"] {
            let v = cfg.str(k);
            if !v.is_empty() {
                body[k] = json!(v);
            }
        }
        let host = cfg.str("host");
        let host = if host.is_empty() {
            "https://kutt.it".to_string()
        } else {
            host
        };
        let v = http::send_json(
            http::client()
                .post(format!("{}/api/v2/links", host.trim_end_matches('/')))
                .header("X-API-KEY", cfg.str("api_key"))
                .json(&body),
        )?;
        shortened(self.name(), url, json_str(&v, "link"), &v.to_string())
    }
}

struct ZeroWidth;
impl Service for ZeroWidth {
    fn id(&self) -> &str {
        "zws"
    }
    fn name(&self) -> &str {
        "Zero Width Shortener"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("api_url", "API URL", "https://api.zws.im"),
            Field::text("short_host", "Short URL host", "zws.im"),
            Field::password("token", "Token (optional)"),
        ]
    }
    fn shorten_url(
        &self,
        cfg: &mut Value,
        _ctx: &UploadContext,
        url: &str,
    ) -> Result<UploadResult> {
        let mut api = cfg.str("api_url");
        if api.is_empty() {
            api = "https://api.zws.im".into();
        }
        let mut rb = http::client().post(api).json(&json!({ "url": url }));
        let token = cfg.str("token");
        if !token.is_empty() {
            rb = rb.bearer_auth(token);
        }
        let v = http::send_json(rb)?;
        let short = json_str(&v, "url").or_else(|| {
            let mut host = cfg.str("short_host");
            if host.is_empty() {
                host = "zws.im".into();
            }
            json_str(&v, "short").map(|s| format!("https://{host}/{s}"))
        });
        shortened(self.name(), url, short, &v.to_string())
    }
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(Bitly),
        Box::new(Gd {
            id: "isgd",
            name: "is.gd",
            host: "is.gd",
        }),
        Box::new(Gd {
            id: "vgd",
            name: "v.gd",
            host: "v.gd",
        }),
        Box::new(TinyUrl),
        Box::new(Yourls),
        Box::new(Polr),
        Box::new(Kutt),
        Box::new(ZeroWidth),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_link_must_be_http_url() {
        let r = shortened("X", "https://long", Some(" https://s.io/a\n".into()), "b").unwrap();
        assert_eq!(r.shortened_url, "https://s.io/a");
        assert_eq!(r.url, "https://long");
        for bad in [None, Some(String::new()), Some("<html>login</html>".into())] {
            assert!(shortened("X", "https://long", bad, "body").is_err());
        }
        assert!(shortened("X", "u", Some("ftp://s.io/a".into()), "b").is_err());
        assert!(shortened("X", "u", Some("https://s.io/a b".into()), "b").is_err());
        let err = shortened("Polr", "u", Some("Invalid key".into()), &"x".repeat(1000))
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("Polr: unexpected response: xxx"), "{err}");
        assert!(err.len() < 400, "{err}");
    }
}
