//! Backblaze B2 native API (v3): b2_authorize_account → b2_get_upload_url → b2_upload_file.

use super::{CATS, Target, custom_url, custom_url_field, encode_path, path_fields};
use crate::upload::http::{self, json_str};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

pub struct B2;

const AUTH_URL: &str = "https://api.backblazeb2.com/b2api/v3/b2_authorize_account";

struct Account {
    token: String,
    api_url: String,
    download_url: String,
    bucket_id: String,
}

fn authorize(key_id: &str, app_key: &str, bucket: &str) -> Result<Account> {
    let v = http::send_json(
        http::client()
            .get(AUTH_URL)
            .basic_auth(key_id, Some(app_key)),
    )
    .context("b2_authorize_account failed")?;
    let token =
        json_str(&v, "authorizationToken").ok_or_else(|| anyhow!("B2: no authorizationToken"))?;
    let api = &v["apiInfo"]["storageApi"];
    let api_url = json_str(api, "apiUrl").ok_or_else(|| anyhow!("B2: no apiUrl"))?;
    let download_url = json_str(api, "downloadUrl").unwrap_or_default();
    // Keys restricted to a bucket list it in `allowed.buckets`; otherwise look it up.
    let allowed = api["allowed"]["buckets"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let bucket_id = match allowed.iter().find(|b| b["name"].as_str() == Some(bucket)) {
        Some(b) => json_str(b, "id").unwrap_or_default(),
        None => {
            let account_id = json_str(&v, "accountId").unwrap_or_default();
            let list = http::send_json(
                http::client()
                    .post(format!("{api_url}/b2api/v3/b2_list_buckets"))
                    .header("Authorization", &token)
                    .json(&json!({ "accountId": account_id, "bucketName": bucket })),
            )
            .context("b2_list_buckets failed")?;
            json_str(&list, "buckets.0.bucketId").ok_or_else(|| {
                anyhow!("B2: bucket '{bucket}' not found or not accessible with this key")
            })?
        }
    };
    if bucket_id.is_empty() {
        bail!("B2: bucket '{bucket}' not found");
    }
    Ok(Account {
        token,
        api_url,
        download_url,
        bucket_id,
    })
}

pub(crate) fn friendly_url(download_url: &str, bucket: &str, name: &str) -> String {
    format!(
        "{}/file/{}/{}",
        download_url.trim_end_matches('/'),
        bucket,
        encode_path(name)
    )
}

impl Service for B2 {
    fn id(&self) -> &str {
        "b2"
    }
    fn name(&self) -> &str {
        "Backblaze B2"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("key_id", "Application key ID", "").help("Backblaze → Application Keys"),
            Field::password("app_key", "Application key"),
            Field::text("bucket", "Bucket name", "")
                .help("The bucket must be public for links to work without authorization"),
        ];
        f.extend(path_fields("Upload path", "WaylandShot/%y/%mo/"));
        f.push(custom_url_field("Custom URL"));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("key_id").is_empty()
            && !cfg.str("app_key").is_empty()
            && !cfg.str("bucket").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !self.is_configured(cfg) {
            bail!("Backblaze B2: key ID, application key and bucket are required");
        }
        let bucket = cfg.str("bucket").trim().to_string();
        let acc = authorize(cfg.str("key_id").trim(), cfg.str("app_key").trim(), &bucket)?;
        let name = Target::new(cfg, req).key();
        let sha1 = hex::encode(Sha1::digest(req.data));

        // Upload URLs can be busy/expired: on 5xx/408/401 fetch a fresh one and retry.
        let mut last_err = None;
        for _attempt in 0..3 {
            if ctx.is_cancelled() {
                bail!("upload cancelled");
            }
            let up = http::send_json(
                http::client()
                    .get(format!("{}/b2api/v3/b2_get_upload_url", acc.api_url))
                    .query(&[("bucketId", &acc.bucket_id)])
                    .header("Authorization", &acc.token),
            )
            .context("b2_get_upload_url failed")?;
            let upload_url =
                json_str(&up, "uploadUrl").ok_or_else(|| anyhow!("B2: no uploadUrl"))?;
            let upload_token = json_str(&up, "authorizationToken").unwrap_or_default();
            let resp = http::send(
                http::client()
                    .post(&upload_url)
                    .header("Authorization", upload_token)
                    .header("X-Bz-File-Name", encode_path(&name))
                    .header("Content-Type", &req.mime)
                    .header("X-Bz-Content-Sha1", &sha1)
                    .body(http::body(req.data, ctx)),
            );
            let resp = match resp {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(e.context("B2 upload failed"));
                    continue;
                }
            };
            let status = resp.status().as_u16();
            if status >= 500 || status == 408 || status == 401 {
                last_err = Some(anyhow!(
                    "B2 upload: HTTP {status}: {}",
                    http::truncate(&resp.text().unwrap_or_default(), 300)
                ));
                continue;
            }
            let response = http::text_ok(resp)?;
            let v: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
            let stored = json_str(&v, "fileName").unwrap_or_else(|| name.clone());
            let url = custom_url(&cfg.str("custom_url"), &stored)
                .unwrap_or_else(|| friendly_url(&acc.download_url, &bucket, &stored));
            return Ok(UploadResult {
                response,
                ..UploadResult::url(url)
            });
        }
        Err(last_err.unwrap_or_else(|| anyhow!("B2 upload failed")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url() {
        assert_eq!(
            friendly_url("https://f003.backblazeb2.com/", "shots", "2024/03/a b.png"),
            "https://f003.backblazeb2.com/file/shots/2024/03/a%20b.png"
        );
    }
}
