//! OneDrive via Microsoft Graph (Microsoft identity platform v2 OAuth).

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use base64::Engine;
use serde_json::json;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const SIMPLE_LIMIT: usize = 4 * 1024 * 1024;
/// Upload session chunk; must be a multiple of 320 KiB.
const CHUNK: usize = 32 * 320 * 1024; // 10 MiB

pub struct OneDrive;

fn tenant(cfg: &Value) -> String {
    let t = cfg.str("tenant");
    if t.trim().is_empty() {
        "common".into()
    } else {
        t.trim().to_string()
    }
}

fn token_url(cfg: &Value) -> String {
    format!(
        "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
        tenant(cfg)
    )
}

/// Direct-download URL for a sharing link, using the OneDrive shares API encoding.
pub(super) fn direct_link(web_url: &str) -> String {
    let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(web_url.as_bytes());
    format!("https://api.onedrive.com/v1.0/shares/u!{enc}/root/content")
}

fn upload(token: &str, path: &str, req: &FileRequest, ctx: &UploadContext) -> Result<Value> {
    let item = format!("{GRAPH}/me/drive/root:/{}:", encode_path(path));
    if req.data.len() < SIMPLE_LIMIT {
        return http::send_json(
            http::client()
                .put(format!("{item}/content"))
                .query(&[("@microsoft.graph.conflictBehavior", "rename")])
                .bearer_auth(token)
                .header("Content-Type", &req.mime)
                .body(http::body(req.data, ctx)),
        );
    }
    let v = http::send_json(
        http::client()
            .post(format!("{item}/createUploadSession"))
            .bearer_auth(token)
            .json(&json!({ "item": { "@microsoft.graph.conflictBehavior": "rename" } })),
    )?;
    let upload_url = json_str(&v, "uploadUrl").context("no uploadUrl in upload session")?;
    let total = req.data.len() as u64;
    let mut offset = 0usize;
    while offset < req.data.len() {
        if ctx.is_cancelled() {
            let _ = http::client().delete(&upload_url).send();
            bail!("upload cancelled");
        }
        let end = (offset + CHUNK).min(req.data.len());
        // The upload URL is pre-authenticated; it must not get an Authorization header.
        let (status, text, _) = send_raw(
            http::client()
                .put(&upload_url)
                .header(
                    "Content-Range",
                    format!("bytes {}-{}/{}", offset, end - 1, total),
                )
                .body(chunk_body(
                    &req.data[offset..end],
                    offset as u64,
                    total,
                    ctx,
                )),
        )?;
        match status {
            200 | 201 => return parse_json(&text),
            202 => offset = end,
            _ => bail!(
                "Upload chunk failed: HTTP {status}: {}",
                http::truncate(&text, 500)
            ),
        }
    }
    bail!("OneDrive did not finalize the upload")
}

impl Service for OneDrive {
    fn id(&self) -> &str {
        "onedrive"
    }
    fn name(&self) -> &str {
        "OneDrive"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = oauth_fields(
            "Register an app at entra.microsoft.com → App registrations (supported account types: personal and \
             work/school accounts). Under Authentication add the platform \"Mobile and desktop applications\" \
             with the redirect URI http://127.0.0.1 (if the portal rejects it, add it to \"replyUrlsWithType\" \
             in the Manifest editor; the port is ignored for loopback URIs) and enable \"Allow public client flows\". Add the delegated \
             Graph permissions Files.ReadWrite and offline_access. Leave the client secret empty.",
            0,
            "0 = pick a free port automatically (the port is ignored for loopback redirect URIs)",
        );
        f.insert(
            1,
            Field::text("tenant", "Tenant", "common")
                .help("common, consumers, organizations or a tenant ID"),
        );
        f.push(
            Field::text("folder_path", "Folder path", "WaylandShot/%y-%mo")
                .help("Folder in your OneDrive; name pattern tokens supported"),
        );
        f.push(Field::bool("create_link", "Create sharing link", true));
        f.push(Field::choice(
            "link_scope",
            "Link scope",
            vec![
                ("anonymous", "Anyone with the link"),
                ("organization", "People in my organization"),
            ],
            "anonymous",
        ));
        f.push(Field::bool(
            "direct_link",
            "Use direct download link",
            false,
        ));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        let auth_url = format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/authorize",
            tenant(cfg)
        );
        let tok = token_url(cfg);
        let ep = OAuthEndpoints {
            auth_url: &auth_url,
            token_url: &tok,
            scope: "Files.ReadWrite offline_access",
            extra_auth_params: &[],
            use_pkce: true,
            fixed_port: redirect_port(cfg),
        };
        oauth_action(cfg, action, &ep)
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = oauth::access_token(cfg, &token_url(cfg))?;
        let folder = expand_pattern(&cfg.str("folder_path"));
        let path = join_path(&[&folder, req.file_name]);
        let item = upload(&token, &path, req, ctx)?;
        if !cfg.bool("create_link") {
            let url = json_str(&item, "webUrl").unwrap_or_default();
            let mut r = UploadResult::url(url);
            r.response = item.to_string();
            return Ok(r);
        }
        let id = json_str(&item, "id").context("no item id in response")?;
        let mut scope = cfg.str("link_scope");
        if scope.is_empty() {
            scope = "anonymous".into();
        }
        let link = http::send_json(
            http::client()
                .post(format!("{GRAPH}/me/drive/items/{id}/createLink"))
                .bearer_auth(&token)
                .json(&json!({ "type": "view", "scope": scope })),
        )
        .context("creating sharing link")?;
        let web =
            json_str(&link, "link.webUrl").context("no link.webUrl in createLink response")?;
        let url = if cfg.bool("direct_link") {
            direct_link(&web)
        } else {
            web
        };
        let mut r = UploadResult::url(url);
        r.response = item.to_string();
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct() {
        assert_eq!(
            direct_link("https://1drv.ms/i/s!abc"),
            "https://api.onedrive.com/v1.0/shares/u!aHR0cHM6Ly8xZHJ2Lm1zL2kvcyFhYmM/root/content"
        );
        assert_eq!(CHUNK % (320 * 1024), 0);
    }
}
