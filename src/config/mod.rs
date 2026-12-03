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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(value)?;
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Uploader configs contain secrets; keep everything user-only.
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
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
