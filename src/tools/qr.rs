#![allow(dead_code)]
//! QR code tool: encode text to a QR code image, decode QR codes from screen / file / clipboard.

use adw::prelude::*;
use anyhow::{Context, Result};
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Pixels per QR module in [`encode_png`].
const MODULE_PX: u32 = 8;
/// Quiet zone around the code, in modules.
const QUIET: u32 = 4;

/// Encode `text` as a QR code image (black on white, with quiet zone).
pub fn encode_png(text: &str) -> Result<RgbaImage> {
    let code = qrcode::QrCode::new(text.as_bytes()).context("Text is too long for a QR code")?;
    let n = code.width() as u32;
    let colors = code.to_colors();
    let size = (n + 2 * QUIET) * MODULE_PX;
    let mut img = RgbaImage::from_pixel(size, size, image::Rgba([255, 255, 255, 255]));
    for (i, c) in colors.iter().enumerate() {
        if *c != qrcode::Color::Dark {
            continue;
        }
        let (mx, my) = (i as u32 % n, i as u32 / n);
        let (x0, y0) = ((mx + QUIET) * MODULE_PX, (my + QUIET) * MODULE_PX);
        for y in y0..y0 + MODULE_PX {
            for x in x0..x0 + MODULE_PX {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
    }
    Ok(img)
}

/// Decode every QR code found in the image (deduplicated, in detection order).
pub fn decode(img: &RgbaImage) -> Vec<String> {
    let mut out = decode_pass(img, false);
    if out.is_empty() {
        // Light-on-dark codes (dark themes) are only found when inverted.
        out = decode_pass(img, true);
    }
    out
}

fn decode_pass(img: &RgbaImage, invert: bool) -> Vec<String> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut prep = rqrr::PreparedImage::prepare_from_greyscale(w as usize, h as usize, |x, y| {
        let p = img.get_pixel(x as u32, y as u32).0;
        let a = p[3] as f32 / 255.0;
        let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
        let v = (l * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        if invert { 255 - v } else { v }
    });
    let mut out: Vec<String> = Vec::new();
    for grid in prep.detect_grids() {
        if let Ok((_, content)) = grid.decode()
            && !out.contains(&content)
        {
            out.push(content);
        }
    }
    out
}

/// Convert an image to a GDK texture.
pub fn rgba_to_texture(img: &RgbaImage) -> gdk::Texture {
    let (w, h) = img.dimensions();
    let bytes = glib::Bytes::from(img.as_raw().as_slice());
    gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        w as usize * 4,
    )
    .upcast()
}

/// Convert a GDK texture (any format) to a straight-alpha RGBA image.
pub fn texture_to_rgba(texture: &gdk::Texture) -> RgbaImage {
    let mut dl = gdk::TextureDownloader::new(texture);
    dl.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = dl.download_bytes();
    let (w, h) = (texture.width() as usize, texture.height() as usize);
    let mut raw = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        raw.extend_from_slice(&bytes[row * stride..row * stride + w * 4]);
    }
    RgbaImage::from_raw(w as u32, h as u32, raw).unwrap_or_default()
}

