//! Generic WebDAV: MKCOL to create directories, PUT for the file.

use super::{CATS, Target, custom_url, custom_url_field, encode_path, path_fields};
use crate::upload::http;
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, bail};
use reqwest::Method;
use serde_json::Value;

pub struct WebDav;

pub(crate) fn dav_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim().trim_end_matches('/'),
        encode_path(path)
    )
}

impl Service for WebDav {
    fn id(&self) -> &str {
        "webdav"
    }
    fn name(&self) -> &str {
        "WebDAV"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("url", "WebDAV URL", "").help(
                "Base collection URL, e.g. https://cloud.example.com/remote.php/dav/files/<user>/ (Nextcloud) or https://dav.example.com/",
            ),
            Field::text("user", "Username", ""),
            Field::password("password", "Password").help("Use an app password where supported"),
            Field::bool("create_dirs", "Create directories (MKCOL)", true),
        ];
        f.extend(path_fields("Upload path", "Screenshots/%y/%mo/"));
        f.push(custom_url_field("Public URL").help(
            "Public base URL or template with {path}/{dir}/{filename}, e.g. https://files.example.com/{path}. \
             Empty = the WebDAV URL of the file",
        ));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("url").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let base = cfg.str("url");
        if base.trim().is_empty() {
            bail!("WebDAV: URL is not set");
        }
        let target = Target::new(cfg, req);
        let client = http::client();
        let (user, pass) = (cfg.str("user"), cfg.str("password"));
        let auth = |rb: reqwest::blocking::RequestBuilder| {
            if user.is_empty() {
                rb
            } else {
                rb.basic_auth(&user, Some(&pass))
            }
        };
        if cfg.bool("create_dirs") && !target.dir.is_empty() {
            let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
            let mut cur = String::new();
            for seg in target.dir.split('/') {
                cur = super::join(&cur, seg);
                let resp =
                    auth(client.request(mkcol.clone(), format!("{}/", dav_url(&base, &cur))))
                        .send()
                        .context("WebDAV MKCOL failed")?;
                // 201 created, 405 already exists; some servers answer 301/409 for existing collections.
                let s = resp.status().as_u16();
                if !(resp.status().is_success() || matches!(s, 301 | 405)) {
                    bail!(
                        "WebDAV MKCOL {cur}: HTTP {}: {}",
                        resp.status(),
                        http::truncate(&resp.text().unwrap_or_default(), 300)
                    );
                }
            }
        }
        let key = target.key();
        let file_url = dav_url(&base, &key);
        let response = http::send_text(
            auth(client.put(&file_url))
                .header("Content-Type", &req.mime)
                .body(http::body(req.data, ctx)),
        )?;
        let url = custom_url(&cfg.str("custom_url"), &key).unwrap_or(file_url);
        Ok(UploadResult {
            response,
            ..UploadResult::url(url)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url() {
        assert_eq!(
            dav_url(
                "https://cloud.example.com/remote.php/dav/files/me/",
                "Screenshots/2024/a b.png"
            ),
            "https://cloud.example.com/remote.php/dav/files/me/Screenshots/2024/a%20b.png"
        );
    }
}
