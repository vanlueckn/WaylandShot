//! Seafile: upload via the api2 upload link and optionally create a share link
//! (api/v2.1/share-links).

use super::{CATS, Target, custom_url, custom_url_field, path_fields};
use crate::upload::http::{self, json_str};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::multipart;
use serde_json::{Value, json};

pub struct Seafile;

fn server(cfg: &Value) -> Result<String> {
    let s = cfg.str("server").trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        bail!("Seafile: server URL is not set");
    }
    Ok(if s.contains("://") {
        s
    } else {
        format!("https://{s}")
    })
}

fn token_header(cfg: &Value) -> Result<String> {
    let t = cfg.str("token");
    if t.trim().is_empty() {
        bail!("Seafile: API token is not set (enter one or use \"Get token\")");
    }
    Ok(format!("Token {}", t.trim()))
}

/// "/a/b" style absolute path for a cleaned relative dir.
pub(crate) fn abs(dir: &str) -> String {
    format!("/{}", dir.trim_matches('/'))
}

impl Seafile {
    fn ensure_dir(&self, base: &str, repo: &str, auth: &str, dir: &str) -> Result<()> {
        let client = http::client();
        let mut cur = String::new();
        for seg in dir.split('/').filter(|s| !s.is_empty()) {
            cur = format!("{cur}/{seg}");
            let url = format!("{base}/api2/repos/{repo}/dir/");
            let resp = http::send(
                client
                    .get(&url)
                    .query(&[("p", &cur)])
                    .header("Authorization", auth),
            )?;
            if resp.status().is_success() {
                continue;
            }
            if resp.status().as_u16() != 404 {
                bail!(
                    "Seafile: checking {cur}: HTTP {}: {}",
                    resp.status(),
                    http::truncate(&resp.text().unwrap_or_default(), 300)
                );
            }
            http::send_text(
                client
                    .post(&url)
                    .query(&[("p", &cur)])
                    .header("Authorization", auth)
                    .form(&[("operation", "mkdir")]),
            )
            .with_context(|| format!("Seafile: creating directory {cur}"))?;
        }
        Ok(())
    }

    fn share_link(
        &self,
        cfg: &Value,
        base: &str,
        repo: &str,
        auth: &str,
        path: &str,
    ) -> Result<String> {
        let client = http::client();
        let mut body = json!({ "repo_id": repo, "path": path });
        let pw = cfg.str("share_password");
        if !pw.is_empty() {
            body["password"] = json!(pw);
        }
        let days = cfg.int("expire_days");
        if days > 0 {
            body["expire_days"] = json!(days);
        }
        let created = http::send_json(
            client
                .post(format!("{base}/api/v2.1/share-links/"))
                .header("Authorization", auth)
                .json(&body),
        );
        let link = match created {
            Ok(v) => json_str(&v, "link").ok_or_else(|| {
                anyhow!(
                    "Seafile: no share link returned: {}",
                    http::truncate(&v.to_string(), 300)
                )
            })?,
            Err(create_err) => {
                // Probably exists already: look it up. If that fails too, report why the
                // creation failed (e.g. password policy, permissions), not the lookup.
                let existing = http::send_json(
                    client
                        .get(format!("{base}/api/v2.1/share-links/"))
                        .query(&[("repo_id", repo), ("path", path)])
                        .header("Authorization", auth),
                )
                .ok()
                .and_then(|v| json_str(&v, "0.link"));
                match existing {
                    Some(link) => link,
                    None => return Err(create_err.context("Seafile: creating share link")),
                }
            }
        };
        Ok(if cfg.bool("direct_link") {
            format!("{}/?raw=1", link.trim_end_matches('/'))
        } else {
            link
        })
    }
}

