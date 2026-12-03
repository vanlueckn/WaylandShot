//! Shared folder: copy to a local or mounted folder (Nextcloud/Syncthing sync dir, nginx root,
//! SMB/NFS mount) and build the URL from an HTTP home path.

use super::{CATS, PATTERN_HELP, clean_dir, expand_pattern, file_name, home_url};
use crate::upload::{
    Category, Field, FileRequest, Service, SettingsExt, UploadContext, UploadResult,
};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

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

/// Candidate names that avoid overwriting: "name.png", "name (1).png", ...
fn candidate_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    std::iter::once(name.to_string()).chain((1..).map(move |i| format!("{stem} ({i}){ext}")))
}

/// Rename `from` to `to` unless `to` exists, atomically (renameat2 RENAME_NOREPLACE).
fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are valid NUL-terminated strings that outlive the call.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Move the finished temp file to the first free name in `dir`, claiming the name atomically
/// so concurrent uploads never overwrite each other. Returns (final path, file name).
fn claim_name(tmp: &Path, dir: &Path, name: &str) -> Result<(PathBuf, String)> {
    for candidate in candidate_names(name).take(10_000) {
        let path = dir.join(&candidate);
        match rename_noreplace(tmp, &path) {
            Ok(()) => return Ok((path, candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // Filesystem without RENAME_NOREPLACE (some network mounts): hard link (fails if
            // the name exists), else fall back to check-then-rename.
            Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) => {
                match std::fs::hard_link(tmp, &path) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(tmp);
                        return Ok((path, candidate));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(_) if !path.exists() => {
                        std::fs::rename(tmp, &path)
                            .with_context(|| format!("cannot write {}", path.display()))?;
                        return Ok((path, candidate));
                    }
                    Err(_) => continue,
                }
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot write {}", path.display()));
            }
        }
    }
    bail!("no free file name for {name} in {}", dir.display())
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
        let wanted = file_name(cfg, req);
        // Write to a temp file first so sync clients/web servers never see a partial file.
        let tmp = dir.join(format!(".{wanted}.{:08x}.part", rand::random::<u32>()));
        {
            let mut f = std::fs::File::create_new(&tmp)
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
        let (path, name) = claim_name(&tmp, &dir, &wanted).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_free_names_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("ws-local-test-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut names = Vec::new();
        for i in 0..3 {
            let tmp = dir.join(format!(".tmp{i}.part"));
            std::fs::write(&tmp, format!("{i}")).unwrap();
            let (path, name) = claim_name(&tmp, &dir, "shot.png").unwrap();
            assert!(!tmp.exists());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{i}"));
            names.push(name);
        }
        assert_eq!(names, ["shot.png", "shot (1).png", "shot (2).png"]);
        let names: Vec<_> = candidate_names("noext").take(2).collect();
        assert_eq!(names, ["noext", "noext (1)"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
