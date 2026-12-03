//! Image thumbnailer (ShareX "Image thumbnailer"): batch-create thumbnails.

#![allow(dead_code)]

use adw::prelude::*;
use gtk::{gio, glib};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Target size keeping aspect ratio: fits inside `w`×`h`; 0 means "automatic" for that side.
/// Both 0 keeps the original size.
pub fn thumbnail_size(src: (u32, u32), w: u32, h: u32) -> (u32, u32) {
    let (sw, sh) = (src.0.max(1) as f64, src.1.max(1) as f64);
    let f = match (w, h) {
        (0, 0) => return src,
        (w, 0) => w as f64 / sw,
        (0, h) => h as f64 / sh,
        (w, h) => (w as f64 / sw).min(h as f64 / sh),
    };
    (
        ((sw * f).round() as u32).max(1),
        ((sh * f).round() as u32).max(1),
    )
}

/// Scale `img` to fit inside `w`×`h` keeping the aspect ratio (0 = automatic).
pub fn thumbnail(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (nw, nh) = thumbnail_size(img.dimensions(), w, h);
    if (nw, nh) == img.dimensions() {
        return img.clone();
    }
    image::imageops::thumbnail(img, nw, nh)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Same as the source (falls back to PNG for unknown types).
    Same,
    Png,
    Jpeg,
    Webp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThumbOptions {
    pub width: u32,
    pub height: u32,
    pub jpeg_quality: u8,
    pub format: OutputFormat,
    /// Empty = next to the source file.
    pub output_dir: Option<PathBuf>,
    pub suffix: String,
}

impl Default for ThumbOptions {
    fn default() -> Self {
        Self {
            width: 200,
            height: 0,
            jpeg_quality: 90,
            format: OutputFormat::Same,
            output_dir: None,
            suffix: "-thumbnail".into(),
        }
    }
}

/// Output path for a source file: `<dir>/<stem><suffix>.<ext>`.
pub fn output_path(src: &Path, opts: &ThumbOptions) -> PathBuf {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy();
    let src_ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext = match opts.format {
        OutputFormat::Png => "png".to_string(),
        OutputFormat::Jpeg => "jpg".to_string(),
        OutputFormat::Webp => "webp".to_string(),
        OutputFormat::Same => match src_ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tiff" | "tif" => src_ext,
            _ => "png".to_string(),
        },
    };
    let dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| src.parent().map(Path::to_path_buf).unwrap_or_default());
    dir.join(format!("{stem}{}.{ext}", opts.suffix))
}

/// Save an image, honouring the JPEG quality for .jpg/.jpeg (alpha is flattened for JPEG).
pub fn save_image(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> anyhow::Result<()> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "jpg" || ext == "jpeg" {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        let f = std::io::BufWriter::new(std::fs::File::create(path)?);
        image::codecs::jpeg::JpegEncoder::new_with_quality(f, jpeg_quality.clamp(1, 100))
            .encode_image(&rgb)?;
    } else if ext == "bmp" {
        image::DynamicImage::ImageRgba8(img.clone())
            .to_rgb8()
            .save(path)?;
    } else {
        img.save(path)?;
    }
    Ok(())
}

/// True when both paths name the same existing file (symlinks and `..` resolved).
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Create one thumbnail file; returns the written path. Refuses to overwrite the source
/// (e.g. empty suffix, output folder = source folder and "same as source" format).
pub fn make_thumbnail(src: &Path, opts: &ThumbOptions) -> anyhow::Result<PathBuf> {
    let out = output_path(src, opts);
    if is_same_file(src, &out) {
        anyhow::bail!(
            "the thumbnail would overwrite the original; set a file name suffix or another output folder"
        );
    }
    let img = image::open(src)?.to_rgba8();
    let t = thumbnail(&img, opts.width, opts.height);
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    save_image(&t, &out, opts.jpeg_quality)?;
    Ok(out)
}

