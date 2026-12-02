//! Workflows / hotkeys (ShareX "Hotkey settings"). On Wayland, global key grabs are not
//! available to normal clients, so hotkeys are registered through the
//! `org.freedesktop.portal.GlobalShortcuts` portal (KDE, Hyprland, GNOME) and can also be bound
//! in the compositor config to `waylandshot <job>` (see `waylandshot hotkeys --print-config`).

use super::task::TaskSettings;
use serde::{Deserialize, Serialize};

macro_rules! jobs {
    ($($variant:ident = $id:literal, $cat:literal, $label:literal;)*) => {
        /// Everything a workflow can do (ShareX `HotkeyType`).
        #[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
        pub enum Job { $($variant),* }
        impl Job {
            pub const ALL: &'static [Job] = &[$(Job::$variant),*];
            /// Stable CLI / config identifier (kebab-case).
            pub fn id(self) -> &'static str { match self { $(Job::$variant => $id),* } }
            pub fn category(self) -> &'static str { match self { $(Job::$variant => $cat),* } }
            pub fn label(self) -> &'static str { match self { $(Job::$variant => $label),* } }
            pub fn from_id(s: &str) -> Option<Job> {
                let s = s.trim().to_ascii_lowercase().replace('_', "-");
                match s.as_str() { $($id => Some(Job::$variant),)* _ => None }
            }
        }
    };
}

jobs! {
    // Upload
    FileUpload = "file-upload", "Upload", "Upload file";
    FolderUpload = "folder-upload", "Upload", "Upload folder";
    ClipboardUpload = "clipboard-upload", "Upload", "Upload from clipboard";
    ClipboardUploadWithContentViewer = "clipboard-upload-viewer", "Upload", "Upload from clipboard with content viewer";
    UploadText = "upload-text", "Upload", "Upload text";
    UploadUrl = "upload-url", "Upload", "Upload from URL";
    DragDropUpload = "drag-drop-upload", "Upload", "Drag and drop upload";
    ShortenUrl = "shorten-url", "Upload", "Shorten URL";
    StopUploads = "stop-uploads", "Upload", "Stop all active uploads";
    // Screen capture
    PrintScreen = "fullscreen", "Screen capture", "Capture entire screen";
    ActiveWindow = "active-window", "Screen capture", "Capture active window";
    ActiveMonitor = "active-monitor", "Screen capture", "Capture active monitor";
    CustomWindow = "window", "Screen capture", "Capture window (pick)";
    CustomMonitor = "monitor", "Screen capture", "Capture monitor (pick)";
    RectangleRegion = "region", "Screen capture", "Capture region";
    RectangleLight = "region-light", "Screen capture", "Capture region (light)";
    RectangleTransparent = "region-transparent", "Screen capture", "Capture region (transparent)";
    LastRegion = "last-region", "Screen capture", "Capture last region";
    ScrollingCapture = "scrolling-capture", "Screen capture", "Scrolling capture";
    AutoCapture = "auto-capture", "Screen capture", "Auto capture";
    StartAutoCapture = "start-auto-capture", "Screen capture", "Start/stop auto capture using last region";
    // Screen record
    ScreenRecorder = "record", "Screen record", "Screen recording";
    ScreenRecorderActiveWindow = "record-active-window", "Screen record", "Screen recording (active window)";
    ScreenRecorderFullscreen = "record-fullscreen", "Screen record", "Screen recording (active monitor)";
    ScreenRecorderGif = "record-gif", "Screen record", "Screen recording (GIF)";
    ScreenRecorderGifActiveWindow = "record-gif-active-window", "Screen record", "Screen recording (GIF, active window)";
    StopScreenRecording = "stop-recording", "Screen record", "Stop screen recording";
    AbortScreenRecording = "abort-recording", "Screen record", "Abort screen recording";
    // Tools
    ColorPicker = "color-picker", "Tools", "Color picker";
    ScreenColorPicker = "screen-color-picker", "Tools", "Screen color picker";
    ImageEditor = "image-editor", "Tools", "Image editor";
    ImageEffects = "image-effects", "Tools", "Image effects";
    ImageViewer = "image-viewer", "Tools", "Image viewer";
    ImageCombiner = "image-combiner", "Tools", "Image combiner";
    ImageSplitter = "image-splitter", "Tools", "Image splitter";
    ImageThumbnailer = "image-thumbnailer", "Tools", "Image thumbnailer";
    VideoConverter = "video-converter", "Tools", "Video converter";
    VideoThumbnailer = "video-thumbnailer", "Tools", "Video thumbnailer";
    Ruler = "ruler", "Tools", "Ruler";
    PinToScreen = "pin-to-screen", "Tools", "Pin to screen";
    PinToScreenFromScreen = "pin-region", "Tools", "Pin to screen (from screen)";
    Ocr = "ocr", "Tools", "OCR (text capture)";
    QrCode = "qr-code", "Tools", "QR code";
    QrCodeDecodeFromScreen = "qr-scan", "Tools", "QR code (scan screen)";
    HashCheck = "hash-check", "Tools", "Hash checker";
    IndexFolder = "index-folder", "Tools", "Directory indexer";
    ClipboardViewer = "clipboard-viewer", "Tools", "Clipboard viewer";
    MonitorTest = "monitor-test", "Tools", "Monitor test";
    // Other
    OpenMainWindow = "main-window", "Other", "Open main window";
    OpenScreenshotsFolder = "screenshots-folder", "Other", "Open screenshots folder";
    OpenHistory = "history", "Other", "Open history window";
    OpenImageHistory = "image-history", "Other", "Open image history window";
    ToggleHotkeys = "toggle-hotkeys", "Other", "Disable/enable hotkeys";
    Exit = "exit", "Other", "Exit WaylandShot";
}

