//! Persistent configuration (ShareX-like: application settings, hotkeys/workflows,
//! uploader credentials and history), stored as JSON in `~/.config/waylandshot`.

pub mod hotkeys;
pub mod settings;
pub mod task;
pub mod uploaders;

use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub use hotkeys::{HotkeySetting, HotkeysConfig, Job};
pub use settings::ApplicationConfig;
pub use task::*;
pub use uploaders::UploadersConfig;

pub const APP_NAME: &str = "WaylandShot";
/// Project page, shown in the About dialog.
pub const WEBSITE_URL: &str = "https://github.com/vanlueckn/WaylandShot";
/// Where to report bugs.
pub const ISSUES_URL: &str = "https://github.com/vanlueckn/WaylandShot/issues";
/// Donations (Ko-fi), linked from the main menu and the About dialog.
pub const DONATE_URL: &str = "https://ko-fi.com/U7U1HZV2R";
pub const APP_ID: &str = "io.github.vanlueckn.WaylandShot";

/// Directory holding all configuration files. Can be overridden with `WAYLANDSHOT_CONFIG_DIR`
/// (useful for portable setups and tests).
pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("WAYLANDSHOT_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("waylandshot")
}

pub fn config_file(name: &str) -> PathBuf {
    config_dir().join(name)
}

pub fn default_screenshots_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_NAME)
}

/// Load a JSON file; returns `T::default()` when the file does not exist.
/// A corrupt file is backed up (`.bak`) and defaults are used instead, so a bad edit
/// never prevents the app from starting.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                log::error!("Failed to parse {}: {e}; using defaults", path.display());
                let _ = std::fs::copy(path, path.with_extension("json.bak"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

/// Atomically write JSON (write to temp file, then rename).
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    write_private_atomic(path, text.as_bytes())
}

/// Atomically replace `path` with `data`: written to `<path>.tmp` with mode 0600 from the
/// start (uploader configs contain secrets; everything is kept user-only), synced, renamed.
pub fn write_private_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        // A stale temp file from a crash keeps its old mode: tighten it as well.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(data)?;
        f.sync_all()
    };
    write().with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// All configuration loaded together.
#[derive(Debug, Clone, Default)]
pub struct Config {
    pub app: ApplicationConfig,
    pub hotkeys: HotkeysConfig,
    pub uploaders: UploadersConfig,
}

impl Config {
    pub fn load() -> Self {
        let mut hotkeys: HotkeysConfig = load_json(&config_file("hotkeys.json"));
        if hotkeys.hotkeys.is_empty() && !config_file("hotkeys.json").exists() {
            hotkeys = HotkeysConfig::with_defaults();
        }
        Self {
            app: load_json(&config_file("settings.json")),
            hotkeys,
            uploaders: load_json(&config_file("uploaders.json")),
        }
    }

    pub fn save(&self) -> Result<()> {
        save_json(&config_file("settings.json"), &self.app)?;
        save_json(&config_file("hotkeys.json"), &self.hotkeys)?;
        save_json(&config_file("uploaders.json"), &self.uploaders)?;
        Ok(())
    }

    pub fn save_uploaders(&self) -> Result<()> {
        save_json(&config_file("uploaders.json"), &self.uploaders)
    }

    /// Effective task settings for a workflow: the workflow's own settings when it does not
    /// use the defaults, otherwise the application default task settings.
    pub fn task_settings_for(&self, hotkey: Option<&HotkeySetting>) -> TaskSettings {
        match hotkey {
            Some(h) if !h.use_default_settings => h.task.clone(),
            _ => self.app.default_task.clone(),
        }
    }
}

/// Icon name for windows, tray and notifications: the bundled app icon when it is installed
/// in a hicolor theme, otherwise a generic screenshot icon from the current theme.
pub fn app_icon_name() -> &'static str {
    static NAME: once_cell::sync::Lazy<&'static str> = once_cell::sync::Lazy::new(|| {
        let mut dirs: Vec<PathBuf> = dirs::data_dir().into_iter().collect();
        let sys =
            std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        dirs.extend(std::env::split_paths(&sys));
        let installed = dirs.iter().any(|d| {
            d.join("icons/hicolor/scalable/apps")
                .join(format!("{APP_ID}.svg"))
                .exists()
        });
        if installed {
            APP_ID
        } else {
            "applets-screenshooter"
        }
    });
    *NAME
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_atomic_write_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ws-cfg-test-{}", std::process::id()));
        let p = dir.join("x.json");
        // A stale world-readable temp file must not leak its mode into the result.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.json.tmp"), "old").unwrap();
        std::fs::set_permissions(
            dir.join("x.json.tmp"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        save_json(&p, &vec![1, 2]).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        let back: Vec<i32> = load_json(&p);
        let tmp_left = dir.join("x.json.tmp").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(back, vec![1, 2]);
        assert!(!tmp_left);
    }
}
