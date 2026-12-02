//! Shared folder: copy to a local or mounted folder (Nextcloud/Syncthing sync dir, nginx root,
//! SMB/NFS mount) and build the URL from an HTTP home path.

use super::{CATS, PATTERN_HELP, clean_dir, expand_pattern, file_name, home_url};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;

pub struct SharedFolder;

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()
            .map(|h| h.join(rest))
            .unwrap_or_else(|| PathBuf::from(path)),
        None if path == "~" => dirs::home_dir().unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    }
}

/// Avoid overwriting: "name.png" → "name (1).png", ...
fn unique_path(dir: &std::path::Path, name: &str) -> (PathBuf, String) {
    let mut candidate = name.to_string();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut i = 1;
    while dir.join(&candidate).exists() {
        candidate = format!("{stem} ({i}){ext}");
        i += 1;
    }
    (dir.join(&candidate), candidate)
}

impl Service for SharedFolder {
    fn id(&self) -> &str {
        "sharedfolder"
    }
    fn name(&self) -> &str {
        "Shared folder"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("folder", "Folder", "").help("Local or mounted folder, e.g. ~/Nextcloud/Screenshots or /srv/http/screens"),
            Field::text("upload_path", "Sub folder", "%y/%mo").help(PATTERN_HELP),
            Field::bool("random_name", "Use random file name", false),
            Field::text("http_home", "HTTP home path", "")
                .help("Public URL of the folder, e.g. https://example.com/screens/ (or a template with {path}/{dir}/{filename})"),
            Field::bool("append_dir", "Append sub folder to URL", true),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("folder").trim().is_empty()
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        let folder = cfg.str("folder");
        if folder.trim().is_empty() {
            bail!("Shared folder: no folder configured");
        }
        let sub = clean_dir(&expand_pattern(&cfg.str("upload_path")));
        let mut dir = expand_home(expand_pattern(folder.trim()).as_str());
        if !sub.is_empty() {
            dir = dir.join(&sub);
        }
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        let (path, name) = unique_path(&dir, &file_name(cfg, req));
        // Write to a temp file first so sync clients/web servers never see a partial file.
        let tmp = dir.join(format!(".{name}.part"));
        {
            let mut f = std::fs::File::create(&tmp)
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            let total = req.data.len() as u64;
            for (i, chunk) in req.data.chunks(256 * 1024).enumerate() {
                if ctx.is_cancelled() {
                    drop(f);
                    let _ = std::fs::remove_file(&tmp);
                    bail!("upload cancelled");
                }
                f.write_all(chunk)?;
                ctx.report(((i * 256 * 1024 + chunk.len()) as u64).min(total), total);
            }
            f.sync_all().ok();
        }
        std::fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
        let response = format!("Copied to {}", path.display());
        match home_url(&cfg.str("http_home"), &sub, cfg.bool("append_dir"), &name) {
            Some(url) => Ok(UploadResult {
                response,
                ..UploadResult::url(url)
            }),
            None => {
                let file_url = url::Url::from_file_path(&path)
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                Ok(UploadResult {
                    url: file_url,
                    response,
                    is_url_expected: false,
                    ..Default::default()
                })
            }
        }
    }
}
