//! Put.io (API v2) with a user-supplied OAuth token.

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use reqwest::blocking::multipart;

pub struct PutIo;

impl Service for PutIo {
    fn id(&self) -> &str {
        "putio"
    }
    fn name(&self) -> &str {
        "Put.io"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("access_token", "OAuth token").help(
                "app.put.io → Settings → API → create an OAuth app; its page shows your personal OAuth token",
            ),
            Field::text("parent_id", "Folder ID", "0").help("0 = root; otherwise the number from app.put.io/files/<ID>"),
            Field::bool("download_link", "Return download URL instead of file page", false),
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
        let token = cfg.str("access_token");
        if token.is_empty() {
            bail!("Enter your put.io OAuth token first");
        }
        let mut parent = cfg.str("parent_id").trim().to_string();
        if parent.is_empty() {
            parent = "0".into();
        }
        let form = multipart::Form::new()
            .text("filename", req.file_name.to_string())
            .text("parent_id", parent)
            .part("file", http::file_part(req, ctx)?);
        let v = http::send_json(
            http::client()
                .post("https://upload.put.io/v2/files/upload")
                .header("Authorization", format!("token {token}"))
                .header("Accept", "application/json")
                .multipart(form),
        )?;
        if json_str(&v, "status").as_deref().is_some_and(|s| s != "OK") {
            bail!(
                "put.io error: {}",
                json_str(&v, "error_message").unwrap_or_else(|| v.to_string())
            );
        }
        let Some(id) = json_str(&v, "file.id") else {
            // .torrent uploads become transfers instead of files.
            if let Some(t) = json_str(&v, "transfer.id") {
                return Ok(UploadResult {
                    url: "https://app.put.io/transfers".into(),
                    response: format!("transfer {t}: {v}"),
                    is_url_expected: true,
                    ..Default::default()
                });
            }
            bail!("No file id in put.io response: {v}");
        };
        let url = if cfg.bool("download_link") {
            let d = http::send_json(
                http::client()
                    .get(format!("https://api.put.io/v2/files/{id}/url"))
                    .header("Authorization", format!("token {token}")),
            )?;
            json_str(&d, "url").context("no download url")?
        } else {
            format!("https://app.put.io/files/{id}")
        };
        let mut r = UploadResult::url(url);
        r.response = v.to_string();
        Ok(r)
    }
}
