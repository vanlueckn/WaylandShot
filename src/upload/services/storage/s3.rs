//! Amazon S3 and S3-compatible storage (MinIO, Cloudflare R2, Wasabi, DigitalOcean Spaces,
//! Backblaze B2 S3 API, ...) with AWS Signature Version 4.

use super::{CATS, Target, custom_url, custom_url_field, encode_path, path_fields};
use crate::upload::http;
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub struct S3;

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Inputs for an AWS SigV4 signature (header-based authorization).
pub(crate) struct SigV4<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    /// `YYYYMMDD'T'HHMMSS'Z'`
    pub amz_date: &'a str,
}

impl SigV4<'_> {
    fn scope(&self) -> String {
        format!(
            "{}/{}/{}/aws4_request",
            &self.amz_date[..8],
            self.region,
            self.service
        )
    }

    /// Canonical request. `headers` are (name, value); names are lower-cased and sorted here.
    pub fn canonical_request(
        &self,
        method: &str,
        canonical_uri: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        payload_hash: &str,
    ) -> (String, String) {
        let mut q: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (super::uri_encode(k), super::uri_encode(v)))
            .collect();
        q.sort();
        let canonical_query = q
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        let mut h: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| {
                (
                    k.to_ascii_lowercase(),
                    v.split_whitespace().collect::<Vec<_>>().join(" "),
                )
            })
            .collect();
        h.sort();
        let canonical_headers: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let signed = h
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");
        (
            format!(
                "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed}\n{payload_hash}"
            ),
            signed,
        )
    }

    pub fn string_to_sign(&self, canonical_request: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            self.amz_date,
            self.scope(),
            sha256_hex(canonical_request.as_bytes())
        )
    }

    pub fn signature(&self, string_to_sign: &str) -> String {
        let k_date = hmac(
            format!("AWS4{}", self.secret_key).as_bytes(),
            &self.amz_date.as_bytes()[..8],
        );
        let k_region = hmac(&k_date, self.region.as_bytes());
        let k_service = hmac(&k_region, self.service.as_bytes());
        let k_signing = hmac(&k_service, b"aws4_request");
        hex::encode(hmac(&k_signing, string_to_sign.as_bytes()))
    }

    /// Value for the `Authorization` header.
    pub fn authorization(
        &self,
        method: &str,
        canonical_uri: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        payload_hash: &str,
    ) -> String {
        let (creq, signed) =
            self.canonical_request(method, canonical_uri, query, headers, payload_hash);
        let sig = self.signature(&self.string_to_sign(&creq));
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={signed}, Signature={sig}",
            self.access_key,
            self.scope()
        )
    }
}

/// (scheme, host\[:port\], canonical URI path) for an object.
pub(crate) fn object_location(
    endpoint: &str,
    region: &str,
    bucket: &str,
    key: &str,
    path_style: bool,
) -> Result<(String, String, String)> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    let (scheme, host) = if endpoint.is_empty() {
        ("https".to_string(), format!("s3.{region}.amazonaws.com"))
    } else if let Some((s, h)) = endpoint.split_once("://") {
        (s.to_ascii_lowercase(), h.to_string())
    } else {
        ("https".to_string(), endpoint.to_string())
    };
    if host.contains('/') {
        bail!("The endpoint must be a host name (optionally with scheme and port), without a path");
    }
    let key = encode_path(key);
    Ok(if path_style {
        (scheme, host, format!("/{bucket}/{key}"))
    } else {
        (scheme, format!("{bucket}.{host}"), format!("/{key}"))
    })
}

impl Service for S3 {
    fn id(&self) -> &str {
        "s3"
    }
    fn name(&self) -> &str {
        "Amazon S3 / S3-compatible"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("access_key", "Access key ID", ""),
            Field::password("secret_key", "Secret access key"),
            Field::text("region", "Region", "us-east-1")
                .help("AWS region (e.g. eu-central-1). Cloudflare R2: auto. MinIO: us-east-1 unless configured otherwise"),
            Field::text("bucket", "Bucket", ""),
            Field::text("endpoint", "Endpoint (S3-compatible)", "").help(
                "Leave empty for AWS. Examples: <account>.r2.cloudflarestorage.com, s3.eu-central-1.wasabisys.com, \
                 fra1.digitaloceanspaces.com, s3.us-west-004.backblazeb2.com, http://localhost:9000 (MinIO)",
            ),
            Field::bool("path_style", "Use path-style URLs", false)
                .help("https://endpoint/bucket/key instead of https://bucket.endpoint/key (needed by MinIO and dotted bucket names)"),
            Field::choice(
                "storage_class",
                "Storage class",
                vec![
                    ("", "Default"),
                    ("STANDARD", "Standard"),
                    ("INTELLIGENT_TIERING", "Intelligent-Tiering"),
                    ("STANDARD_IA", "Standard-IA"),
                    ("ONEZONE_IA", "One Zone-IA"),
                    ("GLACIER_IR", "Glacier Instant Retrieval"),
                    ("REDUCED_REDUNDANCY", "Reduced redundancy"),
                ],
                "",
            ),
            Field::bool("public_acl", "Set public-read ACL", true).help(
                "Sends x-amz-acl: public-read. Disable for buckets with Object Ownership \"Bucket owner enforced\" and for R2",
            ),
        ];
        f.extend(path_fields("Object prefix / path", "WaylandShot/%y/%mo/"));
        f.push(custom_url_field("Custom domain / URL"));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_key").is_empty()
            && !cfg.str("secret_key").is_empty()
            && !cfg.str("bucket").is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if !self.is_configured(cfg) {
            bail!("Amazon S3: access key, secret key and bucket are required");
        }
        let mut region = cfg.str("region").trim().to_string();
        if region.is_empty() {
            region = "us-east-1".into();
        }
        let bucket = cfg.str("bucket").trim().to_string();
        let key = Target::new(cfg, req).key();
        let (scheme, host, uri) = object_location(
            &cfg.str("endpoint"),
            &region,
            &bucket,
            &key,
            cfg.bool("path_style"),
        )?;
        let url = format!("{scheme}://{host}{uri}");
        // reqwest omits default ports from the Host header; sign exactly what is sent.
        let parsed = url::Url::parse(&url).context("invalid S3 endpoint")?;
        let host_header = match parsed.port() {
            Some(p) => format!("{}:{p}", parsed.host_str().unwrap_or_default()),
            None => parsed.host_str().unwrap_or_default().to_string(),
        };

