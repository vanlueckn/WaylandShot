//! Visual check for the tools-a windows: `cargo run --example tools_a -- <tool>`
//! tools: color, qr, hash, ocr, indexer, clipboard, monitor, ruler
#![allow(dead_code)]

#[path = "../src/tools/mod.rs"]
mod tools;

use adw::prelude::*;
use gtk::glib;

fn main() -> glib::ExitCode {
    let tool = std::env::args().nth(1).unwrap_or_else(|| "color".into());
    let app = adw::Application::builder()
        .application_id("io.github.vanlueckn.WaylandShot.ToolsA")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        tools::host::install(tools::host::Host {
            pick_color: Box::new(|cb| {
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    cb(Some([30, 144, 255, 255]))
                });
            }),
            capture_region: Box::new(|cb| {
                cb(tools::qr::encode_png("https://example.com/captured").ok())
            }),
            upload_file: Box::new(|p| println!("upload_file {}", p.display())),
            upload_text: Box::new(|t| println!("upload_text {} bytes", t.len())),
            process_image: Box::new(|i| println!("process_image {}x{}", i.width(), i.height())),
            notify: Box::new(|t, b| println!("notify {t}: {b}")),
        });
        let here = std::env::current_dir().unwrap();
        match tool.as_str() {
            "color" => tools::color::open_color_picker(app, Some([200, 60, 120, 200])),
            "qr" => tools::qr::open_qr_window(app, Some("https://github.com".into())),
            "hash" => tools::hash::open_hash_checker(app, Some(here.join("Cargo.toml"))),
            "ocr" => {
                let img = image::open(std::env::args().nth(2).expect("image path"))
                    .expect("image")
                    .to_rgba8();
                tools::ocr::open_ocr_window(app, img, "eng".into())
            }
            "indexer" => tools::indexer::open_indexer(app, Some(here.join("src"))),
            "clipboard" => tools::clipboard_viewer::open_clipboard_viewer(app),
            "monitor" => tools::monitor_test::open_monitor_test(app),
            "ruler" => tools::ruler::open_ruler(app, None),
            other => eprintln!("unknown tool {other}"),
        }
    });
    app.run_with_args(&["tools_a"])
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
