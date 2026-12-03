//! Box (API 2.0). Box requires an exactly registered redirect URI, so a fixed port is used.

use super::*;
use crate::upload::http::{self, json_str};
use crate::upload::{FileRequest, UploadResult};
use reqwest::blocking::multipart;
use serde_json::json;

const TOKEN_URL: &str = "https://api.box.com/oauth2/token";
const DEFAULT_PORT: u16 = 53682;

pub struct BoxCom;

/// "name.ext" → "name (suffix).ext"
pub(super) fn with_suffix(name: &str, suffix: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({suffix}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({suffix})"),
    }
}

fn upload_once(
    token: &str,
    folder: &str,
    name: &str,
    req: &FileRequest,
    ctx: &UploadContext,
) -> Result<(u16, String)> {
    // "attributes" must precede the file part.
    let attrs = json!({ "name": name, "parent": { "id": folder } });
    let file = FileRequest {
        data: req.data,
        file_name: name,
        mime: req.mime.clone(),
    };
    let form = multipart::Form::new()
        .text("attributes", attrs.to_string())
        .part("file", http::file_part(&file, ctx)?);
    let (status, text, _) = send_raw(
        http::client()
            .post("https://upload.box.com/api/2.0/files/content")
            .bearer_auth(token)
            .multipart(form),
    )?;
    Ok((status, text))
}

impl Service for BoxCom {
    fn id(&self) -> &str {
        "box"
    }
    fn name(&self) -> &str {
        "Box"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = oauth_fields(
            "Create a \"Custom App\" with \"User Authentication (OAuth 2.0)\" at app.box.com/developers/console. \
             Set the redirect URI to http://127.0.0.1:53682/ (must match the redirect port below), enable the \
             scope \"Write all files and folders\", and copy client ID and client secret here.",
            DEFAULT_PORT as i64,
            "Box only accepts the exact redirect URI registered in the developer console: http://127.0.0.1:<port>/",
        );
        f.push(
            Field::text("folder_id", "Folder ID", "0")
                .help("0 = root folder; otherwise the number from app.box.com/folder/<ID>"),
        );
        f.push(Field::bool(
            "create_shared_link",
            "Create shared link (open access)",
            true,
        ));
        f.push(Field::bool("direct_link", "Use direct download link", false).help(
            "Box only provides direct download links for paid accounts; falls back to the normal shared link",
        ));
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("access_token").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        let ep = OAuthEndpoints {
            auth_url: "https://account.box.com/api/oauth2/authorize",
            token_url: TOKEN_URL,
            scope: "",
            extra_auth_params: &[],
            use_pkce: false,
            fixed_port: Some(redirect_port(cfg).unwrap_or(DEFAULT_PORT)),
        };
        oauth_action(cfg, action, &ep)
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let token = oauth::access_token(cfg, TOKEN_URL)?;
        let mut folder = cfg.str("folder_id").trim().to_string();
        if folder.is_empty() {
            folder = "0".into();
        }
        let (mut status, mut text) = upload_once(&token, &folder, req.file_name, req, ctx)?;
        if status == 409 {
            // Name already used in that folder: retry once with a unique suffix.
            let name = with_suffix(
                req.file_name,
                &jiff::ZonedDateTime::now()
                    .strftime("%Y%m%d%H%M%S%3f")
                    .to_string(),
            );
            (status, text) = upload_once(&token, &folder, &name, req, ctx)?;
        }
        if !(200..300).contains(&status) {
            bail!("HTTP {status}: {}", http::truncate(&text, 500));
        }
        let v = parse_json(&text)?;
        let id = json_str(&v, "entries.0.id").context("no file id in upload response")?;
        if !cfg.bool("create_shared_link") {
            let mut r = UploadResult::url(format!("https://app.box.com/file/{id}"));
            r.response = text;
            return Ok(r);
        }
        let shared = http::send_json(
            http::client()
                .put(format!("https://api.box.com/2.0/files/{id}"))
                .query(&[("fields", "shared_link")])
                .bearer_auth(&token)
                .json(&json!({ "shared_link": { "access": "open" } })),
        )
        .context("creating shared link")?;
        let page =
            json_str(&shared, "shared_link.url").context("no shared_link.url in response")?;
        let url = if cfg.bool("direct_link") {
            json_str(&shared, "shared_link.download_url").unwrap_or(page)
        } else {
            page
        };
        let mut r = UploadResult::url(url);
        r.response = text;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn suffix() {
        assert_eq!(super::with_suffix("a.png", "1"), "a (1).png");
        assert_eq!(super::with_suffix("README", "1"), "README (1)");
        assert_eq!(super::with_suffix(".hidden", "1"), ".hidden (1)");
    }
}