fn looks_like_url(s: &str) -> bool {
    let s = s.trim();
    !s.contains(char::is_whitespace)
        && (s.starts_with("http://")
            || s.starts_with("https://")
            || s.starts_with("ftp://")
            || s.starts_with("mailto:")
            || s.starts_with("tel:")
            || s.starts_with("geo:"))
}

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    stack: adw::ViewStack,
    buffer: gtk::TextBuffer,
    picture: gtk::Picture,
    status: gtk::Label,
    /// Save / copy; only useful while a code is shown.
    enc_buttons: gtk::Box,
    results: gtk::ListBox,
    current: RefCell<Option<(RgbaImage, gdk::Texture)>>,
    /// Bumped per decode request; results of older ones are dropped.
    generation: Cell<u64>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn reencode(&self) {
        self.reencode_inner();
        self.enc_buttons
            .set_sensitive(self.current.borrow().is_some());
    }

    fn reencode_inner(&self) {
        let (s, e) = self.buffer.bounds();
        let text = self.buffer.text(&s, &e, false).to_string();
        if text.is_empty() {
            self.picture.set_paintable(None::<&gdk::Paintable>);
            self.status
                .set_text("Type text or a link above to create a QR code");
            *self.current.borrow_mut() = None;
            return;
        }
        match encode_png(&text) {
            Ok(img) => {
                let tex = rgba_to_texture(&img);
                self.picture.set_paintable(Some(&tex));
                self.status
                    .set_text(&format!("{} characters", text.chars().count()));
                *self.current.borrow_mut() = Some((img, tex));
            }
            Err(e) => {
                self.picture.set_paintable(None::<&gdk::Paintable>);
                self.status.set_text(&e.to_string());
                *self.current.borrow_mut() = None;
            }
        }
    }

    fn save_png(self: &Rc<Self>) {
        let Some(img) = self.current.borrow().as_ref().map(|c| c.0.clone()) else {
            self.toast("Nothing to save");
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title("Save QR code")
            .initial_name("qrcode.png")
            .build();
        let w = Rc::downgrade(self);
        dialog.save(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |res| {
                let Some(ui) = w.upgrade() else { return };
                let Some(path) = res.ok().and_then(|f| f.path()) else {
                    return;
                };
                match img.save(&path) {
                    Ok(()) => ui.toast(&format!("Saved {}", path.display())),
                    Err(e) => ui.toast(&format!("Save failed: {e}")),
                }
            },
        );
    }

    fn copy_image(&self) {
        if let Some((_, tex)) = self.current.borrow().as_ref() {
            self.toasts.clipboard().set_texture(tex);
            self.toast("QR code image copied");
        }
    }

    fn show_results(self: &Rc<Self>, results: Vec<String>) {
        self.stack.set_visible_child_name("decode");
        self.results.remove_all();
        if results.is_empty() {
            self.results
                .append(&adw::ActionRow::builder().title("No QR code found").build());
            return;
        }
        for text in results {
            let row = adw::ActionRow::builder()
                .title(text.as_str())
                .use_markup(false)
                .title_lines(4)
                .build();
            row.add_css_class("property");
            let copy = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Copy")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let w = Rc::downgrade(self);
            let t = text.clone();
            copy.connect_clicked(move |_| {
                if let Some(ui) = w.upgrade() {
                    ui.toasts.clipboard().set_text(&t);
                    ui.toast("Copied");
                }
            });
            row.add_suffix(&copy);
            if looks_like_url(&text) {
                let open = gtk::Button::builder()
                    .icon_name("web-browser-symbolic")
                    .tooltip_text("Open URL")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                let w = Rc::downgrade(self);
                let t = text.trim().to_string();
                open.connect_clicked(move |_| {
                    if let Some(ui) = w.upgrade() {
                        gtk::UriLauncher::new(&t).launch(
                            ui.win.upgrade().as_ref(),
                            None::<&gio::Cancellable>,
                            |_| {},
                        );
                    }
                });
                row.add_suffix(&open);
            }
            self.results.append(&row);
        }
    }

    fn decode_image(self: &Rc<Self>, img: RgbaImage) {
        self.decode_in_background(move || Ok(decode(&img)));
    }

    /// Run a (slow) decode on a worker thread and show its result unless a newer decode
    /// was started meanwhile.
    fn decode_in_background(
        self: &Rc<Self>,
        work: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static,
    ) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.stack.set_visible_child_name("decode");
        self.results.remove_all();
        self.results
            .append(&adw::ActionRow::builder().title("Decoding…").build());
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(work());
        });
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(res) = rx.recv().await else { return };
            let Some(ui) = w.upgrade() else { return };
            if ui.generation.get() != generation {
                return;
            }
            match res {
                Ok(results) => ui.show_results(results),
                Err(e) => {
                    ui.results.remove_all();
                    ui.toast(&e);
                }
            }
        });
    }

    fn decode_screen(self: &Rc<Self>) {
        let Some(win) = self.win.upgrade() else {
            return;
        };
        if crate::tools::host::with(|_| ()).is_none() {
            self.toast("Screen capture is not available");
            return;
        }
        win.set_visible(false);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            let w2 = w.clone();
            let cb: Box<dyn FnOnce(Option<RgbaImage>)> = Box::new(move |img| {
                let Some(ui) = w2.upgrade() else { return };
                if let Some(win) = ui.win.upgrade() {
                    win.set_visible(true);
                    win.present();
                }
                if let Some(img) = img {
                    ui.decode_image(img);
                }
            });
            crate::tools::host::with(move |h| (h.capture_region)(cb));
        });
    }

    fn decode_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Images"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Decode QR code from file")
            .filters(&filters)
            .build();
        let w = Rc::downgrade(self);
        dialog.open(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |res| {
                let Some(ui) = w.upgrade() else { return };
                let Some(path) = res.ok().and_then(|f| f.path()) else {
                    return;
                };
                ui.decode_in_background(move || {
                    let img = image::open(&path).map_err(|e| format!("Cannot open image: {e}"))?;
                    Ok(decode(&img.to_rgba8()))
                });
            },
        );
    }

    fn decode_clipboard(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.toasts
            .clipboard()
            .read_texture_async(None::<&gio::Cancellable>, move |res| {
                let Some(ui) = w.upgrade() else { return };
                match res {
                    Ok(Some(tex)) => ui.decode_image(texture_to_rgba(&tex)),
                    _ => ui.toast("The clipboard does not contain an image"),
                }
            });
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

/// Open the QR code window. With `text`, the code for it is shown immediately.
pub fn open_qr_window(app: &adw::Application, text: Option<String>) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let stack = adw::ViewStack::new();
    let switcher = adw::ViewSwitcher::builder()
        .stack(&stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();
    header.set_title_widget(Some(&switcher));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    toasts.set_child(Some(&stack));
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("QR Code")
        .default_width(560)
        .default_height(640)
        .content(&view)
        .build();

    // Encode page.
    let buffer = gtk::TextBuffer::new(None);
    let tv = gtk::TextView::builder()
        .buffer(&buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(6)
        .right_margin(6)
        .build();
    let tv_scroll = gtk::ScrolledWindow::builder()
        .child(&tv)
        .min_content_height(90)
        .build();
    let tv_frame = gtk::Frame::new(None);
    tv_frame.set_child(Some(&tv_scroll));
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .can_shrink(true)
        .vexpand(true)
        .height_request(260)
        .build();
    let status = gtk::Label::builder().css_classes(["dim-label"]).build();
    let save_btn = icon_button("document-save-symbolic", "Save PNG…");
    let copy_btn = icon_button("edit-copy-symbolic", "Copy image");
    let enc_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    enc_btns.set_halign(gtk::Align::Center);
    enc_btns.append(&save_btn);
    enc_btns.append(&copy_btn);
    let enc = gtk::Box::new(gtk::Orientation::Vertical, 12);
    {
        let m = &enc;
        m.set_margin_top(12);
        m.set_margin_bottom(12);
        m.set_margin_start(12);
        m.set_margin_end(12);
    }
    enc.append(&tv_frame);
    enc.append(&picture);
    enc.append(&status);
    enc.append(&enc_btns);
    stack.add_titled_with_icon(&enc, Some("encode"), "Encode", "document-edit-symbolic");

    // Decode page.
    let screen_btn = icon_button("view-fullscreen-symbolic", "From screen");
    let file_btn = icon_button("document-open-symbolic", "From file…");
    let clip_btn = icon_button("edit-paste-symbolic", "From clipboard");
    let dec_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    dec_btns.set_halign(gtk::Align::Center);
    dec_btns.append(&screen_btn);
    dec_btns.append(&file_btn);
    dec_btns.append(&clip_btn);
    let results = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    let dec = gtk::Box::new(gtk::Orientation::Vertical, 12);
    dec.set_margin_top(12);
    dec.set_margin_bottom(12);
    dec.set_margin_start(12);
    dec.set_margin_end(12);
    dec.append(&dec_btns);
    dec.append(
        &gtk::ScrolledWindow::builder()
            .child(&results)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    stack.add_titled_with_icon(&dec, Some("decode"), "Decode", "edit-find-symbolic");

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        stack: stack.clone(),
        buffer: buffer.clone(),
        picture,
        status,
        enc_buttons: enc_btns.clone(),
        results,
        current: RefCell::new(None),
        generation: Cell::new(0),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    let w = weak.clone();
    buffer.connect_changed(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.reencode();
        }
    });
    let w = weak.clone();
    save_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.save_png();
        }
    });
    let w = weak.clone();
    copy_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.copy_image();
        }
    });
    let w = weak.clone();
    screen_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.decode_screen();
        }
    });
    let w = weak.clone();
    file_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.decode_file();
        }
    });
    let w = weak.clone();
    clip_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.decode_clipboard();
        }
    });

    buffer.set_text(text.as_deref().unwrap_or(""));
    ui.reencode();
    stack.set_visible_child_name("encode");
    keep_alive(&win, ui);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for text in ["https://example.com/a?b=c", "Hello, Wörld! 123", "x"] {
            let img = encode_png(text).unwrap();
            assert_eq!(decode(&img), vec![text.to_string()]);
        }
    }

    #[test]
    fn inverted_and_embedded() {
        let code = encode_png("inverted").unwrap();
        let mut big = RgbaImage::from_pixel(800, 600, image::Rgba([30, 30, 30, 255]));
        image::imageops::overlay(&mut big, &code, 100, 50);
        assert_eq!(decode(&big), vec!["inverted".to_string()]);
        let mut inv = code.clone();
        for p in inv.pixels_mut() {
            p.0[0] = 255 - p.0[0];
            p.0[1] = 255 - p.0[1];
            p.0[2] = 255 - p.0[2];
        }
        assert_eq!(decode(&inv), vec!["inverted".to_string()]);
    }

    #[test]
    fn nothing_found() {
        let img = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        assert!(decode(&img).is_empty());
    }

    #[test]
    fn urls() {
        assert!(looks_like_url("https://a.b"));
        assert!(!looks_like_url("hello world"));
    }
}
