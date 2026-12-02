//! OAuth 2.0 helpers: authorization-code flow with PKCE and a loopback redirect
//! (`http://127.0.0.1:<port>/`), token refresh, and storage in a service's settings object.
//!
//! Settings keys used: `client_id`, `client_secret`, `access_token`, `refresh_token`,
//! `expires_at` (unix seconds).

use super::SettingsExt;
use super::http;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use rand::Rng;
use serde_json::Value;
use sha2::Digest;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct OAuthEndpoints<'a> {
    pub auth_url: &'a str,
    pub token_url: &'a str,
    pub scope: &'a str,
    /// Extra query parameters for the authorization URL.
    pub extra_auth_params: &'a [(&'a str, &'a str)],
    pub use_pkce: bool,
    /// Fixed redirect URI (some providers do not allow random loopback ports).
    pub fixed_port: Option<u16>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_string(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

pub fn open_browser(url: &str) {
    if let Err(e) = std::process::Command::new("xdg-open").arg(url).spawn() {
        log::error!("Failed to open browser: {e}");
    }
}

/// Run the full interactive authorization: opens the browser, waits for the redirect and
/// exchanges the code. Stores tokens in `cfg`.
pub fn authorize(cfg: &mut Value, ep: &OAuthEndpoints) -> Result<String> {
    authorize_with(cfg, ep, open_browser)
}

/// [`authorize`] with a custom way of opening the authorization URL (tests drive the redirect).
fn authorize_with(cfg: &mut Value, ep: &OAuthEndpoints, open: impl Fn(&str)) -> Result<String> {
    let client_id = cfg.str("client_id");
    if client_id.is_empty() {
        bail!("Enter a client ID first (create an OAuth application with the provider)");
    }
    let listener = TcpListener::bind(("127.0.0.1", ep.fixed_port.unwrap_or(0)))
        .context("binding loopback port")?;
    let port = listener.local_addr()?.port();
    let redirect = format!("http://127.0.0.1:{port}/");
    let state = random_string(24);
    let verifier = random_string(64);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));

    let mut url = url::Url::parse(ep.auth_url)?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("response_type", "code")
            .append_pair("state", &state);
        if !ep.scope.is_empty() {
            q.append_pair("scope", ep.scope);
        }
        if ep.use_pkce {
            q.append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256");
        }
        for (k, v) in ep.extra_auth_params {
            q.append_pair(k, v);
        }
    }
    open(url.as_str());

    let code = wait_for_code(&listener, &state)?;
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", client_id),
    ];
    let secret = cfg.str("client_secret");
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    if ep.use_pkce {
        form.push(("code_verifier", verifier));
    }
    let token = http::send_json(
        http::client()
            .post(ep.token_url)
            .header("Accept", "application/json")
            .form(&form),
    )?;
    store_tokens(cfg, &token)?;
    Ok("Authorized successfully".into())
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    listener.set_nonblocking(false)?;
    let deadline = SystemTime::now() + Duration::from_secs(300);
    loop {
        if SystemTime::now() > deadline {
            bail!("Timed out waiting for the browser authorization");
        }
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let parsed = url::Url::parse(&format!("http://localhost{path}"))?;
        let get = |k: &str| {
            parsed
                .query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        let (status, body, result) = if let Some(err) = get("error") {
            (
                "400 Bad Request",
                format!("Authorization failed: {err}"),
                Some(Err(anyhow!("Authorization failed: {err}"))),
            )
        } else if let Some(code) = get("code") {
            if get("state").as_deref() != Some(state) {
                (
                    "400 Bad Request",
                    "State mismatch".to_string(),
                    Some(Err(anyhow!("OAuth state mismatch"))),
                )
            } else {
                (
                    "200 OK",
                    "WaylandShot is now authorized. You can close this tab.".to_string(),
                    Some(Ok(code)),
                )
            }
        } else {
            ("404 Not Found", String::new(), None)
        };
        let html = format!(
            "<html><body style=\"font-family:sans-serif;padding:3em\"><h2>{body}</h2></body></html>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        if let Some(r) = result {
            return r;
        }
    }
}

pub fn store_tokens(cfg: &mut Value, token: &Value) -> Result<()> {
    let access = token
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("No access_token in response: {token}"))?;
    cfg.set("access_token", access);
    if let Some(r) = token.get("refresh_token").and_then(Value::as_str) {
        cfg.set("refresh_token", r);
    }
    let expires = token
        .get("expires_in")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(3600);
    cfg.set("expires_at", now() + expires);
    Ok(())
}

