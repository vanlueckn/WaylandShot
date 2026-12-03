//! Nextcloud / ownCloud: WebDAV upload plus OCS public link share.

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use reqwest::Method;

pub struct Nextcloud;

fn server(cfg: &Value) -> String {
    let mut s = cfg.str("server").trim().trim_end_matches('/').to_string();
    if !s.is_empty() && !s.contains("://") {
        s = format!("https://{s}");
    }
    s
}

fn dav_root(cfg: &Value) -> String {
    format!(
        "{}/remote.php/dav/files/{}",
        server(cfg),
        urlencoding::encode(&cfg.str("username"))
    )
}

/// Append the link suffix for the chosen link type to a public share URL.
pub(super) fn share_link(url: &str, link_type: &str, is_image: bool) -> String {
    let base = url.trim_end_matches('/');
    match link_type {
        "download" => format!("{base}/download"),
        "preview" if is_image => format!("{base}/preview"),
        "preview" => format!("{base}/download"),
        _ => base.to_string(),
    }
}

/// Create every directory of `dir` (relative to the user's DAV root); existing ones are fine.
fn mkcols(cfg: &Value, dir: &str) -> Result<()> {
    let root = dav_root(cfg);
    let mut cur = String::new();
    for seg in dir.split('/').filter(|s| !s.is_empty()) {
        cur = if cur.is_empty() {
            seg.to_string()
        } else {
            format!("{cur}/{seg}")
        };
        let (status, text, _) = send_raw(
            http::client()
                .request(
                    Method::from_bytes(b"MKCOL").unwrap(),
                    format!("{root}/{}", encode_path(&cur)),
                )
                .basic_auth(cfg.str("username"), Some(cfg.str("password"))),
        )?;
        // 201 created, 405 already exists
        if !(status == 201 || status == 405 || (200..300).contains(&status)) {
            bail!(
                "Creating folder '{cur}' failed: HTTP {status}: {}",
                http::truncate(&text, 300)
            );
        }
    }
    Ok(())
}

impl Service for Nextcloud {
    fn id(&self) -> &str {
        "nextcloud"
    }
    fn name(&self) -> &str {
        "Nextcloud / ownCloud"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("server", "Server URL", "https://cloud.example.com")
                .help("Base URL of your Nextcloud/ownCloud instance"),
            Field::text("username", "Username", ""),
            Field::password("password", "App password")
                .help("Settings → Security → Devices & sessions → Create new app password"),
            Field::text("upload_path", "Upload path", "WaylandShot/%y-%mo")
                .help("Folder in your cloud; name pattern tokens supported"),
            Field::bool("create_share", "Create public share link", true),
            Field::choice(
                "link_type",
                "Link type",
                vec![
                    ("page", "Share page"),
                    ("download", "Direct download (/download)"),
                    ("preview", "Image preview (/preview)"),
                ],
                "page",
            ),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("server").is_empty()
            && !cfg.str("username").is_empty()
            && !cfg.str("password").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !self.is_configured(cfg) {
            bail!("Nextcloud server URL, username and app password are required");
        }
        let user = cfg.str("username");
        let pass = cfg.str("password");
        let dir = join_path(&[&expand_pattern(&cfg.str("upload_path"))]);
        mkcols(cfg, &dir)?;
        let rel = join_path(&[&dir, req.file_name]);
        let dav_url = format!("{}/{}", dav_root(cfg), encode_path(&rel));
        let (status, text, headers) = send_raw(
            http::client()
                .put(&dav_url)
                .basic_auth(&user, Some(&pass))
                .header("Content-Type", &req.mime)
                .body(http::body(req.data, ctx)),
        )?;
        if !(200..300).contains(&status) {
            bail!(
                "WebDAV upload failed: HTTP {status}: {}",
                http::truncate(&text, 500)
            );
        }

        if !cfg.bool("create_share") {
            // Internal link to the file if the server reported its id, else the WebDAV URL.
            let file_id = headers
                .get("oc-fileid")
                .and_then(|v| v.to_str().ok())
                .map(|s| {
                    s.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                })
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<u64>().ok());
            let url = match file_id {
                Some(id) => format!("{}/index.php/f/{id}", server(cfg)),
                None => dav_url,
            };
            return Ok(UploadResult::url(url));
        }

        let share_path = format!("/{rel}");
        let v = http::send_json(
            http::client()
                .post(format!(
                    "{}/ocs/v2.php/apps/files_sharing/api/v1/shares",
                    server(cfg)
                ))
                .query(&[("format", "json")])
                .basic_auth(&user, Some(&pass))
                .header("OCS-APIRequest", "true")
                .header("Accept", "application/json")
                .form(&[("path", share_path.as_str()), ("shareType", "3")]),
        )
        .context("creating public share")?;
        let url = json_str(&v, "ocs.data.url").with_context(|| {
            format!(
                "share failed: {}",
                json_str(&v, "ocs.meta.message").unwrap_or_else(|| v.to_string())
            )
        })?;
        let mut r = UploadResult::url(share_link(
            &url,
            &cfg.str("link_type"),
            req.mime.starts_with("image/"),
        ));
        r.response = v.to_string();
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        let u = "https://cloud.example.com/s/AbC123";
        assert_eq!(share_link(u, "page", true), u);
        assert_eq!(
            share_link(u, "download", true),
            "https://cloud.example.com/s/AbC123/download"
        );
        assert_eq!(
            share_link(u, "preview", true),
            "https://cloud.example.com/s/AbC123/preview"
        );
        assert_eq!(
            share_link(u, "preview", false),
            "https://cloud.example.com/s/AbC123/download"
        );
    }

    #[test]
    fn dav() {
        let cfg = serde_json::json!({ "server": "cloud.example.com/", "username": "a b" });
        assert_eq!(
            dav_root(&cfg),
            "https://cloud.example.com/remote.php/dav/files/a%20b"
        );
    }
}
