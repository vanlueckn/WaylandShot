//! Visual check for the tools: `cargo run --example tools_b -- <effects|pin|viewer|combiner|splitter|thumbs|video|vthumbs>`

#[path = "../src/tools/mod.rs"]
#[allow(dead_code, unused_imports)]
mod tools;

use adw::prelude::*;
use image::{Rgba, RgbaImage};

fn sample() -> RgbaImage {
    let mut img = RgbaImage::from_fn(640, 400, |x, y| {
        Rgba([(x * 255 / 640) as u8, (y * 255 / 400) as u8, 180, 255])
    });
    if let Some(t) = tools::effects::render_text(
        "WaylandShot",
        "Sans Bold",
        56.0,
        [255, 255, 255, 255],
        [0, 0, 0, 90],
        12,
        10,
    ) {
        tools::effects::blend_over(&mut img, &t, 120, 150, 1.0);
    }
    img
}

fn main() {
    let which = std::env::args().nth(1).unwrap_or_else(|| "effects".into());
    let app = adw::Application::builder()
        .application_id("io.github.vanlueckn.WaylandShot.ToolsB")
        .build();
    app.connect_activate(move |app| {
        tools::host::install(tools::host::Host {
            pick_color: Box::new(|cb| cb(None)),
            capture_region: Box::new(|cb| cb(None)),
            upload_file: Box::new(|p| println!("upload {p:?}")),
            upload_text: Box::new(|t| println!("upload text {t}")),
            process_image: Box::new(|i| println!("process {}x{}", i.width(), i.height())),
            notify: Box::new(|t, b| println!("notify: {t}: {b}")),
        });
        let dir = std::env::temp_dir().join("ws-tools-b");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.png");
        sample().save(&a).unwrap();
        let b = dir.join("b.png");
        image::imageops::rotate90(&sample()).save(&b).unwrap();
        match which.as_str() {
            "effects" => {
                use tools::effects::*;
                let all = Effect::all_defaults();
                let pick =
                    |n: &str| EffectItem::new(all.iter().find(|e| e.name() == n).unwrap().clone());
                let preset = EffectsPreset {
                    name: "Demo".into(),
                    effects: vec![pick("Watermark text"), pick("Beautify")],
                };
                open_effects_window(app, sample(), preset, |r| {
                    println!(
                        "done: {:?}",
                        r.map(|(i, p)| (i.dimensions(), p.effects.len()))
                    )
                });
            }
            "pin" => {
                tools::pin::pin_image(app, sample());
                tools::pin::pin_image(app, image::imageops::thumbnail(&sample(), 320, 200));
            }
            "viewer" => tools::image_viewer::open_image_viewer(
                app,
                a,
                Some(Box::new(|p| println!("edit {p:?}"))),
            ),
            "combiner" => tools::combiner::open_combiner(app, vec![a, b]),
            "splitter" => tools::splitter::open_splitter(app, Some(a)),
            "thumbs" => tools::thumbnailer::open_thumbnailer(app, vec![a, b]),
            "video" => tools::video::open_video_converter(app, None),
            "vthumbs" => tools::video::open_video_thumbnailer(app, None),
            _ => eprintln!("unknown tool"),
        }
        // WS_SNAP=<dir>: render every window offscreen to PNG after a moment, then quit
        // (avoids screenshotting the rest of the desktop).
        if let Ok(snap) = std::env::var("WS_SNAP") {
            let app = app.clone();
            gtk::glib::timeout_add_local_once(
                std::time::Duration::from_millis(
                    std::env::var("WS_SNAP_DELAY")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(2500),
                ),
                move || {
                    for (i, w) in app.windows().iter().enumerate() {
                        let paintable = gtk::WidgetPaintable::new(Some(w));
                        let (pw, ph) = (w.width().max(1), w.height().max(1));
                        let snapshot = gtk::Snapshot::new();
                        paintable.snapshot(&snapshot, pw as f64, ph as f64);
                        if let (Some(node), Some(native)) = (snapshot.to_node(), w.native())
                            && let Some(r) = native.renderer()
                        {
                            let tex = r.render_texture(&node, None);
                            let _ = tex.save_to_png(format!("{snap}/{i}.png"));
                        }
                    }
                    app.quit();
                },
            );
        }
    });
    app.run_with_args::<&str>(&[]);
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
