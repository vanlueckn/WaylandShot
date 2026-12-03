//! Saving, clipboard, printing, image insertion and canvas dialogs.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::{DynamicImage, ImageFormat, RgbaImage};

use super::render;
use super::shapes::Color;
use super::window::{Editor, with};

/// Output format chosen from the file extension; unsupported/no extension → PNG (".png" appended).
pub fn output_path_and_format(path: &Path) -> (PathBuf, ImageFormat) {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let fmt = match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::WebP),
        "bmp" => Some(ImageFormat::Bmp),
        "gif" => Some(ImageFormat::Gif),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        _ => None,
    };
    match fmt {
        Some(fmt) => (path.to_path_buf(), fmt),
        None => {
            let mut p = path.as_os_str().to_owned();
            p.push(".png");
            (PathBuf::from(p), ImageFormat::Png)
        }
    }
}

/// Composite onto white and drop alpha (for formats without, or with unreliable, transparency).
fn flatten_on_white(img: &RgbaImage) -> image::RgbImage {
    image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        let a = a as u32;
        let over = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

/// Write `data` to a temporary file next to `path`, then rename it into place, so a failed write
/// never leaves a truncated file behind.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

pub fn write_image(img: RgbaImage, path: &Path) -> anyhow::Result<PathBuf> {
    let (path, fmt) = output_path_and_format(path);
    let dynimg = match fmt {
        ImageFormat::Jpeg | ImageFormat::Bmp => DynamicImage::ImageRgb8(flatten_on_white(&img)),
        _ => DynamicImage::ImageRgba8(img),
    };
    let mut buf = std::io::Cursor::new(Vec::new());
    dynimg.write_to(&mut buf, fmt)?;
    write_atomic(&path, buf.get_ref())?;
    Ok(path)
}

fn save_to(ed: &Rc<Editor>, path: &Path) {
    let img = ed.st.borrow().doc.export();
    match write_image(img, path) {
        Ok(p) => {
            ed.st.borrow_mut().mark_saved(p.clone());
            ed.update_chrome();
            ed.toast(&format!("Saved {}", p.display()));
        }
        Err(e) => ed.toast(&format!("Could not save: {e}")),
    }
}

/// Save to a path picked in the file dialog. The dialog only confirmed overwriting `path`; if
/// ".png" gets appended and that file exists, ask again before replacing it.
fn save_chosen(ed: &Rc<Editor>, path: PathBuf) {
    let (out, _) = output_path_and_format(&path);
    if out == path || !out.exists() {
        save_to(ed, &out);
        return;
    }
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dialog = adw::AlertDialog::new(
        Some("Replace file?"),
        Some(&format!(
            "The image is saved as PNG to \u{201c}{name}\u{201d}, which already exists."
        )),
    );
    dialog.add_responses(&[("cancel", "Cancel"), ("replace", "Replace")]);
    dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let w = Rc::downgrade(ed);
    dialog.choose(Some(&ed.window), gio::Cancellable::NONE, move |r| {
        if r == "replace" {
            with(&w, |ed| save_to(ed, &out));
        }
    });
}

pub fn save(ed: &Rc<Editor>) {
    let path = ed.st.borrow().file_path.clone();
    match path {
        Some(p) => save_to(ed, &p),
        None => save_as(ed),
    }
}

pub fn save_as(ed: &Rc<Editor>) {
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    let all = gtk::FileFilter::new();
    all.set_name(Some("Images (PNG, JPEG, WebP, BMP, GIF, TIFF)"));
    for (name, mime, pats) in [
        ("PNG", "image/png", &["*.png"][..]),
        ("JPEG", "image/jpeg", &["*.jpg", "*.jpeg"][..]),
        ("WebP", "image/webp", &["*.webp"][..]),
        ("BMP", "image/bmp", &["*.bmp"][..]),
        ("GIF", "image/gif", &["*.gif"][..]),
        ("TIFF", "image/tiff", &["*.tif", "*.tiff"][..]),
    ] {
        all.add_mime_type(mime);
        let f = gtk::FileFilter::new();
        f.set_name(Some(name));
        f.add_mime_type(mime);
        for p in pats {
            f.add_pattern(p);
            all.add_pattern(p);
        }
        filters.append(&f);
    }
    filters.insert(0, &all);
    let dialog = gtk::FileDialog::builder()
        .title("Save image as")
        .modal(true)
        .filters(&filters)
        .default_filter(&all)
        .build();
    let current = ed.st.borrow().file_path.clone();
    match &current {
        Some(p) => {
            if let Some(dir) = p.parent() {
                dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
            }
            if let Some(name) = p.file_name() {
                dialog.set_initial_name(Some(&name.to_string_lossy()));
            }
        }
        None => {
            if let Some(dir) = dirs::picture_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
            }
            let name = jiff::ZonedDateTime::now()
                .strftime("Screenshot_%Y-%m-%d_%H-%M-%S.png")
                .to_string();
            dialog.set_initial_name(Some(&name));
        }
    }
    let w = Rc::downgrade(ed);
    dialog.save(Some(&ed.window), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            with(&w, |ed| save_chosen(ed, path));
        }
    });
}

