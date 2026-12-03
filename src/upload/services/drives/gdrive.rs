//! Google Drive (API v3). Multipart upload for small files, chunked resumable upload above.

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use serde_json::json;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const MULTIPART_LIMIT: usize = 5 * 1024 * 1024;
/// Resumable chunk size; must be a multiple of 256 KiB.
const CHUNK: usize = 32 * 1024 * 1024;
const FIELDS: &str = "id,name,webViewLink,webContentLink";

pub struct GoogleDrive;

fn endpoints(cfg: &Value) -> OAuthEndpoints<'static> {
    OAuthEndpoints {
        auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
        token_url: TOKEN_URL,
        scope: "https://www.googleapis.com/auth/drive.file",
        extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
        use_pkce: true,
        fixed_port: redirect_port(cfg),
    }
}

/// Build a `multipart/related` body (metadata JSON part + media part).
pub(super) fn multipart_related(
    boundary: &str,
    metadata: &Value,
    mime: &str,
    data: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(data.len() + 512);
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Type: {mime}\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn upload(cfg: &Value, token: &str, req: &FileRequest, ctx: &UploadContext) -> Result<Value> {
    let mut meta = json!({ "name": req.file_name, "mimeType": req.mime });
    let folder = cfg.str("folder_id");
    if !folder.trim().is_empty() {
        meta["parents"] = json!([folder.trim()]);
    }
    let all_drives = if cfg.bool("shared_drive") {
        "true"
    } else {
        "false"
    };
    let total = req.data.len() as u64;

    if req.data.len() <= MULTIPART_LIMIT {
        let boundary = format!("waylandshot{}", uuid::Uuid::new_v4().simple());
        let body = multipart_related(&boundary, &meta, &req.mime, req.data);
        return http::send_json(
            http::client()
                .post("https://www.googleapis.com/upload/drive/v3/files")
                .query(&[
                    ("uploadType", "multipart"),
                    ("fields", FIELDS),
                    ("supportsAllDrives", all_drives),
                ])
                .bearer_auth(token)
                .header(
                    "Content-Type",
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(http::body(&body, ctx)),
        );
    }

    // Resumable: initiate a session, then PUT chunks with Content-Range.
    let (status, text, headers) = send_raw(
        http::client()
            .post("https://www.googleapis.com/upload/drive/v3/files")
            .query(&[
                ("uploadType", "resumable"),
                ("fields", FIELDS),
                ("supportsAllDrives", all_drives),
            ])
            .bearer_auth(token)
            .header("X-Upload-Content-Type", &req.mime)
            .header("X-Upload-Content-Length", total.to_string())
            .json(&meta),
    )?;
    if !(200..300).contains(&status) {
        bail!(
            "Starting resumable upload failed: HTTP {status}: {}",
            http::truncate(&text, 500)
        );
    }
    let session = headers
        .get("location")
        .and_then(|v| v.to_str().ok())
        .context("no Location header for resumable upload")?
        .to_string();
    let mut offset = 0usize;
    let mut stalled = 0;
    loop {
        check_cancel(ctx)?;
        let end = (offset + CHUNK).min(req.data.len());
        let chunk = &req.data[offset..end];
        let (status, text, headers) = send_raw(
            http::client()
                .put(&session)
                .header(
                    "Content-Range",
                    format!("bytes {}-{}/{}", offset, end - 1, total),
                )
                .body(chunk_body(chunk, offset as u64, total, ctx)),
        )?;
        match status {
            200 | 201 => return parse_json(&text),
            // Resume from what the server actually persisted, which may be less than sent.
            308 => {
                let next = resume_offset(headers.get("range").and_then(|v| v.to_str().ok()))
                    .min(req.data.len());
                stalled = if next > offset { 0 } else { stalled + 1 };
                if stalled >= 5 {
                    bail!("Google Drive upload makes no progress");
                }
                offset = next;
            }
            _ => bail!(
                "Upload chunk failed: HTTP {status}: {}",
                http::truncate(&text, 500)
            ),
        }
        if offset >= req.data.len() {
            bail!("Google Drive did not finalize the upload");
        }
    }
}

/// Next byte to send after a 308 reply: the `Range: bytes=0-N` header names the bytes the
/// server has received; without it nothing was received.
fn resume_offset(range: Option<&str>) -> usize {
    range
        .and_then(|r| r.trim().strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(_, last)| last.trim().parse::<usize>().ok())
        .map_or(0, |last| last + 1)
}

impl Service for GoogleDrive {
    fn id(&self) -> &str {
        "googledrive"
    }
    fn name(&self) -> &str {
        "Google Drive"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = oauth_fields(
            "Google Cloud Console → APIs & Services: enable the Google Drive API, configure the OAuth consent \
             screen and create an OAuth client ID of type \"Desktop app\". Desktop clients accept any loopback \
             redirect (http://127.0.0.1:<any port>/). Enter both client ID and client secret.",
            0,
            "0 = pick a free port automatically (works with Desktop app clients)",
        );
        f.push(Field::text("folder_id", "Folder ID (optional)", "").help(
            "ID from the folder URL (drive.google.com/drive/folders/<ID>). Empty = My Drive root. \
             With the drive.file scope the folder must have been created by WaylandShot or shared with it",
        ));
        f.push(
            Field::bool("shared_drive", "Folder is in a shared drive", false)
                .help("Sets supportsAllDrives"),
        );
        f.push(Field::bool(
            "make_public",
            "Make public (anyone with the link can view)",
            true,
        ));
        f.push(Field::choice(
            "link_type",
            "Link type",
            vec![
                ("view", "View page (webViewLink)"),
                ("download", "Direct download link"),
            ],
            "view",
        ));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        let ep = endpoints(cfg);
        oauth_action(cfg, action, &ep)
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = oauth::access_token(cfg, TOKEN_URL)?;
        let file = upload(cfg, &token, req, ctx)?;
        let id = json_str(&file, "id").context("no file id in response")?;
        let all_drives = if cfg.bool("shared_drive") {
            "true"
        } else {
            "false"
        };
        if cfg.bool("make_public") {
            http::send_text(
                http::client()
                    .post(format!(
                        "https://www.googleapis.com/drive/v3/files/{id}/permissions"
                    ))
                    .query(&[("supportsAllDrives", all_drives)])
                    .bearer_auth(&token)
                    .json(&json!({ "role": "reader", "type": "anyone" })),
            )
            .context("making file public")?;
        }
        let url = if cfg.str("link_type") == "download" {
            json_str(&file, "webContentLink")
                .unwrap_or_else(|| format!("https://drive.google.com/uc?id={id}&export=download"))
        } else {
            json_str(&file, "webViewLink")
                .unwrap_or_else(|| format!("https://drive.google.com/file/d/{id}/view"))
        };
        let mut r = UploadResult::url(url);
        r.response = file.to_string();
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_body() {
        let b = multipart_related("XX", &json!({ "name": "a.txt" }), "text/plain", b"hi");
        let s = String::from_utf8(b).unwrap();
        assert_eq!(
            s,
            "--XX\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{\"name\":\"a.txt\"}\r\n--XX\r\nContent-Type: text/plain\r\n\r\nhi\r\n--XX--\r\n"
        );
        assert_eq!(CHUNK % (256 * 1024), 0);
    }

    #[test]
    fn resume_offset_from_range_header() {
        assert_eq!(resume_offset(Some("bytes=0-262143")), 262_144);
        assert_eq!(resume_offset(Some(" bytes=0-0")), 1);
        assert_eq!(resume_offset(None), 0);
        assert_eq!(resume_offset(Some("garbage")), 0);
    }
}
