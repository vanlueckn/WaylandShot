//! Image splitter (ShareX "Image splitter"): cut an image into a grid of tiles.

#![allow(dead_code)]

use super::effects::{fit_for_surface, try_to_surface};
use adw::prelude::*;
use gtk::{gio, glib};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SplitOptions {
    pub rows: u32,
    pub columns: u32,
    /// When true, use `tile_width`/`tile_height` instead of rows/columns
    /// (the last row/column may be smaller).
    pub use_tile_size: bool,
    pub tile_width: u32,
    pub tile_height: u32,
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self {
            rows: 2,
            columns: 2,
            use_tile_size: false,
            tile_width: 512,
            tile_height: 512,
        }
    }
}

/// A tile rectangle with its grid position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub row: u32,
    pub col: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Split one axis of `len` px into `n` parts as evenly as possible.
fn even(len: u32, n: u32) -> Vec<(u32, u32)> {
    let n = n.clamp(1, len.max(1));
    (0..n)
        .map(|i| {
            let a = (len as u64 * i as u64 / n as u64) as u32;
            let b = (len as u64 * (i as u64 + 1) / n as u64) as u32;
            (a, b - a)
        })
        .collect()
}

/// Split one axis into fixed-size parts.
fn fixed(len: u32, size: u32) -> Vec<(u32, u32)> {
    let size = size.max(1);
    (0..len.div_ceil(size))
        .map(|i| (i * size, size.min(len - i * size)))
        .collect()
}

/// Tile rectangles in row-major order.
pub fn tiles(width: u32, height: u32, opts: &SplitOptions) -> Vec<Tile> {
    let (cols, rows) = if opts.use_tile_size {
        (
            fixed(width, opts.tile_width),
            fixed(height, opts.tile_height),
        )
    } else {
        (even(width, opts.columns), even(height, opts.rows))
    };
    let mut out = Vec::with_capacity(cols.len() * rows.len());
    for (r, &(y, h)) in rows.iter().enumerate() {
        for (c, &(x, w)) in cols.iter().enumerate() {
            out.push(Tile {
                row: r as u32,
                col: c as u32,
                x,
                y,
                w,
                h,
            });
        }
    }
    out
}

/// Split an image into tiles (row-major).
pub fn split(img: &RgbaImage, opts: &SplitOptions) -> Vec<RgbaImage> {
    tiles(img.width(), img.height(), opts)
        .into_iter()
        .map(|t| image::imageops::crop_imm(img, t.x, t.y, t.w, t.h).to_image())
        .collect()
}

/// Expand a name pattern: `{name}` source stem, `{index}` 1-based, `{row}`, `{col}` 1-based.
pub fn tile_name(pattern: &str, stem: &str, index: usize, t: &Tile) -> String {
    let mut s = pattern
        .replace("{name}", stem)
        .replace("{index}", &(index + 1).to_string())
        .replace("{row}", &(t.row + 1).to_string())
        .replace("{col}", &(t.col + 1).to_string());
    if Path::new(&s).extension().is_none() {
        s.push_str(".png");
    }
    s
}

/// Output path of every tile of `src` in `dir`. Fails when the pattern would write several
/// tiles to the same file, leave `dir` (path separators, `..`) or overwrite `src`.
pub fn tile_paths(
    src: &Path,
    dir: &Path,
    pattern: &str,
    ts: &[Tile],
) -> anyhow::Result<Vec<PathBuf>> {
    let stem = src
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let src_real = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    let dir_real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(ts.len());
    for (i, t) in ts.iter().enumerate() {
        let name = tile_name(pattern, &stem, i, t);
        if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
            anyhow::bail!("Name pattern must be a plain file name (no folders or “..”): {name}");
        }
        if !seen.insert(name.clone()) {
            anyhow::bail!(
                "Name pattern gives several tiles the same name ({name}); \
                 use {{index}} or {{row}} and {{col}}"
            );
        }
        if dir_real.join(&name) == src_real {
            anyhow::bail!("Tile {name} would overwrite the source image");
        }
        out.push(dir.join(name));
    }
    Ok(out)
}