impl Job {
    pub fn is_capture(self) -> bool {
        self.category() == "Screen capture"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HotkeySetting {
    pub job: Job,
    pub description: String,
    /// Preferred trigger in XDG shortcut syntax, e.g. "Print", "SHIFT+Print", "CTRL+SHIFT+4".
    pub trigger: String,
    pub enabled: bool,
    pub use_default_settings: bool,
    pub task: TaskSettings,
}

impl Default for HotkeySetting {
    fn default() -> Self {
        Self {
            job: Job::RectangleRegion,
            description: String::new(),
            trigger: String::new(),
            enabled: true,
            use_default_settings: true,
            task: TaskSettings::default(),
        }
    }
}

impl HotkeySetting {
    pub fn new(job: Job, trigger: &str) -> Self {
        Self {
            job,
            trigger: trigger.into(),
            ..Default::default()
        }
    }
    pub fn display_name(&self) -> String {
        if self.description.is_empty() {
            self.job.label().to_string()
        } else {
            self.description.clone()
        }
    }
    /// Identifier used for the portal shortcut and `waylandshot workflow <n>`.
    pub fn shortcut_id(&self, index: usize) -> String {
        format!("workflow-{index}-{}", self.job.id())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HotkeysConfig {
    pub hotkeys: Vec<HotkeySetting>,
    pub disabled: bool,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            hotkeys: Vec::new(),
            disabled: false,
        }
    }
}

impl HotkeysConfig {
    /// ShareX's default hotkey set.
    pub fn with_defaults() -> Self {
        Self {
            hotkeys: vec![
                HotkeySetting::new(Job::RectangleRegion, "CTRL+Print"),
                HotkeySetting::new(Job::PrintScreen, "Print"),
                HotkeySetting::new(Job::ActiveWindow, "ALT+Print"),
                HotkeySetting::new(Job::ScreenRecorder, "SHIFT+Print"),
                HotkeySetting::new(Job::ScreenRecorderGif, "CTRL+SHIFT+Print"),
            ],
            disabled: false,
        }
    }
}