pub fn texture_from_rgba(img: &RgbaImage) -> gdk::MemoryTexture {
    let (w, h) = img.dimensions();
    let bytes = glib::Bytes::from(img.as_raw().as_slice());
    gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        w as usize * 4,
    )
}

pub fn rgba_from_texture(tex: &gdk::Texture) -> Option<RgbaImage> {
    let mut dl = gdk::TextureDownloader::new(tex);
    dl.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = dl.download_bytes();
    let (w, h) = (tex.width() as usize, tex.height() as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        out.extend_from_slice(bytes.get(y * stride..y * stride + w * 4)?);
    }
    RgbaImage::from_raw(w as u32, h as u32, out)
}

pub fn copy(ed: &Rc<Editor>) {
    let img = ed.st.borrow().doc.export();
    ed.canvas.clipboard().set_texture(&texture_from_rgba(&img));
    ed.toast("Image copied to clipboard");
}

pub fn print(ed: &Rc<Editor>) {
    let surface = {
        let st = ed.st.borrow();
        render::render(&render::rgba_to_bgra(&st.doc.base), &st.doc.shapes)
    };
    let op = gtk::PrintOperation::new();
    op.set_n_pages(1);
    op.set_embed_page_setup(true);
    op.set_job_name("WaylandShot image");
    op.set_allow_async(true);
    op.connect_draw_page(move |_, ctx, _| {
        let cr = ctx.cairo_context();
        let (pw, ph) = (ctx.width(), ctx.height());
        let (iw, ih) = (surface.width() as f64, surface.height() as f64);
        // 1 image pixel = 1/96 inch, shrunk to fit the page if needed.
        let natural = ctx.dpi_x() / 96.0;
        let s = (pw / iw).min(ph / ih).min(natural);
        cr.translate((pw - iw * s) / 2.0, (ph - ih * s) / 2.0);
        cr.scale(s, s);
        let _ = cr.set_source_surface(&surface, 0.0, 0.0);
        cr.source().set_filter(gtk::cairo::Filter::Good);
        let _ = cr.paint();
    });
    let w = Rc::downgrade(ed);
    op.connect_done(move |op, res| {
        if res == gtk::PrintOperationResult::Error {
            let msg = op.error().map(|e| e.to_string()).unwrap_or_default();
            with(&w, |ed| ed.toast(&format!("Printing failed: {msg}")));
        }
    });
    if let Err(e) = op.run(gtk::PrintOperationAction::PrintDialog, Some(&ed.window)) {
        ed.toast(&format!("Printing failed: {e}"));
    }
}

pub fn insert_from_file(ed: &Rc<Editor>) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images"));
    filter.add_pixbuf_formats();
    for p in [
        "*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp", "*.gif", "*.tif", "*.tiff", "*.ico",
    ] {
        filter.add_pattern(p);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title("Insert image")
        .modal(true)
        .filters(&filters)
        .default_filter(&filter)
        .build();
    let w = Rc::downgrade(ed);
    dialog.open(Some(&ed.window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else { return };
        with(&w, |ed| match image::open(&path) {
            Ok(img) => ed.insert_image(img.to_rgba8()),
            Err(e) => ed.toast(&format!("Could not open image: {e}")),
        });
    });
}

pub fn insert_from_clipboard(ed: &Rc<Editor>) {
    let w = Rc::downgrade(ed);
    ed.canvas
        .clipboard()
        .read_texture_async(gio::Cancellable::NONE, move |res| {
            with(&w, |ed| match res {
                Ok(Some(tex)) => match rgba_from_texture(&tex) {
                    Some(img) => ed.insert_image(img),
                    None => ed.toast("Could not read the clipboard image"),
                },
                _ => ed.toast("The clipboard does not contain an image"),
            });
        });
}

fn spin(min: f64, max: f64, value: f64) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(min, max, 1.0);
    s.set_value(value);
    s.set_valign(gtk::Align::Center);
    s
}

pub fn pad_dialog(ed: &Rc<Editor>) {
    let (pad, color) = {
        let st = ed.st.borrow();
        (st.cfg.padding, st.cfg.padding_color)
    };
    let dialog = adw::AlertDialog::new(
        Some("Add padding"),
        Some("Expands the canvas on every side."),
    );
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let size = spin(1.0, 2000.0, pad as f64);
    let row = adw::ActionRow::builder().title("Padding (px)").build();
    row.add_suffix(&size);
    list.append(&row);
    let color_btn =
        gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(true).build()));
    color_btn.set_rgba(&color.to_gdk());
    color_btn.set_valign(gtk::Align::Center);
    let row = adw::ActionRow::builder().title("Background").build();
    row.add_suffix(&color_btn);
    list.append(&row);
    dialog.set_extra_child(Some(&list));
    dialog.add_responses(&[("cancel", "Cancel"), ("apply", "Add padding")]);
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("apply"));
    dialog.set_close_response("cancel");
    let w = Rc::downgrade(ed);
    dialog.choose(Some(&ed.window), gio::Cancellable::NONE, move |r| {
        if r == "apply" {
            let c = Color::from_gdk(&color_btn.rgba());
            let p = size.value().round() as u32;
            with(&w, |ed| ed.pad(p, c));
        }
    });
}

