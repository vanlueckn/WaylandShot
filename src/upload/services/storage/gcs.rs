//! Google Cloud Storage via the JSON API (simple media upload) with OAuth 2.0.

use super::{CATS, Target, custom_url, custom_url_field, encode_path, path_fields};
use crate::upload::http::{self, json_str};
use crate::upload::oauth::{self, OAuthEndpoints};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Result, bail};
use serde_json::Value;

pub struct Gcs;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

const ENDPOINTS: OAuthEndpoints<'static> = OAuthEndpoints {
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: TOKEN_URL,
    scope: "https://www.googleapis.com/auth/devstorage.read_write",
    extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
    use_pkce: true,
    fixed_port: None,
};

/// Simple-upload endpoint for an object.
pub(crate) fn upload_url(bucket: &str, object: &str, public: bool) -> String {
    let mut u =
        url::Url::parse("https://storage.googleapis.com/upload/storage/v1/b/").expect("static url");
    u.path_segments_mut()
        .expect("base url")
        .pop_if_empty()
        .push(bucket)
        .push("o");
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("uploadType", "media")
            .append_pair("name", object);
        if public {
            q.append_pair("predefinedAcl", "publicRead");
        }
    }
    u.to_string()
}

pub(crate) fn public_url(bucket: &str, object: &str) -> String {
    format!(
        "https://storage.googleapis.com/{}/{}",
        bucket,
        encode_path(object)
    )
}

impl Service for Gcs {
    fn id(&self) -> &str {
        "gcs"
    }
    fn name(&self) -> &str {
        "Google Cloud Storage"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("client_id", "OAuth client ID", "").help(
                "Google Cloud Console → APIs & Services → Credentials → Create OAuth client ID (type \"Desktop app\")",
            ),
            Field::password("client_secret", "OAuth client secret"),
            Field::action("authorize", "Log in with Google"),
            Field::text("bucket", "Bucket", ""),
            Field::bool("public", "Make files public (predefinedAcl=publicRead)", true).help(
                "Requires fine-grained access control. With uniform bucket-level access disable this and grant allUsers \
                 the Storage Object Viewer role on the bucket instead",
            ),
        ];
        f.extend(path_fields("Object prefix / path", "WaylandShot/%y/%mo/"));
        f.push(custom_url_field("Custom domain / URL"));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty() && !cfg.str("bucket").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "authorize" => oauth::authorize(cfg, &ENDPOINTS),
            other => bail!("unknown action {other}"),
        }
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let bucket = cfg.str("bucket").trim().to_string();
        if bucket.is_empty() {
            bail!("Google Cloud Storage: bucket is not set");
        }
        let token = oauth::access_token(cfg, TOKEN_URL)?;
        let object = Target::new(cfg, req).key();
        let response = http::send_text(
            http::client()
                .post(upload_url(&bucket, &object, cfg.bool("public")))
                .bearer_auth(token)
                .header("Content-Type", &req.mime)
                .body(http::body(req.data, ctx)),
        )?;
        let v: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
        let name = json_str(&v, "name").unwrap_or(object);
        let url =
            custom_url(&cfg.str("custom_url"), &name).unwrap_or_else(|| public_url(&bucket, &name));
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
    fn urls() {
        assert_eq!(
            upload_url("my-bucket", "shots/2024/a b.png", true),
            "https://storage.googleapis.com/upload/storage/v1/b/my-bucket/o?uploadType=media&name=shots%2F2024%2Fa+b.png&predefinedAcl=publicRead"
        );
        assert_eq!(
            public_url("my-bucket", "shots/a b.png"),
            "https://storage.googleapis.com/my-bucket/shots/a%20b.png"
        );
    }
}
