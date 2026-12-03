//! Azure Blob Storage (Put Blob, BlockBlob) with Shared Key authorization or a SAS token.

use super::{CATS, Target, custom_url, custom_url_field, encode_path, path_fields};
use crate::upload::http;
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, bail};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;

pub struct Azure;

const API_VERSION: &str = "2023-11-03";

/// Headers that are part of the Shared Key string-to-sign for a request.
pub(crate) struct SignInput<'a> {
    pub method: &'a str,
    pub content_length: usize,
    pub content_type: &'a str,
    /// All `x-ms-*` headers (any case).
    pub ms_headers: &'a [(&'a str, &'a str)],
    pub account: &'a str,
    /// Encoded URL path including the leading slash: `/container/blob`.
    pub path: &'a str,
    /// Query parameters (name, decoded value).
    pub query: &'a [(&'a str, &'a str)],
}

/// Shared Key string-to-sign for the Blob service (version 2015-02-21 and later).
pub(crate) fn string_to_sign(i: &SignInput) -> String {
    let length = if i.content_length == 0 {
        String::new()
    } else {
        i.content_length.to_string()
    };
    let mut ms: Vec<(String, String)> = i
        .ms_headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    ms.sort();
    let canonical_headers: String = ms.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let mut resource = format!("/{}{}", i.account, i.path);
    let mut q: Vec<(String, &str)> = i
        .query
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), *v))
        .collect();
    q.sort();
    for (k, v) in q {
        resource.push_str(&format!("\n{k}:{v}"));
    }
    format!(
        "{}\n\n\n{length}\n\n{}\n\n\n\n\n\n\n{canonical_headers}{resource}",
        i.method, i.content_type
    )
}

pub(crate) fn sign(account_key_b64: &str, sts: &str) -> Result<String> {
    let key = base64::engine::general_purpose::STANDARD
        .decode(account_key_b64.trim())
        .context("The Azure access key is not valid base64")?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("hmac accepts any key length");
    mac.update(sts.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()))
}

impl Service for Azure {
    fn id(&self) -> &str {
        "azure"
    }
    fn name(&self) -> &str {
        "Azure Blob Storage"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("account", "Storage account name", ""),
            Field::password("access_key", "Access key").help("Storage account → Security + networking → Access keys"),
            Field::password("sas_token", "SAS token (alternative)").help(
                "Used instead of the access key when set. Needs create + write permission for the container (sp=cw)",
            ),
            Field::text("container", "Container", "").help("Set the container's access level to \"Blob\" for public links"),
            Field::text("endpoint_suffix", "Endpoint suffix", "blob.core.windows.net")
                .help("Change only for sovereign clouds, e.g. blob.core.chinacloudapi.cn"),
        ];
        f.extend(path_fields("Blob prefix / path", "%y/%mo/"));
        f.push(custom_url_field("Custom domain / URL"));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("account").is_empty()
            && !cfg.str("container").is_empty()
            && (!cfg.str("access_key").is_empty() || !cfg.str("sas_token").is_empty())
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !self.is_configured(cfg) {
            bail!(
                "Azure Blob Storage: account, container and access key or SAS token are required"
            );
        }
        let account = cfg.str("account").trim().to_string();
        let container = cfg.str("container").trim().trim_matches('/').to_string();
        let mut suffix = cfg
            .str("endpoint_suffix")
            .trim()
            .trim_matches('/')
            .to_string();
        if suffix.is_empty() {
            suffix = "blob.core.windows.net".into();
        }
        let blob = Target::new(cfg, req).key();
        let path = format!("/{}/{}", encode_path(&container), encode_path(&blob));
        let blob_url = format!("https://{account}.{suffix}{path}");
        let sas = cfg.str("sas_token");
        let sas = sas.trim().trim_start_matches('?');

        let date = jiff::Timestamp::now()
            .strftime("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let ms_headers = [
            ("x-ms-blob-type", "BlockBlob"),
            ("x-ms-date", date.as_str()),
            ("x-ms-version", API_VERSION),
        ];
        let mut rb = if sas.is_empty() {
            let sts = string_to_sign(&SignInput {
                method: "PUT",
                content_length: req.data.len(),
                content_type: &req.mime,
                ms_headers: &ms_headers,
                account: &account,
                path: &path,
                query: &[],
            });
            let sig = sign(&cfg.str("access_key"), &sts)?;
            http::client()
                .put(&blob_url)
                .header("Authorization", format!("SharedKey {account}:{sig}"))
        } else {
            let mut signed_url =
                reqwest::Url::parse(&blob_url).context("invalid Azure blob URL")?;
            {
                let mut qp = signed_url.query_pairs_mut();
                for (k, v) in url::form_urlencoded::parse(sas.as_bytes()) {
                    qp.append_pair(&k, &v);
                }
            }
            http::client().put(signed_url)
        };
        for (k, v) in ms_headers {
            rb = rb.header(k, v);
        }
        let response = http::send_text(
            // Content-Length comes from the sized body.
            rb.header("Content-Type", &req.mime)
                .body(http::body(req.data, ctx)),
        )?;
        let url = custom_url(&cfg.str("custom_url"), &blob).unwrap_or(blob_url);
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
    fn shared_key_string_to_sign() {
        let sts = string_to_sign(&SignInput {
            method: "PUT",
            content_length: 11,
            content_type: "image/png",
            ms_headers: &[
                ("x-ms-version", "2023-11-03"),
                ("X-Ms-Date", "Mon, 01 Jan 2024 00:00:00 GMT"),
                ("x-ms-blob-type", "BlockBlob"),
            ],
            account: "myaccount",
            path: "/shots/2024/a%20b.png",
            query: &[("timeout", "30"), ("comp", "block")],
        });
        assert_eq!(
            sts,
            "PUT\n\n\n11\n\nimage/png\n\n\n\n\n\n\n\
             x-ms-blob-type:BlockBlob\nx-ms-date:Mon, 01 Jan 2024 00:00:00 GMT\nx-ms-version:2023-11-03\n\
             /myaccount/shots/2024/a%20b.png\ncomp:block\ntimeout:30"
        );
        // Zero-length bodies leave Content-Length empty.
        let empty = string_to_sign(&SignInput {
            method: "PUT",
            content_length: 0,
            content_type: "",
            ms_headers: &[],
            account: "a",
            path: "/c/b",
            query: &[],
        });
        assert_eq!(empty, "PUT\n\n\n\n\n\n\n\n\n\n\n\n/a/c/b");
    }

    #[test]
    fn shared_key_signature() {
        // HMAC-SHA256(key="key", "The quick brown fox jumps over the lazy dog") (RFC 4231 style known value).
        let key = base64::engine::general_purpose::STANDARD.encode(b"key");
        assert_eq!(
            sign(&key, "The quick brown fox jumps over the lazy dog").unwrap(),
            base64::engine::general_purpose::STANDARD.encode(
                hex::decode("f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8")
                    .unwrap()
            )
        );
        assert!(sign("not base64!!", "x").is_err());
    }
}
