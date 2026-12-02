//! Task settings – the ShareX "Task settings" / "After capture" / "After upload" /
//! "Destinations" model. Every workflow (hotkey) can override these.

use serde::{Deserialize, Serialize};

macro_rules! flags {
    ($(#[$m:meta])* $name:ident { $($field:ident : $label:literal = $def:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
        #[serde(default)]
        pub struct $name { $(pub $field: bool),* }
        impl Default for $name { fn default() -> Self { Self { $($field: $def),* } } }
        impl $name {
            /// (field id, human label) pairs, in menu order.
            pub const LABELS: &'static [(&'static str, &'static str)] = &[$((stringify!($field), $label)),*];
            pub fn get(&self, id: &str) -> bool { match id { $(stringify!($field) => self.$field,)* _ => false } }
            pub fn set(&mut self, id: &str, v: bool) { match id { $(stringify!($field) => self.$field = v,)* _ => {} } }
        }
    };
}

flags!(
    /// What happens after a capture (ShareX "After capture tasks").
    AfterCaptureTasks {
        show_quick_task_menu: "Show quick task menu" = false,
        show_after_capture_window: "Show \"After capture\" window" = false,
        add_image_effects: "Add image effects / watermark" = false,
        annotate_image: "Open in image editor" = false,
        copy_image_to_clipboard: "Copy image to clipboard" = true,
        pin_to_screen: "Pin to screen" = false,
        print_image: "Print image" = false,
        save_image_to_file: "Save image to file" = true,
        save_image_to_file_with_dialog: "Save image to file as..." = false,
        save_thumbnail_to_file: "Save thumbnail image to file" = false,
        perform_actions: "Perform actions" = false,
        copy_file_to_clipboard: "Copy file to clipboard" = false,
        copy_file_path_to_clipboard: "Copy file path to clipboard" = false,
        show_in_file_manager: "Show file in file manager" = false,
        scan_qr_code: "Scan QR code" = false,
        do_ocr: "Recognize text (OCR)" = false,
        show_before_upload_window: "Show \"Before upload\" window" = false,
        upload_image_to_host: "Upload image to host" = false,
        delete_file: "Delete file locally" = false,
    }
);

flags!(
    /// What happens after an upload (ShareX "After upload tasks").
    AfterUploadTasks {
        show_after_upload_window: "Show \"After upload\" window" = false,
        use_url_shortener: "Shorten URL" = false,
        share_url: "Share URL" = false,
        copy_url_to_clipboard: "Copy URL to clipboard" = true,
        open_url: "Open URL" = false,
        show_qr_code: "Show QR code window" = false,
    }
);

/// Upload destinations, referenced by service id (see `upload::registry`).
/// Custom uploaders are referenced as `custom:<name>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Destinations {
    /// Image uploader id, or "file" to use the file uploader.
    pub image: String,
    /// Text uploader id, or "file" to use the file uploader.
    pub text: String,
    pub file: String,
    pub url_shortener: String,
    pub url_sharing: String,
}