/// Split `src` and write the tiles to `dir`. Returns written paths.
pub fn split_to_files(
    src: &Path,
    dir: &Path,
    pattern: &str,
    opts: &SplitOptions,
) -> anyhow::Result<Vec<PathBuf>> {
    let img = image::open(src)?.to_rgba8();
    split_image_to_files(&img, src, dir, pattern, opts)
}

/// Split the already decoded `img` (loaded from `src`) and write the tiles to `dir`.
pub fn split_image_to_files(
    img: &RgbaImage,
    src: &Path,
    dir: &Path,
    pattern: &str,
    opts: &SplitOptions,
) -> anyhow::Result<Vec<PathBuf>> {
    let ts = tiles(img.width(), img.height(), opts);
    let paths = tile_paths(src, dir, pattern, &ts)?;
    std::fs::create_dir_all(dir)?;
    for (t, p) in ts.iter().zip(&paths) {
        let tile = image::imageops::crop_imm(img, t.x, t.y, t.w, t.h).to_image();
        super::thumbnailer::save_image(&tile, p, 95)?;
    }
    Ok(paths)
}

struct Ui {
    /// Weak: the window keeps the state alive, not the other way round.
    window: glib::WeakRef<adw::ApplicationWindow>,
    file: RefCell<Option<PathBuf>>,
    img: RefCell<Option<Arc<RgbaImage>>>,
    surface: RefCell<Option<gtk::cairo::ImageSurface>>,
    /// Surface pixels per image pixel (< 1 for images above cairo's size limit).
    surface_scale: Cell<f64>,
    /// Bumped per load; results of older loads are dropped.
    generation: Cell<u64>,
    busy: Cell<bool>,
    opts: RefCell<SplitOptions>,
    area: gtk::DrawingArea,
    status: gtk::Label,
    outdir: adw::EntryRow,
    title: adw::WindowTitle,
    /// "empty" until an image is loaded, then "image".
    preview: gtk::Stack,
    run: gtk::Button,
}

