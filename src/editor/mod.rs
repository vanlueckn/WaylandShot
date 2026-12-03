//! Image editor / annotation tool (ShareX "Image editor").
//!
//! Interface contract (used by the task pipeline):
//! `open(app, image, file_path, callback)` shows the editor window. The editor itself handles
//! Save / Save as / Copy to clipboard / Print. "Continue task" (Enter) and "Upload" end the
//! editor and pass the rendered image to `callback`; closing the window → `Cancel`.
#![allow(dead_code)]

mod history;
mod io;
mod render;
mod shapes;
mod sidebar;
mod tools;
mod window;

use adw::prelude::*;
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
    let editor = window::Editor::new(app, image, file_path, Box::new(callback));
    editor.window.present();
}

/// Open the editor pre-populated with one shape of every kind (used by `examples/editor.rs`).
#[doc(hidden)]
pub fn open_demo(
    app: &adw::Application,
    image: RgbaImage,
    file_path: Option<PathBuf>,
    callback: impl Fn(EditorOutcome) + 'static,
) {
    let (w, h) = (image.width() as f64, image.height() as f64);
    let editor = window::Editor::new(app, image, file_path, Box::new(callback));
    editor.add_shapes(shapes::demo_shapes(w, h));
    editor.window.present();
}

/// Open the editor, run the scripted interaction self test and print the results
/// (used by `examples/editor.rs --selftest`). Returns true if all checks passed.
#[doc(hidden)]
pub fn run_selftest(app: &adw::Application, image: RgbaImage) -> bool {
    let editor = window::Editor::new(app, image, None, Box::new(|_| {}));
    editor.window.present();
    let results = editor.selftest();
    let mut ok = true;
    for (name, passed) in &results {
        println!("[{}] {name}", if *passed { " ok " } else { "FAIL" });
        ok &= passed;
    }
    println!(
        "{} / {} checks passed",
        results.iter().filter(|r| r.1).count(),
        results.len()
    );
    ok
}