/// Open the thumbnailer window.
pub fn open_thumbnailer(app: &impl IsA<gtk::Application>, files: Vec<PathBuf>) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Image thumbnailer")
        .default_width(620)
        .default_height(560)
        .build();
    let files = Rc::new(RefCell::new(files));
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let status = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let progress = gtk::ProgressBar::builder().visible(false).build();
    let run = gtk::Button::builder()
        .label("Create Thumbnails")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    // Set while thumbnails are being created, so editing the list cannot start a second run.
    let busy = Rc::new(Cell::new(false));
    let rebuild: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    *rebuild.borrow_mut() = Some(Box::new({
        let (list, files, rebuild) = (list.clone(), files.clone(), Rc::downgrade(&rebuild));
        let run = run.downgrade();
        let busy = busy.clone();
        move || {
            list.remove_all();
            // remove_all() also drops the placeholder.
            list.set_placeholder(Some(
                &gtk::Label::builder()
                    .label("No images added")
                    .css_classes(["dim-label"])
                    .margin_top(12)
                    .margin_bottom(12)
                    .build(),
            ));
            // Nothing to do without images.
            if let Some(r) = run.upgrade() {
                r.set_sensitive(!busy.get() && !files.borrow().is_empty());
            }
            for (i, f) in files.borrow().iter().enumerate() {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(
                        &f.file_name().unwrap_or_default().to_string_lossy(),
                    ))
                    .subtitle(glib::markup_escape_text(
                        &f.parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    ))
                    .build();
                let rm = gtk::Button::builder()
                    .icon_name("list-remove-symbolic")
                    .css_classes(["flat"])
                    .valign(gtk::Align::Center)
                    .build();
                let (files, rebuild) = (files.clone(), rebuild.clone());
                rm.connect_clicked(move |_| {
                    files.borrow_mut().remove(i);
                    if let Some(r) = rebuild.upgrade()
                        && let Some(f) = r.borrow().as_ref()
                    {
                        f()
                    }
                });
                row.add_suffix(&rm);
                list.append(&row);
            }
        }
    }));
    let refresh = {
        let rebuild = rebuild.clone();
        move || {
            if let Some(f) = rebuild.borrow().as_ref() {
                f()
            }
        }
    };
    refresh();

    let width = adw::SpinRow::builder()
        .title("Width")
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 10000.0, 1.0, 10.0, 0.0))
        .build();
    width.set_value(200.0);
    super::zero_means(&width, "Automatic");
    let height = adw::SpinRow::builder()
        .title("Height")
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 10000.0, 1.0, 10.0, 0.0))
        .build();
    super::zero_means(&height, "Automatic");
    let format = adw::ComboRow::builder()
        .title("Format")
        .model(&gtk::StringList::new(&[
            "Same as source",
            "PNG",
            "JPEG",
            "WebP",
        ]))
        .build();
    let quality = adw::SpinRow::with_range(1.0, 100.0, 1.0);
    quality.set_title("JPEG quality");
    quality.set_value(90.0);
    let suffix = adw::EntryRow::builder()
        .title("File name suffix")
        .text("-thumbnail")
        .build();
    let outdir = adw::EntryRow::builder()
        .title("Output folder (leave empty to save next to each image)")
        .build();
    let browse = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    outdir.add_suffix(&browse);
    let opts_group = adw::PreferencesGroup::builder().title("Options").build();
    for r in [
        width.upcast_ref::<gtk::Widget>(),
        height.upcast_ref(),
        format.upcast_ref(),
        quality.upcast_ref(),
        suffix.upcast_ref(),
        outdir.upcast_ref(),
    ] {
        opts_group.add(r);
    }

    let header = adw::HeaderBar::new();
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add images")
        .css_classes(["flat"])
        .build();
    header.pack_end(&run);
    let images_group = adw::PreferencesGroup::builder()
        .title("Images")
        .header_suffix(&add)
        .build();
    images_group.add(&list);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.append(&images_group);
    content.append(&opts_group);
    content.append(&progress);
    content.append(&status);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(
        &gtk::ScrolledWindow::builder().child(&content).build(),
    ));
    window.set_content(Some(&tv));

    add.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[strong]
        files,
        #[strong]
        refresh,
        move |_| {
            let dlg = gtk::FileDialog::builder().title("Add images").build();
            let (files, refresh) = (files.clone(), refresh.clone());
            dlg.open_multiple(Some(&window), gio::Cancellable::NONE, move |r| {
                if let Ok(l) = r {
                    for i in 0..l.n_items() {
                        if let Some(p) =
                            l.item(i).and_downcast::<gio::File>().and_then(|f| f.path())
                        {
                            files.borrow_mut().push(p);
                        }
                    }
                    refresh();
                }
            });
        }
    ));
    browse.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        outdir,
        move |_| {
            gtk::FileDialog::builder()
                .title("Output folder")
                .build()
                .select_folder(Some(&window), gio::Cancellable::NONE, move |r| {
                    if let Some(p) = r.ok().and_then(|f| f.path()) {
                        outdir.set_text(&p.to_string_lossy());
                    }
                });
        }
    ));
    run.connect_clicked(glib::clone!(
        #[strong]
        files,
        #[strong]
        busy,
        #[weak]
        status,
        #[weak]
        progress,
        move |btn| {
            let opts = ThumbOptions {
                width: width.value() as u32,
                height: height.value() as u32,
                jpeg_quality: quality.value() as u8,
                format: [
                    OutputFormat::Same,
                    OutputFormat::Png,
                    OutputFormat::Jpeg,
                    OutputFormat::Webp,
                ][format.selected().min(3) as usize],
                output_dir: Some(outdir.text().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from),
                suffix: suffix.text().to_string(),
            };
            let list = files.borrow().clone();
            if list.is_empty() {
                return;
            }
            busy.set(true);
            btn.set_sensitive(false);
            progress.set_fraction(0.0);
            progress.set_visible(true);
            let (tx, rx) = async_channel::unbounded::<(usize, Result<PathBuf, String>)>();
            let total = list.len();
            std::thread::spawn(move || {
                for (i, f) in list.iter().enumerate() {
                    let _ = tx.send_blocking((
                        i,
                        make_thumbnail(f, &opts).map_err(|e| format!("{}: {e}", f.display())),
                    ));
                }
            });
            let btn = btn.clone();
            let (files, busy) = (files.clone(), busy.clone());
            glib::spawn_future_local(async move {
                let (mut ok, mut errs) = (0, Vec::new());
                while let Ok((i, r)) = rx.recv().await {
                    progress.set_fraction((i + 1) as f64 / total as f64);
                    match r {
                        Ok(_) => ok += 1,
                        Err(e) => errs.push(e),
                    }
                }
                let mut msg = format!("Created {ok} of {total} thumbnails.");
                if !errs.is_empty() {
                    msg.push_str(&format!("\n{}", errs.join("\n")));
                }
                status.set_text(&msg);
                progress.set_visible(false);
                busy.set(false);
                btn.set_sensitive(!files.borrow().is_empty());
            });
        }
    ));
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(thumbnail_size((400, 200), 200, 0), (200, 100));
        assert_eq!(thumbnail_size((400, 200), 0, 50), (100, 50));
        assert_eq!(thumbnail_size((400, 200), 100, 100), (100, 50));
        assert_eq!(thumbnail_size((200, 400), 100, 100), (50, 100));
        assert_eq!(thumbnail_size((400, 200), 0, 0), (400, 200));
        assert_eq!(thumbnail_size((1000, 1), 10, 0), (10, 1));
        assert_eq!(
            thumbnail(&RgbaImage::new(40, 20), 10, 10).dimensions(),
            (10, 5)
        );
    }

    #[test]
    fn paths() {
        let o = ThumbOptions::default();
        assert_eq!(
            output_path(Path::new("/a/b/pic.JPG"), &o),
            PathBuf::from("/a/b/pic-thumbnail.jpg")
        );
        let o = ThumbOptions {
            format: OutputFormat::Png,
            output_dir: Some("/out".into()),
            suffix: "_t".into(),
            ..o
        };
        assert_eq!(
            output_path(Path::new("/a/b/pic.jpg"), &o),
            PathBuf::from("/out/pic_t.png")
        );
    }

    #[test]
    fn writes_file() {
        let dir = std::env::temp_dir().join(format!("ws-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("x.png");
        RgbaImage::new(64, 32).save(&src).unwrap();
        let opts = ThumbOptions {
            width: 16,
            format: OutputFormat::Jpeg,
            ..Default::default()
        };
        let out = make_thumbnail(&src, &opts).unwrap();
        assert_eq!(image::open(&out).unwrap().width(), 16);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_to_overwrite_source() {
        let dir = std::env::temp_dir().join(format!("ws-thumb-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("x.png");
        RgbaImage::new(64, 32).save(&src).unwrap();
        let opts = ThumbOptions {
            width: 16,
            suffix: String::new(),
            ..Default::default()
        };
        assert!(make_thumbnail(&src, &opts).is_err());
        // also when the output folder is the source folder spelled differently
        let opts = ThumbOptions {
            output_dir: Some(dir.join(".")),
            ..opts
        };
        assert!(make_thumbnail(&src, &opts).is_err());
        assert_eq!(image::open(&src).unwrap().width(), 64);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