/// Return a valid access token, refreshing it when it expires within a minute.
pub fn access_token(cfg: &mut Value, token_url: &str) -> Result<String> {
    let token = cfg.str("access_token");
    if token.is_empty() {
        bail!("Not authorized. Open the destination settings and log in first.");
    }
    let expires = cfg.int("expires_at");
    if expires != 0 && expires - 60 < now() {
        let refresh = cfg.str("refresh_token");
        if refresh.is_empty() {
            bail!("Access token expired; please authorize again");
        }
        let mut form = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh),
            ("client_id", cfg.str("client_id")),
        ];
        let secret = cfg.str("client_secret");
        if !secret.is_empty() {
            form.push(("client_secret", secret));
        }
        let resp = http::send_json(
            http::client()
                .post(token_url)
                .header("Accept", "application/json")
                .form(&form),
        )
        .context("refreshing access token")?;
        store_tokens(cfg, &resp)?;
    }
    Ok(cfg.str("access_token"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::{Arc, Mutex};

    /// Minimal token endpoint: answers every POST with `body` and records the request bodies.
    fn token_server(body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/token", l.local_addr().unwrap().port());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let mut s = stream.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // Read headers + body (Content-Length based).
                loop {
                    let n = s.read(&mut chunk).unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let len = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= i + 4 + len {
                            seen2.lock().unwrap().push(text[i + 4..].to_string());
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, seen)
    }

    fn form(body: &str) -> std::collections::HashMap<String, String> {
        url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect()
    }

    #[test]
    fn authorization_code_flow_with_pkce_and_refresh() {
        let (token_url, seen) =
            token_server(r#"{"access_token":"AT1","refresh_token":"RT1","expires_in":3600}"#);
        let ep = OAuthEndpoints {
            auth_url: "https://auth.example/authorize",
            token_url: &token_url,
            scope: "files.write",
            extra_auth_params: &[("access_type", "offline")],
            use_pkce: true,
            fixed_port: None,
        };
        let mut cfg = serde_json::json!({"client_id": "cid", "client_secret": "sec"});
        let auth_url = Arc::new(Mutex::new(String::new()));
        let auth_url2 = auth_url.clone();
        // The "browser": the user approves and the provider redirects back with a code.
        let msg = authorize_with(&mut cfg, &ep, move |u| {
            *auth_url2.lock().unwrap() = u.to_string();
            let parsed = url::Url::parse(u).unwrap();
            let q: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
            let redirect = format!("{}?code=THECODE&state={}", q["redirect_uri"], q["state"]);
            std::thread::spawn(move || {
                let _ = reqwest::blocking::get(redirect);
            });
        })
        .unwrap();
        assert_eq!(msg, "Authorized successfully");

        let u = url::Url::parse(&auth_url.lock().unwrap()).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], "cid");
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["scope"], "files.write");
        assert_eq!(q["access_type"], "offline");
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(q["redirect_uri"].starts_with("http://127.0.0.1:"));

        let exchange = form(&seen.lock().unwrap()[0]);
        assert_eq!(exchange["grant_type"], "authorization_code");
        assert_eq!(exchange["code"], "THECODE");
        assert_eq!(exchange["client_secret"], "sec");
        // PKCE: S256(verifier) must equal the challenge sent to the browser.
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(exchange["code_verifier"].as_bytes()));
        assert_eq!(challenge, q["code_challenge"]);

        assert_eq!(cfg.str("access_token"), "AT1");
        assert_eq!(cfg.str("refresh_token"), "RT1");
        assert_eq!(access_token(&mut cfg, &token_url).unwrap(), "AT1");

        // Expired token → refresh grant.
        cfg.set("expires_at", now() - 10);
        assert_eq!(access_token(&mut cfg, &token_url).unwrap(), "AT1");
        let refresh = form(&seen.lock().unwrap()[1]);
        assert_eq!(refresh["grant_type"], "refresh_token");
        assert_eq!(refresh["refresh_token"], "RT1");
        assert!(cfg.int("expires_at") > now());
    }

    #[test]
    fn denied_authorization_is_an_error() {
        let ep = OAuthEndpoints {
            auth_url: "https://auth.example/authorize",
            token_url: "http://127.0.0.1:9/never",
            scope: "",
            extra_auth_params: &[],
            use_pkce: false,
            fixed_port: None,
        };
        let mut cfg = serde_json::json!({"client_id": "cid"});
        let err = authorize_with(&mut cfg, &ep, |u| {
            let parsed = url::Url::parse(u).unwrap();
            let q: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
            let redirect = format!(
                "{}?error=access_denied&state={}",
                q["redirect_uri"], q["state"]
            );
            std::thread::spawn(move || {
                let _ = reqwest::blocking::get(redirect);
            });
        })
        .unwrap_err();
        assert!(err.to_string().contains("access_denied"), "{err}");
        assert_eq!(cfg.str("access_token"), "");
    }
}