/// Open the splitter window.
pub fn open_splitter(app: &impl IsA<gtk::Application>, file: Option<PathBuf>) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Image splitter")
        .default_width(980)
        .default_height(640)
        .build();
    let title = adw::WindowTitle::new("Image splitter", "");
    let ui = Rc::new(Ui {
        window: window.downgrade(),
        file: RefCell::new(None),
        img: RefCell::new(None),
        surface: RefCell::new(None),
        surface_scale: Cell::new(1.0),
        generation: Cell::new(0),
        busy: Cell::new(false),
        opts: RefCell::new(SplitOptions::default()),
        area: gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .build(),
        status: gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
        outdir: adw::EntryRow::builder().title("Output folder").build(),
        title: title.clone(),
        preview: gtk::Stack::new(),
        run: gtk::Button::builder()
            .label("Split")
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build(),
    });

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    let open = gtk::Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text("Open image")
        .build();
    let run = ui.run.clone();
    header.pack_start(&open);
    header.pack_end(&run);

    let mode = adw::ComboRow::builder()
        .title("Mode")
        .model(&gtk::StringList::new(&["Rows × columns", "Tile size"]))
        .build();
    let spin = |title: &str, v: f64| {
        let s = adw::SpinRow::with_range(1.0, 100000.0, 1.0);
        s.set_title(title);
        s.set_value(v);
        s
    };
    let rows = spin("Rows", 2.0);
    let cols = spin("Columns", 2.0);
    let tw = spin("Tile width", 512.0);
    let th = spin("Tile height", 512.0);
    tw.set_visible(false);
    th.set_visible(false);
    let pattern = adw::EntryRow::builder()
        .title("Name pattern ({name} {index} {row} {col})")
        .text("{name}_{row}_{col}.png")
        .build();
    let browse = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    ui.outdir.add_suffix(&browse);
    let group = adw::PreferencesGroup::new();
    for r in [
        mode.upcast_ref::<gtk::Widget>(),
        rows.upcast_ref(),
        cols.upcast_ref(),
        tw.upcast_ref(),
        th.upcast_ref(),
        pattern.upcast_ref(),
        ui.outdir.upcast_ref(),
    ] {
        group.add(r);
    }
    let left = gtk::Box::new(gtk::Orientation::Vertical, 12);
    left.set_width_request(340);
    left.set_margin_start(12);
    left.set_margin_top(12);
    left.set_margin_bottom(12);
    left.append(&group);
    left.append(&ui.status);

    let frame = gtk::Frame::builder()
        .child(&ui.area)
        .margin_top(12)
        .margin_bottom(12)
        .margin_end(12)
        .margin_start(12)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(
        &gtk::ScrolledWindow::builder()
            .child(&left)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    let open_big = gtk::Button::builder()
        .label("Open Image…")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    {
        let open = open.downgrade();
        open_big.connect_clicked(move |_| {
            if let Some(o) = open.upgrade() {
                o.emit_clicked();
            }
        });
    }
    let empty = adw::StatusPage::builder()
        .icon_name("image-x-generic-symbolic")
        .title("No Image")
        .description("Open an image to split it into tiles.")
        .child(&open_big)
        .hexpand(true)
        .build();
    ui.preview.add_named(&empty, Some("empty"));
    ui.preview.add_named(&frame, Some("image"));
    body.append(&ui.preview);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&body));
    window.set_content(Some(&tv));

    ui.area.set_draw_func(glib::clone!(
        #[weak]
        ui,
        move |_, cr, w, h| draw_preview(&ui, cr, w, h)
    ));

    let changed = Rc::new({
        let ui = Rc::downgrade(&ui);
        let (mode, rows, cols, tw, th) = (
            mode.clone(),
            rows.clone(),
            cols.clone(),
            tw.clone(),
            th.clone(),
        );
        move || {
            let Some(ui) = ui.upgrade() else { return };
            let tile = mode.selected() == 1;
            rows.set_visible(!tile);
            cols.set_visible(!tile);
            tw.set_visible(tile);
            th.set_visible(tile);
            *ui.opts.borrow_mut() = SplitOptions {
                rows: rows.value() as u32,
                columns: cols.value() as u32,
                use_tile_size: tile,
                tile_width: tw.value() as u32,
                tile_height: th.value() as u32,
            };
            update_status(&ui);
            ui.area.queue_draw();
        }
    });
    let c = changed.clone();
    mode.connect_selected_notify(move |_| c());
    for s in [&rows, &cols, &tw, &th] {
        let c = changed.clone();
        s.connect_value_notify(move |_| c());
    }

    open.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            gtk::FileDialog::builder().title("Open image").build().open(
                ui.window.upgrade().as_ref(),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    ui,
                    move |r| {
                        if let Some(p) = r.ok().and_then(|f| f.path()) {
                            load(&ui, p);
                        }
                    }
                ),
            );
        }
    ));
    browse.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            gtk::FileDialog::builder()
                .title("Output folder")
                .build()
                .select_folder(
                    ui.window.upgrade().as_ref(),
                    gio::Cancellable::NONE,
                    glib::clone!(
                        #[weak]
                        ui,
                        move |r| {
                            if let Some(p) = r.ok().and_then(|f| f.path()) {
                                ui.outdir.set_text(&p.to_string_lossy());
                            }
                        }
                    ),
                );
        }
    ));
    run.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        pattern,
        move |btn| {
            if ui.busy.get() {
                return;
            }
            let (Some(src), Some(img)) = (ui.file.borrow().clone(), ui.img.borrow().clone()) else {
                ui.status.set_text("Open an image first.");
                return;
            };
            let dir = PathBuf::from(ui.outdir.text().trim());
            let pattern = pattern.text().to_string();
            let opts = ui.opts.borrow().clone();
            ui.busy.set(true);
            btn.set_sensitive(false);
            ui.status.set_text("Splitting…");
            let (tx, rx) = async_channel::bounded(1);
            let d = dir.clone();
            std::thread::spawn(move || {
                let res = split_image_to_files(&img, &src, &d, &pattern, &opts);
                let _ = tx.send_blocking(res.map_err(|e| e.to_string()));
            });
            let w = Rc::downgrade(&ui);
            let btn = btn.downgrade();
            glib::spawn_future_local(async move {
                let Ok(res) = rx.recv().await else { return };
                let Some(ui) = w.upgrade() else { return };
                ui.busy.set(false);
                if let Some(b) = btn.upgrade() {
                    b.set_sensitive(true);
                }
                match res {
                    Ok(v) => {
                        ui.status.set_text(&format!(
                            "Wrote {} tiles to {}",
                            v.len(),
                            dir.display()
                        ));
                        super::host::with(|h| {
                            (h.notify)("Image splitter", &format!("{} tiles saved", v.len()))
                        });
                    }
                    Err(e) => ui.status.set_text(&format!("Split failed: {e}")),
                }
            });
        }
    ));

    if let Some(f) = file {
        load(&ui, f);
    }
    changed();
    // keep the state alive as long as the window exists (no cycle: weak window ref)
    window.connect_destroy(move |_| {
        let _ = &ui;
    });
    window.present();
}

