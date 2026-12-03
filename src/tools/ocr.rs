#![allow(dead_code)]
//! OCR via the `tesseract` command line tool.

use adw::prelude::*;
use anyhow::{Context, Result, anyhow, bail};
use gtk::{gio, glib};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::Arc;

const NOT_INSTALLED: &str = "Tesseract is not installed. Install the `tesseract` package \
     and the language data you need (e.g. `tesseract-data-eng`).";

/// Prepare a screenshot for Tesseract: flatten transparency onto white and upscale small
/// images (screen text is ~96 DPI, Tesseract works best around 300 DPI).
fn prepare(img: &RgbaImage) -> image::RgbImage {
    let (w, h) = img.dimensions();
    let mut flat = image::RgbImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels() {
        let a = p[3] as u32;
        let c = |v: u8| ((v as u32 * a + 255 * (255 - a)) / 255) as u8;
        flat.put_pixel(x, y, image::Rgb([c(p[0]), c(p[1]), c(p[2])]));
    }
    if (w as u64) * (h as u64) <= 1_000_000 && w > 0 && h > 0 {
        image::imageops::resize(&flat, w * 2, h * 2, image::imageops::FilterType::CatmullRom)
    } else {
        flat
    }
}

/// Recognize the text in `img`. `lang` is a Tesseract language spec like `eng` or `eng+deu`.
pub fn recognize(img: &RgbaImage, lang: &str) -> Result<String> {
    if img.width() == 0 || img.height() == 0 {
        bail!("Empty image");
    }
    // Pipe the PNG through stdin: no temporary file of the screenshot on disk.
    let mut png = std::io::Cursor::new(Vec::new());
    prepare(img)
        .write_to(&mut png, image::ImageFormat::Png)
        .context("Cannot encode image")?;
    let png = png.into_inner();
    let mut cmd = Command::new("tesseract");
    cmd.arg("stdin").arg("stdout");
    if !lang.trim().is_empty() {
        cmd.arg("-l").arg(lang.trim());
    }
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(anyhow!(NOT_INSTALLED)),
        Err(e) => return Err(anyhow!(e).context("Cannot run tesseract")),
    };
    // write from another thread so a full stdout pipe cannot deadlock us
    let mut stdin = child.stdin.take().context("tesseract stdin")?;
    let writer = std::thread::spawn(move || {
        // a write error (tesseract exited early) shows up in its exit status / stderr
        let _ = stdin.write_all(&png);
    });
    let out = child.wait_with_output().context("Cannot run tesseract")?;
    let _ = writer.join();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "Tesseract failed: {}",
            if msg.is_empty() {
                out.status.to_string()
            } else {
                msg
            }
        );
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.trim_end().replace('\u{c}', "").trim_end().to_string())
}

/// Installed Tesseract languages (without `osd`). Empty if Tesseract is not installed.
pub fn available_languages() -> Vec<String> {
    let Ok(out) = Command::new("tesseract").arg("--list-langs").output() else {
        return Vec::new();
    };
    // Older versions print the list to stderr.
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_lang_list(&text)
}

fn parse_lang_list(text: &str) -> Vec<String> {
    let mut langs: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(' ') && !l.contains(':') && *l != "osd")
        .map(str::to_string)
        .collect();
    langs.sort();
    langs.dedup();
    langs
}

/// Language code of a locale value such as `de_DE.UTF-8`, `pt_BR` or `fil`: the part before
/// `_` / `.` / `@`, if it is 2-3 ASCII letters (so `C.UTF-8` and `POSIX` give `None`).
fn locale_language(value: &str) -> Option<String> {
    let code = value.split(['_', '.', '@']).next()?;
    (matches!(code.len(), 2 | 3)
        && code.chars().all(|c| c.is_ascii_alphabetic())
        && !code.eq_ignore_ascii_case("c"))
    .then(|| code.to_ascii_lowercase())
}