        let payload_hash = sha256_hex(req.data);
        let amz_date = jiff::Timestamp::now()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string();
        let storage_class = cfg.str("storage_class");
        let mut headers: Vec<(&str, &str)> = vec![
            ("host", &host_header),
            ("content-type", &req.mime),
            ("x-amz-content-sha256", &payload_hash),
            ("x-amz-date", &amz_date),
        ];
        if cfg.bool("public_acl") {
            headers.push(("x-amz-acl", "public-read"));
        }
        if !storage_class.is_empty() {
            headers.push(("x-amz-storage-class", &storage_class));
        }
        let (access, secret) = (cfg.str("access_key"), cfg.str("secret_key"));
        let signer = SigV4 {
            access_key: access.trim(),
            secret_key: secret.trim(),
            region: &region,
            service: "s3",
            amz_date: &amz_date,
        };
        let auth = signer.authorization("PUT", parsed.path(), &[], &headers, &payload_hash);

        let mut rb = http::client()
            .put(parsed.as_str())
            .header("Authorization", auth)
            .body(http::body(req.data, ctx));
        for (k, v) in headers.iter().filter(|(k, _)| *k != "host") {
            rb = rb.header(*k, *v);
        }
        let response = http::send_text(rb)?;
        let url = custom_url(&cfg.str("custom_url"), &key).unwrap_or_else(|| parsed.to_string());
        Ok(UploadResult {
            response,
            ..UploadResult::url(url)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    /// aws-sig-v4-test-suite "get-vanilla".
    #[test]
    fn sigv4_get_vanilla() {
        let s = SigV4 {
            access_key: "AKIDEXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            region: "us-east-1",
            service: "service",
            amz_date: "20150830T123600Z",
        };
        let headers = [
            ("Host", "example.amazonaws.com"),
            ("X-Amz-Date", "20150830T123600Z"),
        ];
        let (creq, _) = s.canonical_request("GET", "/", &[], &headers, EMPTY);
        assert_eq!(
            creq,
            format!(
                "GET\n/\n\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\nhost;x-amz-date\n{EMPTY}"
            )
        );
        assert_eq!(
            s.authorization("GET", "/", &[], &headers, EMPTY),
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    fn s3_example_signer() -> SigV4<'static> {
        SigV4 {
            access_key: "AKIAIOSFODNN7EXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            region: "us-east-1",
            service: "s3",
            amz_date: "20130524T000000Z",
        }
    }

    /// S3 documentation example "PUT Object" (signature with payload hash).
    #[test]
    fn sigv4_s3_put_object() {
        let payload = sha256_hex(b"Welcome to Amazon S3.");
        assert_eq!(
            payload,
            "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072"
        );
        let (_, _, uri) = object_location(
            "s3.amazonaws.com",
            "us-east-1",
            "examplebucket",
            "test$file.text",
            false,
        )
        .unwrap();
        assert_eq!(uri, "/test%24file.text");
        let headers = [
            ("Host", "examplebucket.s3.amazonaws.com"),
            ("Date", "Fri, 24 May 2013 00:00:00 GMT"),
            ("x-amz-date", "20130524T000000Z"),
            ("x-amz-storage-class", "REDUCED_REDUNDANCY"),
            ("x-amz-content-sha256", &payload),
        ];
        let auth = s3_example_signer().authorization("PUT", &uri, &[], &headers, &payload);
        assert!(auth.ends_with(
            "SignedHeaders=date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class, \
             Signature=98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
        ));
    }

    /// S3 documentation example "GET Object" with a Range header.
    #[test]
    fn sigv4_s3_get_object() {
        let headers = [
            ("host", "examplebucket.s3.amazonaws.com"),
            ("range", "bytes=0-9"),
            ("x-amz-content-sha256", EMPTY),
            ("x-amz-date", "20130524T000000Z"),
        ];
        let auth = s3_example_signer().authorization("GET", "/test.txt", &[], &headers, EMPTY);
        assert!(auth.ends_with(
            "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        ));
    }

    #[test]
    fn locations() {
        assert_eq!(
            object_location("", "eu-central-1", "b", "a/x y.png", false).unwrap(),
            (
                "https".into(),
                "b.s3.eu-central-1.amazonaws.com".into(),
                "/a/x%20y.png".into()
            )
        );
        assert_eq!(
            object_location("http://localhost:9000/", "us-east-1", "b", "x.png", true).unwrap(),
            ("http".into(), "localhost:9000".into(), "/b/x.png".into())
        );
    }
}
