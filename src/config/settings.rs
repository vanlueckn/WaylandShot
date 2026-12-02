//! Application settings (ShareX "Application settings").

use super::task::TaskSettings;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureBackend {
    /// Pick automatically: wlr-screencopy (grim) on wlroots compositors, the portal elsewhere.
    #[default]
    Auto,
    Grim,
    Portal,
    Spectacle,
    GnomeScreenshot,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TrayClickAction {
    #[default]
    RectangleRegion,
    OpenMainWindow,
    PrintScreen,
    Nothing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApplicationConfig {
    pub default_task: TaskSettings,
    /// Root folder for screenshots; sub folder pattern is appended.
    pub screenshots_folder: String,
    pub sub_folder_pattern: String,
    pub capture_backend: CaptureBackend,
    /// Text format the screen colour picker copies to the clipboard.
    pub screen_color_format: crate::tools::color::ColorFormat,
    pub show_tray: bool,
    pub tray_left_click: TrayClickAction,
    pub start_minimized: bool,
    /// Keep running in the background after the main window is closed.
    pub run_in_background: bool,
    pub register_portal_shortcuts: bool,
    pub history_save: bool,
    pub history_max_items: usize,
    pub recent_tasks_count: usize,
    pub show_upload_progress_notification: bool,
    pub auto_check_updates: bool,
    /// Proxy URL used for all HTTP requests (empty = system/no proxy).
    pub proxy: String,
    pub upload_timeout_secs: u64,
    pub retry_upload_count: u32,
    /// Use the secondary (backup) destination when the upload fails.
    pub use_secondary_uploaders: bool,
    pub secondary_image_uploaders: Vec<String>,
    pub secondary_text_uploaders: Vec<String>,
    pub secondary_file_uploaders: Vec<String>,
    pub dark_mode: Option<bool>,
    /// Main window task list view: true = thumbnails, false = list.
    pub thumbnail_view: bool,
    /// Last captured region (layout coordinates: x, y, w, h) for "Capture last region".
    pub last_region: Option<(i32, i32, i32, i32)>,
}

impl Default for ApplicationConfig {
    fn default() -> Self {
        Self {
            default_task: TaskSettings::default(),
            screenshots_folder: super::default_screenshots_dir()
                .to_string_lossy()
                .into_owned(),
            sub_folder_pattern: "%y-%mo".into(),
            capture_backend: CaptureBackend::Auto,
            screen_color_format: Default::default(),
            show_tray: true,
            tray_left_click: TrayClickAction::RectangleRegion,
            start_minimized: false,
            run_in_background: true,
            register_portal_shortcuts: true,
            history_save: true,
            history_max_items: 5000,
            recent_tasks_count: 50,
            show_upload_progress_notification: false,
            auto_check_updates: false,
            proxy: String::new(),
            upload_timeout_secs: 120,
            retry_upload_count: 1,
            use_secondary_uploaders: false,
            secondary_image_uploaders: vec!["catbox".into()],
            secondary_text_uploaders: vec!["catbox".into()],
            secondary_file_uploaders: vec!["catbox".into()],
            dark_mode: None,
            thumbnail_view: true,
            last_region: None,
        }
    }
}