pub fn resize_dialog(ed: &Rc<Editor>) {
    let (w0, h0) = {
        let st = ed.st.borrow();
        (st.doc.width() as f64, st.doc.height() as f64)
    };
    let dialog = adw::AlertDialog::new(
        Some("Resize image"),
        Some("Annotations are merged into the image."),
    );
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let max = render::MAX_DIM as f64;
    let width = spin(1.0, max, w0);
    let height = spin(1.0, max, h0);
    let keep = gtk::Switch::builder()
        .active(true)
        .valign(gtk::Align::Center)
        .build();
    for (title, widget) in [
        ("Width (px)", width.clone().upcast::<gtk::Widget>()),
        ("Height (px)", height.clone().upcast()),
        ("Keep aspect ratio", keep.clone().upcast()),
    ] {
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&widget);
        list.append(&row);
    }
    let guard = Rc::new(std::cell::Cell::new(false));
    {
        // Weak references: the two spin buttons would otherwise keep each other alive.
        let (h, k, g) = (height.downgrade(), keep.clone(), guard.clone());
        width.connect_value_changed(move |s| {
            if let Some(h) = h.upgrade()
                && k.is_active()
                && !g.replace(true)
            {
                h.set_value((s.value() * h0 / w0).round().max(1.0));
                g.set(false);
            }
        });
        let (wd, k, g) = (width.downgrade(), keep.clone(), guard);
        height.connect_value_changed(move |s| {
            if let Some(wd) = wd.upgrade()
                && k.is_active()
                && !g.replace(true)
            {
                wd.set_value((s.value() * w0 / h0).round().max(1.0));
                g.set(false);
            }
        });
    }
    dialog.set_extra_child(Some(&list));
    dialog.add_responses(&[("cancel", "Cancel"), ("apply", "Resize")]);
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("apply"));
    dialog.set_close_response("cancel");
    let w = Rc::downgrade(ed);
    dialog.choose(Some(&ed.window), gio::Cancellable::NONE, move |r| {
        if r != "apply" {
            return;
        }
        let (nw, nh) = (width.value().round() as u32, height.value().round() as u32);
        if (nw as f64, nh as f64) == (w0, h0) {
            return;
        }
        with(&w, |ed| {
            if !render::fits_surface(nw, nh) {
                ed.toast(&format!("{nw} × {nh} is too large"));
                return;
            }
            ed.flatten("Resize", move |img| {
                image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Lanczos3)
            })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_extension() {
        let (p, f) = output_path_and_format(Path::new("/tmp/a.JPG"));
        assert_eq!((p.to_str().unwrap(), f), ("/tmp/a.JPG", ImageFormat::Jpeg));
        assert_eq!(
            output_path_and_format(Path::new("x.webp")).1,
            ImageFormat::WebP
        );
        assert_eq!(
            output_path_and_format(Path::new("x.bmp")).1,
            ImageFormat::Bmp
        );
        let (p, f) = output_path_and_format(Path::new("/tmp/noext"));
        assert_eq!(
            (p.to_str().unwrap(), f),
            ("/tmp/noext.png", ImageFormat::Png)
        );
        // Supported formats keep the name instead of getting ".png" appended.
        let (p, f) = output_path_and_format(Path::new("shot.tif"));
        assert_eq!((p.to_str().unwrap(), f), ("shot.tif", ImageFormat::Tiff));
        assert_eq!(
            output_path_and_format(Path::new("a.gif")).1,
            ImageFormat::Gif
        );
        let (p, f) = output_path_and_format(Path::new("x.pnm"));
        assert_eq!((p.to_str().unwrap(), f), ("x.pnm.png", ImageFormat::Png));
    }

    #[test]
    fn transparent_becomes_white_without_alpha() {
        let mut img = RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 0, 0]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 0, 128]));
        let rgb = flatten_on_white(&img);
        assert_eq!(rgb.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(1, 0).0, [127, 127, 127]);
    }

    #[test]
    fn atomic_write_replaces_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("ws-editor-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f.bin");
        std::fs::write(&p, b"old contents").unwrap();
        write_atomic(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // Writing into a missing directory fails without creating anything.
        assert!(write_atomic(&dir.join("missing/f.bin"), b"x").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_all_formats() {
        let dir = std::env::temp_dir().join(format!("ws-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = RgbaImage::from_pixel(4, 3, image::Rgba([10, 200, 30, 128]));
        for ext in ["png", "jpg", "webp", "bmp", "gif", "tif"] {
            let p = write_image(img.clone(), &dir.join(format!("t.{ext}"))).unwrap();
            let back = image::open(&p).unwrap();
            assert_eq!((back.width(), back.height()), (4, 3), "{ext}");
        }
        let png = image::open(dir.join("t.png")).unwrap().to_rgba8();
        assert_eq!(png, img);
        let _ = std::fs::remove_dir_all(dir);
    }
}