/// UI language code for web translation targets.
fn ui_language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| locale_language(&v))
        .unwrap_or_else(|| "en".into())
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    langs: RefCell<Vec<String>>,
    lang: gtk::DropDown,
    /// Set while the language list is replaced (that must not re-run OCR).
    filling_langs: Cell<bool>,
    buffer: gtk::TextBuffer,
    spinner: gtk::Spinner,
    rerun: gtk::Button,
    img: Arc<RgbaImage>,
    generation: Cell<u64>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn text(&self) -> String {
        let (s, e) = self.buffer.bounds();
        self.buffer.text(&s, &e, false).to_string()
    }

    fn run(self: &Rc<Self>) {
        let lang = self
            .langs
            .borrow()
            .get(self.lang.selected() as usize)
            .cloned()
            .unwrap_or_default();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.spinner.set_spinning(true);
        self.spinner.set_visible(true);
        self.rerun.set_sensitive(false);
        let (tx, rx) = async_channel::bounded(1);
        let img = self.img.clone();
        std::thread::spawn(move || {
            let _ = tx.send_blocking(recognize(&img, &lang).map_err(|e| format!("{e:#}")));
        });
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(res) = rx.recv().await else { return };
            let Some(ui) = w.upgrade() else { return };
            if ui.generation.get() != generation {
                return;
            }
            ui.spinner.set_spinning(false);
            ui.spinner.set_visible(false);
            ui.rerun.set_sensitive(true);
            match res {
                Ok(text) => {
                    ui.buffer.set_text(&text);
                    if text.is_empty() {
                        ui.toast("No text found");
                    }
                }
                Err(e) => {
                    ui.buffer.set_text("");
                    ui.toast(&e);
                }
            }
        });
    }

    fn open_url(&self, url: &str) {
        gtk::UriLauncher::new(url).launch(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            |_| {},
        );
    }
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name(icon)
        .label(label)
        .build();
    gtk::Button::builder().child(&content).build()
}

