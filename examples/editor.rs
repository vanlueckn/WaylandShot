//! Try the image editor on its own:
//!
//! ```sh
//! cargo run --example editor -- path/to/image.png
//! cargo run --example editor -- --demo [image.png]   # pre-populated with every shape kind
//! cargo run --example editor -- --selftest            # scripted interaction test
//! ```

#[path = "../src/editor/mod.rs"]
mod editor;

use std::path::PathBuf;

use adw::prelude::*;
use image::{Rgba, RgbaImage};

fn test_image() -> RgbaImage {
    let (w, h) = (1200u32, 800u32);
    let mut img = RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let check = (x / 40 + y / 40) % 2 == 0;
        let base = if check { 235 } else { 200 };
        *p = Rgba([
            base,
            (base as u32 * (w - x) / w) as u8,
            (base as u32 * y / h).min(215) as u8 + 40,
            255,
        ]);
    }
    img
}

fn main() {
    env_logger::init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    let selftest = args.iter().any(|a| a == "--selftest");
    args.retain(|a| a != "--demo" && a != "--selftest");
    let path = args.first().map(PathBuf::from);

    let app = adw::Application::builder()
        .application_id("io.github.vanlueckn.WaylandShot.EditorDemo")
        .build();
    app.connect_activate(move |app| {
        let image = match &path {
            Some(p) => match image::open(p) {
                Ok(i) => i.to_rgba8(),
                Err(e) => {
                    eprintln!("could not open {}: {e}", p.display());
                    test_image()
                }
            },
            None => test_image(),
        };
        let cb = |outcome: editor::EditorOutcome| match outcome {
            editor::EditorOutcome::Continue(img) => {
                println!("Continue: {}×{}", img.width(), img.height())
            }
            editor::EditorOutcome::Upload(img) => {
                println!("Upload: {}×{}", img.width(), img.height())
            }
            editor::EditorOutcome::Cancel => println!("Cancel"),
        };
        if selftest {
            let ok = editor::run_selftest(app, image);
            if std::env::var("EDITOR_SNAPSHOT").is_err() {
                std::process::exit(if ok { 0 } else { 1 });
            }
        } else if demo {
            editor::open_demo(app, image, path.clone(), cb);
        } else {
            editor::open(app, image, path.clone(), cb);
        }
        // Debug aid: `EDITOR_SNAPSHOT=/tmp/shot.png` renders the window to a PNG and quits.
        if let Ok(out) = std::env::var("EDITOR_SNAPSHOT") {
            let app = app.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
                if let Some(win) = app
                    .active_window()
                    .or_else(|| app.windows().into_iter().next())
                {
                    snapshot(&win, &out);
                }
                app.quit();
            });
        }
    });
    app.run_with_args(&[] as &[&str]);
}

fn snapshot(win: &gtk::Window, out: &str) {
    let (w, h) = (win.width() as f64, win.height() as f64);
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snap = gtk::Snapshot::new();
    paintable.snapshot(&snap, w, h);
    let Some(node) = snap.to_node() else {
        eprintln!("snapshot: empty render node");
        return;
    };
    let Some(renderer) = win.renderer() else {
        return;
    };
    let tex = renderer.render_texture(&node, None);
    match tex.save_to_png(out) {
        Ok(()) => println!("snapshot saved to {out}"),
        Err(e) => eprintln!("snapshot failed: {e}"),
    }
}

/// Stand-in for the app's config module (the example compiles a subset of the crate).
mod config {
    pub fn config_file(name: &str) -> std::path::PathBuf {
        std::env::var_os("WAYLANDSHOT_CONFIG_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| dirs::config_dir().map(|d| d.join("waylandshot")))
            .unwrap_or_default()
            .join(name)
    }
}
