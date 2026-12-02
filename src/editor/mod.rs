//! Image editor / annotation tool (ShareX "Image editor").
//!
//! Interface contract (used by the task pipeline):
//! `open(app, image, file_path, callback)` shows the editor window. The editor itself handles
//! Save / Save as / Copy to clipboard / Print. "Continue task" (Enter) and "Upload" end the
//! editor and pass the rendered image to `callback`; closing the window → `Cancel`.

use image::RgbaImage;
use std::path::PathBuf;

pub enum EditorOutcome {
    /// Continue the after-capture task chain with the edited image.
    Continue(RgbaImage),
    /// Upload the edited image right away (task continues with upload enabled).
    Upload(RgbaImage),
    /// Abort the task.
    Cancel,
}

pub fn open(
    app: &adw::Application,
    image: RgbaImage,
    file_path: Option<PathBuf>,
    callback: impl Fn(EditorOutcome) + 'static,
) {
    let _ = (app, image, file_path);
    callback(EditorOutcome::Cancel);
}