impl Service for Seafile {
    fn id(&self) -> &str {
        "seafile"
    }
    fn name(&self) -> &str {
        "Seafile"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("server", "Server URL", "").help("e.g. https://seafile.example.com"),
            Field::password("token", "API token")
                .help("Seafile web → Settings → Web API Auth Token, or use \"Get token\" below"),
            Field::text("username", "Username (for Get token)", ""),
            Field::password("password", "Password (for Get token)")
                .help("Only used to obtain the token; can be cleared afterwards"),
            Field::action("get_token", "Get token"),
            Field::text("repo_id", "Library ID", "")
                .help("From the library URL (/library/<id>/...); \"Use default library\" fills it"),
            Field::action("default_repo", "Use default library"),
        ];
        f.extend(path_fields("Path in library", "Screenshots/%y/%mo/"));
        f.extend([
            Field::bool("create_share", "Create share link", true),
            Field::bool("direct_link", "Direct link (raw file)", true)
                .help("Appends ?raw=1 so images open directly"),
            Field::password("share_password", "Share link password (optional)"),
            Field::number("expire_days", "Share link expires after (days)", 0).help("0 = never"),
            custom_url_field("Custom URL"),
        ]);
        f
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("server").is_empty()
            && !cfg.str("token").is_empty()
            && !cfg.str("repo_id").is_empty()
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        let base = server(cfg)?;
        match action {
            "get_token" => {
                let v = http::send_json(
                    http::client()
                        .post(format!("{base}/api2/auth-token/"))
                        .form(&[
                            ("username", cfg.str("username")),
                            ("password", cfg.str("password")),
                        ]),
                )?;
                let token = json_str(&v, "token")
                    .ok_or_else(|| anyhow!("Seafile: no token in response: {v}"))?;
                cfg.set("token", token);
                Ok("Token obtained".into())
            }
            "default_repo" => {
                let v = http::send_json(
                    http::client()
                        .get(format!("{base}/api2/default-repo/"))
                        .header("Authorization", token_header(cfg)?),
                )?;
                if !v["exists"].as_bool().unwrap_or(false) {
                    bail!("Seafile: this account has no default library");
                }
                let id = json_str(&v, "repo_id")
                    .ok_or_else(|| anyhow!("Seafile: no repo_id in response"))?;
                cfg.set("repo_id", id.clone());
                Ok(format!("Library {id} selected"))
            }
            other => bail!("unknown action {other}"),
        }
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let base = server(cfg)?;
        let auth = token_header(cfg)?;
        let repo = cfg.str("repo_id").trim().to_string();
        if repo.is_empty() {
            bail!("Seafile: library ID is not set");
        }
        let target = Target::new(cfg, req);
        let parent = abs(&target.dir);
        self.ensure_dir(&base, &repo, &auth, &target.dir)?;

        let link = http::send_json(
            http::client()
                .get(format!("{base}/api2/repos/{repo}/upload-link/"))
                .query(&[("p", &parent)])
                .header("Authorization", &auth),
        )
        .context("Seafile: getting upload link")?;
        let link = link
            .as_str()
            .ok_or_else(|| anyhow!("Seafile: unexpected upload link response {link}"))?
            .to_string();

        let part = http::file_part(
            &FileRequest {
                data: req.data,
                file_name: &target.name,
                mime: req.mime.clone(),
            },
            ctx,
        )?;
        let form = multipart::Form::new()
            .part("file", part)
            .text("parent_dir", parent.clone())
            .text("replace", "0");
        let response = http::send_text(
            http::client()
                .post(link)
                .query(&[("ret-json", "1")])
                .header("Authorization", &auth)
                .multipart(form),
        )?;
        let v: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
        // The server renames on conflict; use the stored name.
        let stored = json_str(&v, "0.name").unwrap_or_else(|| target.name.clone());
        let key = super::join(&target.dir, &stored);
        let path = abs(&key);

        let url = if let Some(u) = custom_url(&cfg.str("custom_url"), &key) {
            u
        } else if cfg.bool("create_share") {
            self.share_link(cfg, &base, &repo, &auth, &path)?
        } else {
            format!("{base}/lib/{repo}/file{}", super::encode_path(&path))
        };
        Ok(UploadResult {
            response,
            ..UploadResult::url(url)
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn abs_paths() {
        assert_eq!(super::abs(""), "/");
        assert_eq!(super::abs("a/b"), "/a/b");
    }
}