impl Default for Destinations {
    fn default() -> Self {
        Self {
            image: "imgur".into(),
            text: "pastebin".into(),
            file: "catbox".into(),
            url_shortener: "isgd".into(),
            url_sharing: "email".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Bmp,
    Gif,
    Tiff,
}

impl ImageFormat {
    pub const ALL: &'static [ImageFormat] = &[
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::Webp,
        ImageFormat::Bmp,
        ImageFormat::Gif,
        ImageFormat::Tiff,
    ];
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
            Self::Gif => "gif",
            Self::Tiff => "tiff",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Bmp => "image/bmp",
            Self::Gif => "image/gif",
            Self::Tiff => "image/tiff",
        }
    }
    pub fn from_extension(ext: &str) -> Option<Self> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "png" => Self::Png,
            "jpg" | "jpeg" => Self::Jpeg,
            "webp" => Self::Webp,
            "bmp" => Self::Bmp,
            "gif" => Self::Gif,
            "tif" | "tiff" => Self::Tiff,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ImageSettings {
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    /// If the PNG is larger than this many KiB, use `format2` instead (0 = disabled).
    pub image_size_limit_kb: u32,
    pub format2: ImageFormat,
    pub thumbnail_width: u32,
    pub thumbnail_height: u32,
    pub thumbnail_name_suffix: String,
    /// Image effects preset applied when "Add image effects" is enabled.
    pub effects: crate::tools::effects::EffectsPreset,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            format: ImageFormat::Png,
            jpeg_quality: 90,
            image_size_limit_kb: 0,
            format2: ImageFormat::Jpeg,
            thumbnail_width: 200,
            thumbnail_height: 0,
            thumbnail_name_suffix: "-thumbnail".into(),
            effects: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CaptureSettings {
    pub show_cursor: bool,
    /// Delay before capturing (seconds).
    pub delay_secs: f64,
    pub play_sound: bool,
    /// Freeze the screen while selecting a region (otherwise a transparent overlay is used).
    pub freeze_screen: bool,
    pub region_show_magnifier: bool,
    pub region_magnifier_zoom: u32,
    pub region_show_info: bool,
    pub region_show_crosshair: bool,
    pub region_detect_windows: bool,
    /// Dim colour of the overlay outside the selection, RGBA.
    pub region_shade_alpha: f64,
    pub auto_capture_interval_secs: f64,
    pub auto_capture_repeat: bool,
    pub scrolling_max_frames: u32,
    pub scrolling_delay_ms: u64,
    pub ocr_language: String,
    pub ocr_auto_copy: bool,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            show_cursor: false,
            delay_secs: 0.0,
            play_sound: true,
            freeze_screen: true,
            region_show_magnifier: true,
            region_magnifier_zoom: 8,
            region_show_info: true,
            region_show_crosshair: true,
            region_detect_windows: true,
            region_shade_alpha: 0.45,
            auto_capture_interval_secs: 60.0,
            auto_capture_repeat: true,
            scrolling_max_frames: 30,
            scrolling_delay_ms: 400,
            ocr_language: "eng".into(),
            ocr_auto_copy: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RecorderBackend {
    #[default]
    Auto,
    WfRecorder,
    WlScreenrec,
    GpuScreenRecorder,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecordingSettings {
    pub backend: RecorderBackend,
    pub fps: u32,
    pub record_audio: bool,
    /// Container/extension for videos.
    pub video_extension: String,
    pub codec: String,
    pub gif_fps: u32,
    /// Max GIF width (0 = keep).
    pub gif_width: u32,
    pub show_cursor: bool,
    /// Countdown (seconds) shown before recording starts.
    pub start_delay_secs: u32,
    /// Stop automatically after this many seconds (0 = unlimited).
    pub max_duration_secs: u32,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        Self {
            backend: RecorderBackend::Auto,
            fps: 30,
            record_audio: false,
            video_extension: "mp4".into(),
            codec: "libx264".into(),
            gif_fps: 15,
            gif_width: 960,
            show_cursor: true,
            start_delay_secs: 0,
            max_duration_secs: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UploadSettings {
    /// Name pattern for uploaded/saved files (ShareX syntax: %y, %mo, %d, %ra{10}, ...).
    pub name_pattern: String,
    /// Name pattern used when an active window was captured.
    pub name_pattern_window: String,
    pub file_upload_use_name_pattern: bool,
    pub replace_problematic_characters: bool,
    /// Upload clipboard text as URL shortening when it is a URL.
    pub clipboard_url_shorten: bool,
    pub clipboard_upload_auto_index_folder: bool,
    /// Text format used when copying the result to the clipboard.
    /// $url, $shorturl, $thumbnailurl, $deletionurl, $filename, $filepath, $folderpath.
    pub clipboard_format: String,
    pub url_regex_replace: bool,
    pub url_regex_pattern: String,
    pub url_regex_replacement: String,
}

impl Default for UploadSettings {
    fn default() -> Self {
        Self {
            name_pattern: "%pn_%y-%mo-%d_%h-%mi-%s".into(),
            name_pattern_window: "%t_%y-%mo-%d_%h-%mi-%s".into(),
            file_upload_use_name_pattern: false,
            replace_problematic_characters: true,
            clipboard_url_shorten: true,
            clipboard_upload_auto_index_folder: false,
            clipboard_format: "$result".into(),
            url_regex_replace: false,
            url_regex_pattern: String::new(),
            url_regex_replacement: String::new(),
        }
    }
}

/// One "action" (ShareX: Actions – run an external program on the file).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ExternalAction {
    pub name: String,
    pub enabled: bool,
    pub command: String,
    /// Arguments; `$input` is replaced with the file path, `$output` with the output path.
    pub args: String,
    pub output_extension: String,
    pub hidden: bool,
    pub delete_input: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TaskSettings {
    pub after_capture: AfterCaptureTasks,
    pub after_upload: AfterUploadTasks,
    pub destinations: Destinations,
    pub image: ImageSettings,
    pub capture: CaptureSettings,
    pub recording: RecordingSettings,
    pub upload: UploadSettings,
    pub actions: Vec<ExternalAction>,
    /// Override output folder (empty = application screenshots folder).
    pub screenshots_folder: String,
    pub show_notification: bool,
    pub notification_click_opens_url: bool,
}

impl Default for TaskSettings {
    fn default() -> Self {
        Self {
            after_capture: Default::default(),
            after_upload: Default::default(),
            destinations: Default::default(),
            image: Default::default(),
            capture: Default::default(),
            recording: Default::default(),
            upload: Default::default(),
            actions: vec![ExternalAction {
                name: "Optimize PNG (oxipng)".into(),
                enabled: false,
                command: "oxipng".into(),
                args: "-o 2 $input".into(),
                ..Default::default()
            }],
            screenshots_folder: String::new(),
            show_notification: true,
            notification_click_opens_url: true,
        }
    }
}