fn load(ui: &Rc<Ui>, path: PathBuf) {
    let generation = ui.generation.get() + 1;
    ui.generation.set(generation);
    ui.status.set_text(&format!("Loading {}…", path.display()));
    // decode (and shrink oversized images for the preview) off the main thread
    let (tx, rx) = async_channel::bounded(1);
    let p = path.clone();
    std::thread::spawn(move || {
        let res = image::open(&p).map(|i| {
            let img = i.to_rgba8();
            let preview = fit_for_surface(&img);
            (img, preview)
        });
        let _ = tx.send_blocking(res.map_err(|e| e.to_string()));
    });
    let w = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let Ok(res) = rx.recv().await else { return };
        let Some(ui) = w.upgrade() else { return };
        if ui.generation.get() == generation {
            loaded(&ui, path, res);
        }
    });
}

fn loaded(ui: &Rc<Ui>, path: PathBuf, res: Result<(RgbaImage, Option<RgbaImage>), String>) {
    match res {
        Ok((img, preview)) => {
            let shown = preview.as_ref().unwrap_or(&img);
            let Some(surface) = try_to_surface(shown) else {
                ui.status
                    .set_text(&format!("Cannot display {}", path.display()));
                return;
            };
            ui.surface_scale
                .set(shown.width() as f64 / img.width().max(1) as f64);
            *ui.surface.borrow_mut() = Some(surface);
            ui.title
                .set_subtitle(&path.file_name().unwrap_or_default().to_string_lossy());
            let dir = path
                .parent()
                .map(|p| {
                    p.join(format!(
                        "{}_tiles",
                        path.file_stem().unwrap_or_default().to_string_lossy()
                    ))
                })
                .unwrap_or_default();
            ui.outdir.set_text(&dir.to_string_lossy());
            *ui.img.borrow_mut() = Some(Arc::new(img));
            *ui.file.borrow_mut() = Some(path);
            update_status(ui);
            ui.preview.set_visible_child_name("image");
            ui.run.set_sensitive(true);
            ui.area.queue_draw();
        }
        Err(e) => ui
            .status
            .set_text(&format!("Cannot open {}: {e}", path.display())),
    }
}

fn update_status(ui: &Rc<Ui>) {
    if let Some(img) = ui.img.borrow().as_ref() {
        let ts = tiles(img.width(), img.height(), &ui.opts.borrow());
        let (tw, th) = ts.first().map(|t| (t.w, t.h)).unwrap_or((0, 0));
        ui.status.set_text(&format!(
            "{} × {} px → {} tiles (first {} × {})",
            img.width(),
            img.height(),
            ts.len(),
            tw,
            th
        ));
    }
}

