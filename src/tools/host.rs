//! Hooks the tools use to reach the application (implemented by the app at startup).

use image::RgbaImage;
use std::cell::RefCell;
use std::path::PathBuf;

pub struct Host {
    /// Let the user pick a pixel colour from the screen (RGBA), `None` if cancelled.
    pub pick_color: Box<dyn Fn(Box<dyn FnOnce(Option<[u8; 4]>)>)>,
    /// Let the user select a screen region and return the captured image.
    pub capture_region: Box<dyn Fn(Box<dyn FnOnce(Option<RgbaImage>)>)>,
    /// Upload a file through the default task pipeline (destinations, after-upload tasks).
    pub upload_file: Box<dyn Fn(PathBuf)>,
    /// Upload text through the default text destination.
    pub upload_text: Box<dyn Fn(String)>,
    /// Upload/process an image through the default after-capture pipeline.
    pub process_image: Box<dyn Fn(RgbaImage)>,
    /// Show a desktop notification (title, body).
    pub notify: Box<dyn Fn(&str, &str)>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

pub fn install(host: Host) {
    HOST.with(|h| *h.borrow_mut() = Some(host));
}

/// Run `f` with the host (no-op if not installed, e.g. in tests).
pub fn with<R>(f: impl FnOnce(&Host) -> R) -> Option<R> {
    HOST.with(|h| h.borrow().as_ref().map(f))
}