/// Open the OCR window for `img` and start recognition in `lang` right away.
pub fn open_ocr_window(app: &adw::Application, img: RgbaImage, lang: String) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("OCR")
        .default_width(720)
        .default_height(600)
        .content(&view)
        .build();

    let lang = if lang.trim().is_empty() {
        "eng".to_string()
    } else {
        lang.trim().to_string()
    };
    // start with the requested language; the installed ones are listed in the background
    let langs = vec![lang.clone()];
    let lang_dd = gtk::DropDown::from_strings(&[lang.as_str()]);
    lang_dd.set_tooltip_text(Some("Recognition language"));
    let rerun = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Run OCR again")
        .build();
    let spinner = gtk::Spinner::new();
    header.pack_start(&lang_dd);
    header.pack_start(&rerun);
    header.pack_end(&spinner);

    let texture = crate::tools::qr::rgba_to_texture(&img);
    let picture = gtk::Picture::builder()
        .paintable(&texture)
        .content_fit(gtk::ContentFit::Contain)
        .can_shrink(true)
        .height_request(160)
        .build();
    let buffer = gtk::TextBuffer::new(None);
    let tv = gtk::TextView::builder()
        .buffer(&buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&tv)
        .vexpand(true)
        .build();
    let frame = gtk::Frame::new(None);
    frame.set_child(Some(&scroll));
    let paned = gtk::Paned::builder()
        .orientation(gtk::Orientation::Vertical)
        .start_child(&picture)
        .end_child(&frame)
        .shrink_start_child(true)
        .resize_start_child(false)
        .wide_handle(true)
        .build();
    paned.set_margin_top(12);
    paned.set_margin_bottom(12);
    paned.set_margin_start(12);
    paned.set_margin_end(12);
    toasts.set_child(Some(&paned));

    let copy = icon_button("edit-copy-symbolic", "Copy");
    let upload = icon_button("document-send-symbolic", "Upload text");
    let translate = icon_button("preferences-desktop-locale-symbolic", "Google Translate");
    let search = icon_button("system-search-symbolic", "Search");
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_halign(gtk::Align::Center);
    bar.set_margin_top(6);
    bar.set_margin_bottom(6);
    for b in [&copy, &upload, &translate, &search] {
        bar.append(b);
    }
    view.add_bottom_bar(&bar);

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        langs: RefCell::new(langs),
        lang: lang_dd.clone(),
        filling_langs: Cell::new(false),
        buffer,
        spinner,
        rerun: rerun.clone(),
        img: Arc::new(img),
        generation: Cell::new(0),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    let w = weak.clone();
    rerun.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.run();
        }
    });
    let w = weak.clone();
    lang_dd.connect_selected_notify(move |_| {
        if let Some(ui) = w.upgrade()
            && !ui.filling_langs.get()
        {
            ui.run();
        }
    });
    // `tesseract --list-langs` can take a moment: run it off the main thread
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(available_languages());
    });
    let w = weak.clone();
    glib::spawn_future_local(async move {
        let Ok(mut langs) = rx.recv().await else {
            return;
        };
        let Some(ui) = w.upgrade() else { return };
        let current = ui
            .langs
            .borrow()
            .get(ui.lang.selected() as usize)
            .cloned()
            .unwrap_or_default();
        if !langs.contains(&current) {
            langs.insert(0, current.clone());
        }
        let Some(model) = ui.lang.model().and_downcast::<gtk::StringList>() else {
            return;
        };
        ui.filling_langs.set(true);
        let refs: Vec<&str> = langs.iter().map(String::as_str).collect();
        model.splice(0, model.n_items(), &refs);
        ui.lang
            .set_selected(langs.iter().position(|l| *l == current).unwrap_or(0) as u32);
        *ui.langs.borrow_mut() = langs;
        ui.filling_langs.set(false);
    });
    let w = weak.clone();
    copy.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.toasts.clipboard().set_text(&ui.text());
            ui.toast("Text copied");
        }
    });
    let w = weak.clone();
    upload.connect_clicked(move |_| {
        let Some(ui) = w.upgrade() else { return };
        let text = ui.text();
        if text.trim().is_empty() {
            ui.toast("Nothing to upload");
            return;
        }
        if crate::tools::host::with(|h| (h.upload_text)(text)).is_none() {
            ui.toast("Uploading is not available");
        }
    });
    let w = weak.clone();
    translate.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            let url = format!(
                "https://translate.google.com/?sl=auto&tl={}&text={}&op=translate",
                ui_language(),
                urlencoding::encode(&ui.text())
            );
            ui.open_url(&url);
        }
    });
    let w = weak.clone();
    search.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            let q = ui.text().split_whitespace().collect::<Vec<_>>().join(" ");
            ui.open_url(&format!(
                "https://www.google.com/search?q={}",
                urlencoding::encode(&q)
            ));
        }
    });

    ui.run();
    keep_alive(&win, ui);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_list_parsing() {
        let out = "List of available languages in \"/usr/share/tessdata/\" (3):\neng\nosd\ndeu\n";
        assert_eq!(
            parse_lang_list(out),
            vec!["deu".to_string(), "eng".to_string()]
        );
    }

    #[test]
    fn locale_language_parsing() {
        assert_eq!(locale_language("de_DE.UTF-8").as_deref(), Some("de"));
        assert_eq!(locale_language("pt_BR").as_deref(), Some("pt"));
        assert_eq!(locale_language("fil_PH.UTF-8").as_deref(), Some("fil"));
        assert_eq!(locale_language("sr@latin").as_deref(), Some("sr"));
        assert_eq!(locale_language("EN").as_deref(), Some("en"));
        assert_eq!(locale_language("C.UTF-8"), None);
        assert_eq!(locale_language("C"), None);
        assert_eq!(locale_language("POSIX"), None);
        assert_eq!(locale_language("x"), None);
        assert_eq!(locale_language("12_34"), None);
    }

    #[test]
    fn prepare_flattens_and_upscales() {
        let img = RgbaImage::from_pixel(10, 5, image::Rgba([0, 0, 0, 0]));
        let p = prepare(&img);
        assert_eq!(p.dimensions(), (20, 10));
        assert_eq!(p.get_pixel(3, 3).0, [255, 255, 255]);
    }

    #[test]
    fn recognize_blank_if_installed() {
        if !available_languages().contains(&"eng".to_string()) {
            return;
        }
        let img = RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
        assert_eq!(recognize(&img, "eng").unwrap(), "");
        assert!(recognize(&img, "doesnotexist").is_err());
    }
}