fn draw_preview(ui: &Ui, cr: &gtk::cairo::Context, w: i32, h: i32) {
    let surf = ui.surface.borrow();
    let Some(s) = surf.as_ref() else { return };
    let Some((iw, ih)) = ui
        .img
        .borrow()
        .as_ref()
        .map(|i| (i.width() as f64, i.height() as f64))
    else {
        return;
    };
    let scale = (w as f64 / iw).min(h as f64 / ih).min(1.0);
    let (ox, oy) = ((w as f64 - iw * scale) / 2.0, (h as f64 - ih * scale) / 2.0);
    cr.save().ok();
    cr.translate(ox, oy);
    let s_scale = scale / ui.surface_scale.get();
    cr.scale(s_scale, s_scale);
    let _ = cr.set_source_surface(s, 0.0, 0.0);
    let _ = cr.paint();
    cr.restore().ok();
    cr.set_line_width(1.0);
    for t in tiles(iw as u32, ih as u32, &ui.opts.borrow()) {
        let x = (ox + t.x as f64 * scale).round() + 0.5;
        let y = (oy + t.y as f64 * scale).round() + 0.5;
        let (rw, rh) = (
            (t.w as f64 * scale).round() - 1.0,
            (t.h as f64 * scale).round() - 1.0,
        );
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.7);
        cr.set_dash(&[], 0.0);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.stroke();
        cr.set_source_rgba(1.0, 0.25, 0.25, 0.95);
        cr.set_dash(&[5.0, 4.0], 0.0);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_even() {
        let t = tiles(
            10,
            7,
            &SplitOptions {
                rows: 2,
                columns: 3,
                ..Default::default()
            },
        );
        assert_eq!(t.len(), 6);
        assert_eq!(t.iter().map(|t| t.w).take(3).sum::<u32>(), 10);
        assert_eq!(t[0].h + t[3].h, 7);
        assert_eq!(
            t[5],
            Tile {
                row: 1,
                col: 2,
                x: 6,
                y: 3,
                w: 4,
                h: 4
            }
        );
    }

    #[test]
    fn grid_tile_size() {
        let t = tiles(
            10,
            5,
            &SplitOptions {
                use_tile_size: true,
                tile_width: 4,
                tile_height: 5,
                ..Default::default()
            },
        );
        assert_eq!(
            t.iter().map(|t| (t.x, t.w)).collect::<Vec<_>>(),
            vec![(0, 4), (4, 4), (8, 2)]
        );
    }

    #[test]
    fn more_parts_than_pixels() {
        let t = tiles(
            3,
            3,
            &SplitOptions {
                rows: 10,
                columns: 10,
                ..Default::default()
            },
        );
        assert_eq!(t.len(), 9);
        assert!(t.iter().all(|t| t.w == 1 && t.h == 1));
    }

    #[test]
    fn split_pixels_and_names() {
        let img = RgbaImage::from_fn(4, 2, |x, _| image::Rgba([x as u8, 0, 0, 255]));
        let parts = split(
            &img,
            &SplitOptions {
                rows: 1,
                columns: 2,
                ..Default::default()
            },
        );
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].get_pixel(0, 0)[0], 2);
        let t = Tile {
            row: 0,
            col: 1,
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        };
        assert_eq!(
            tile_name("{name}_{row}_{col}", "shot", 1, &t),
            "shot_1_2.png"
        );
        assert_eq!(tile_name("{index}.jpg", "shot", 1, &t), "2.jpg");
    }

    fn grid(rows: u32, columns: u32) -> Vec<Tile> {
        tiles(
            10,
            10,
            &SplitOptions {
                rows,
                columns,
                ..Default::default()
            },
        )
    }

    #[test]
    fn tile_paths_validation() {
        let dir = std::env::temp_dir().join(format!("ws-split-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("shot.png");
        std::fs::write(&src, b"x").unwrap();
        let ts = grid(2, 2);
        let ok = tile_paths(&src, &dir, "{name}_{row}_{col}", &ts).unwrap();
        assert_eq!(ok.len(), 4);
        assert_eq!(ok[3], dir.join("shot_2_2.png"));
        // every tile to the same file
        assert!(tile_paths(&src, &dir, "{name}", &ts).is_err());
        // escaping the output folder
        assert!(tile_paths(&src, &dir, "../{index}", &ts).is_err());
        assert!(tile_paths(&src, &dir, "/tmp/{index}", &ts).is_err());
        // a single tile named like the source, written next to it
        assert!(tile_paths(&src, &dir, "{name}", &grid(1, 1)).is_err());
        assert!(tile_paths(&src, &dir.join("tiles"), "{name}", &grid(1, 1)).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
