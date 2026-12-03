#![allow(dead_code)]
//! Clipboard viewer: lists the clipboard's formats (MIME types), previews the content (text,
//! image, file list or raw bytes of a selected format) and can upload it.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

/// Max bytes read when showing the raw data of a single format.
const RAW_LIMIT: usize = 256 * 1024;
/// Max bytes shown in a hex dump.
const HEX_LIMIT: usize = 8 * 1024;

/// Text of raw clipboard data: UTF-8 as is, otherwise a hex dump. When the data was cut off
/// at the read limit, a multi-byte character split at the end does not count as binary.
fn raw_body(data: &[u8], truncated: bool) -> String {
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(e) if truncated && e.error_len().is_none() => {
            String::from_utf8_lossy(&data[..e.valid_up_to()]).into_owned()
        }
        Err(_) => hexdump(&data[..data.len().min(HEX_LIMIT)]),
    }
}

/// Classic hex dump: offset, 16 hex bytes, ASCII column.
pub fn hexdump(data: &[u8]) -> String {
    let mut out = String::new();
    for (i, chunk) in data.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}  ", i * 16);
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => {
                    let _ = write!(out, "{b:02x} ");
                }
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        out.extend(chunk.iter().map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        }));
        out.push_str("|\n");
    }
    out
}

#[derive(Clone)]
enum Content {
    Empty,
    Text(String),
    Image(gdk::Texture),
    Files(Vec<PathBuf>),
}

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    clipboard: gdk::Clipboard,
    formats: gtk::ListBox,
    stack: gtk::Stack,
    text: gtk::TextBuffer,
    raw: gtk::TextBuffer,
    raw_title: gtk::Label,
    picture: gtk::Picture,
    files: gtk::ListBox,
    info: gtk::Label,
    upload: gtk::Button,
    content: RefCell<Content>,
    mimes: RefCell<Vec<String>>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn set_content(&self, c: Content) {
        match &c {
            Content::Empty => {
                self.stack.set_visible_child_name("empty");
                self.info.set_text("Clipboard is empty");
            }
            Content::Text(t) => {
                self.text.set_text(t);
                self.stack.set_visible_child_name("text");
                self.info.set_text(&format!(
                    "Text · {} characters · {} lines",
                    t.chars().count(),
                    t.lines().count()
                ));
            }
            Content::Image(tex) => {
                self.picture.set_paintable(Some(tex));
                self.stack.set_visible_child_name("image");
                self.info
                    .set_text(&format!("Image · {} × {} px", tex.width(), tex.height()));
            }
            Content::Files(files) => {
                self.files.remove_all();
                for f in files {
                    let size = std::fs::metadata(f)
                        .map(|m| {
                            if m.is_dir() {
                                "Folder".to_string()
                            } else {
                                crate::tools::indexer::format_size(m.len())
                            }
                        })
                        .unwrap_or_else(|_| "Missing".into());
                    let row = adw::ActionRow::builder()
                        .title(
                            f.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                        )
                        .subtitle(f.display().to_string())
                        .use_markup(false)
                        .build();
                    row.add_suffix(
                        &gtk::Label::builder()
                            .label(size)
                            .css_classes(["dim-label"])
                            .build(),
                    );
                    self.files.append(&row);
                }
                self.stack.set_visible_child_name("files");
                self.info.set_text(&format!("{} file(s)", files.len()));
            }
        }
        self.upload.set_sensitive(!matches!(c, Content::Empty));
        *self.content.borrow_mut() = c;
    }

    fn refresh(self: &Rc<Self>) {
        let formats = self.clipboard.formats();
        let mimes: Vec<String> = formats.mime_types().iter().map(|m| m.to_string()).collect();
        // GTypes are only meaningful when the content comes from this process.
        let gtypes: Vec<String> = if self.clipboard.is_local() {
            formats
                .types()
                .iter()
                .map(|t| t.name().to_string())
                .collect()
        } else {
            Vec::new()
        };
        self.formats.remove_all();
        for m in &mimes {
            self.formats.append(&format_row(m, None));
        }
        for t in &gtypes {
            self.formats.append(&format_row(t, Some("GType (local)")));
        }
        if mimes.is_empty() && gtypes.is_empty() {
            self.formats.append(
                &gtk::Label::builder()
                    .label("No formats")
                    .css_classes(["dim-label"])
                    .margin_top(12)
                    .build(),
            );
        }
        *self.mimes.borrow_mut() = mimes.clone();

        let deser = formats.union_deserialize_types();
        let w = Rc::downgrade(self);
        if deser.contains_type(gdk::FileList::static_type()) {
            self.clipboard.read_value_async(
                gdk::FileList::static_type(),
                glib::Priority::DEFAULT,
                None::<&gio::Cancellable>,
                move |res| {
                    let Some(ui) = w.upgrade() else { return };
                    match res.ok().and_then(|v| v.get::<gdk::FileList>().ok()) {
                        Some(list) => {
                            let files = list.files().iter().filter_map(|f| f.path()).collect();
                            ui.set_content(Content::Files(files));
                        }
                        None => ui.read_text(),
                    }
                },
            );
        } else if deser.contains_type(gdk::Texture::static_type())
            || mimes.iter().any(|m| m.starts_with("image/"))
        {
            self.clipboard
                .read_texture_async(None::<&gio::Cancellable>, move |res| {
                    let Some(ui) = w.upgrade() else { return };
                    match res {
                        Ok(Some(tex)) => ui.set_content(Content::Image(tex)),
                        _ => ui.read_text(),
                    }
                });
        } else if deser.contains_type(glib::GString::static_type())
            || deser.contains_type(String::static_type())
            || mimes
                .iter()
                .any(|m| m.starts_with("text/") || m.contains("STRING"))
        {
            self.read_text();
        } else {
            self.set_content(Content::Empty);
            if !mimes.is_empty() {
                self.info
                    .set_text("No previewable content · select a format to inspect it");
            }
        }
    }

    fn read_text(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.clipboard
            .read_text_async(None::<&gio::Cancellable>, move |res| {
                let Some(ui) = w.upgrade() else { return };
                match res {
                    Ok(Some(t)) => ui.set_content(Content::Text(t.to_string())),
                    _ => ui.set_content(Content::Empty),
                }
            });
    }

    fn show_raw(self: &Rc<Self>, mime: String) {
        let clipboard = self.clipboard.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let res = async {
                let (stream, _) = clipboard
                    .read_future(&[mime.as_str()], glib::Priority::DEFAULT)
                    .await?;
                let mut data = Vec::new();
                loop {
                    let chunk = stream
                        .read_bytes_future(64 * 1024, glib::Priority::DEFAULT)
                        .await?;
                    if chunk.is_empty() {
                        break;
                    }
                    data.extend_from_slice(&chunk);
                    if data.len() >= RAW_LIMIT {
                        break;
                    }
                }
                let _ = stream.close_future(glib::Priority::DEFAULT).await;
                Ok::<_, glib::Error>(data)
            }
            .await;
            let Some(ui) = w.upgrade() else { return };
            match res {
                Ok(data) => {
                    let truncated = data.len() >= RAW_LIMIT;
                    let body = raw_body(&data, truncated);
                    ui.raw.set_text(&body);
                    ui.raw_title.set_text(&format!(
                        "{mime} · {}{}",
                        crate::tools::indexer::format_size(data.len() as u64),
                        if truncated { " (truncated)" } else { "" }
                    ));
                    ui.stack.set_visible_child_name("raw");
                }
                Err(e) => ui.toast(&format!("Cannot read {mime}: {}", e.message())),
            }
        });
    }

    fn upload(&self) {
        let content = self.content.borrow().clone();
        let ok = match content {
            Content::Empty => return,
            Content::Text(t) => crate::tools::host::with(|h| (h.upload_text)(t)),
            Content::Image(tex) => {
                let img = crate::tools::qr::texture_to_rgba(&tex);
                crate::tools::host::with(|h| (h.process_image)(img))
            }
            Content::Files(files) => crate::tools::host::with(|h| {
                for f in files {
                    (h.upload_file)(f);
                }
            }),
        };
        if ok.is_none() {
            self.toast("Uploading is not available");
        }
    }
}

fn format_row(name: &str, kind: Option<&str>) -> gtk::ListBoxRow {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    b.set_margin_start(8);
    b.set_margin_end(8);
    b.append(
        &gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .tooltip_text(name)
            .build(),
    );
    if let Some(k) = kind {
        b.append(
            &gtk::Label::builder()
                .label(k)
                .xalign(0.0)
                .css_classes(["dim-label", "caption"])
                .build(),
        );
    }
    let row = gtk::ListBoxRow::builder().child(&b).build();
    // GType rows can't be read as raw data.
    row.set_activatable(kind.is_none());
    row.set_selectable(kind.is_none());
    row.set_widget_name(name);
    row
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

fn text_view(buffer: &gtk::TextBuffer, monospace: bool) -> gtk::ScrolledWindow {
    let tv = gtk::TextView::builder()
        .buffer(buffer)
        .editable(false)
        .monospace(monospace)
        .wrap_mode(if monospace {
            gtk::WrapMode::None
        } else {
            gtk::WrapMode::WordChar
        })
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    gtk::ScrolledWindow::builder()
        .child(&tv)
        .vexpand(true)
        .hexpand(true)
        .build()
}

/// Open the clipboard viewer.
pub fn open_clipboard_viewer(app: &adw::Application) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Clipboard Viewer")
        .default_width(860)
        .default_height(560)
        .content(&view)
        .build();
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Refresh")
        .build();
    header.pack_start(&refresh);

    // No selection: a highlighted row would read as "showing this format" while the preview
    // is shown; the raw view names its format in its own title.
    let formats = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["navigation-sidebar"])
        .build();
    let side = gtk::Box::new(gtk::Orientation::Vertical, 6);
    side.append(
        &gtk::Label::builder()
            .label("Formats")
            .xalign(0.0)
            .css_classes(["heading"])
            .margin_start(8)
            .build(),
    );
    side.append(
        &gtk::Label::builder()
            .label("Click a format to see its raw data.")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .margin_start(8)
            .build(),
    );
    side.append(
        &gtk::ScrolledWindow::builder()
            .child(&formats)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    let show_content = gtk::Button::builder()
        .label("Show Preview")
        .tooltip_text("Back to the preview of the clipboard content")
        .sensitive(false)
        .build();
    side.append(&show_content);
    side.set_width_request(240);

    let stack = gtk::Stack::new();
    let empty = adw::StatusPage::builder()
        .icon_name("edit-paste-symbolic")
        .title("Clipboard is empty")
        .build();
    stack.add_named(&empty, Some("empty"));
    let text = gtk::TextBuffer::new(None);
    stack.add_named(&text_view(&text, false), Some("text"));
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::ScaleDown)
        .can_shrink(true)
        .build();
    stack.add_named(&picture, Some("image"));
    let files = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    stack.add_named(
        &gtk::ScrolledWindow::builder().child(&files).build(),
        Some("files"),
    );
    let raw = gtk::TextBuffer::new(None);
    let raw_title = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let raw_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    raw_box.append(&raw_title);
    raw_box.append(&text_view(&raw, true));
    stack.add_named(&raw_box, Some("raw"));
    let frame = gtk::Frame::new(None);
    frame.set_child(Some(&stack));
    frame.set_hexpand(true);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&side);
    content.append(&frame);
    toasts.set_child(Some(&content));

    let info = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let upload_content = adw::ButtonContent::builder()
        .icon_name("document-send-symbolic")
        .label("Upload clipboard content")
        .build();
    let upload = gtk::Button::builder()
        .child(&upload_content)
        .css_classes(["suggested-action"])
        .build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_margin_top(6);
    bar.set_margin_bottom(6);
    bar.set_margin_start(12);
    bar.set_margin_end(12);
    bar.append(&info);
    bar.append(&upload);
    view.add_bottom_bar(&bar);

    let clipboard = win.clipboard();
    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        clipboard: clipboard.clone(),
        formats: formats.clone(),
        stack,
        text,
        raw,
        raw_title,
        picture,
        files,
        info,
        upload: upload.clone(),
        content: RefCell::new(Content::Empty),
        mimes: RefCell::new(Vec::new()),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    // "Show Preview" only makes sense while raw data is on screen. Following the stack
    // avoids races with the asynchronous raw read and clipboard refreshes.
    {
        let b = show_content.downgrade();
        ui.stack.connect_visible_child_name_notify(move |st| {
            if let Some(b) = b.upgrade() {
                b.set_sensitive(st.visible_child_name().as_deref() == Some("raw"));
            }
        });
    }
    let w = weak.clone();
    refresh.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.refresh();
        }
    });
    let w = weak.clone();
    show_content.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            let c = ui.content.borrow().clone();
            ui.set_content(c);
        }
    });
    let w = weak.clone();
    formats.connect_row_activated(move |_, row| {
        if let Some(ui) = w.upgrade() {
            ui.show_raw(row.widget_name().to_string());
        }
    });
    let w = weak.clone();
    upload.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.upload();
        }
    });
    let w = weak.clone();
    let handler = clipboard.connect_changed(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.refresh();
        }
    });
    // The clipboard outlives the window: disconnect when the window goes away.
    let cb = clipboard.clone();
    let handler = RefCell::new(Some(handler));
    win.connect_destroy(move |_| {
        if let Some(h) = handler.borrow_mut().take() {
            cb.disconnect(h);
        }
    });

    ui.refresh();
    keep_alive(&win, ui);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_body_truncated_utf8() {
        let text = "aé€😀";
        let bytes = text.as_bytes();
        // cut inside the 4-byte emoji
        let cut = &bytes[..bytes.len() - 2];
        assert_eq!(raw_body(cut, true), "aé€");
        // not truncated: a broken tail really is binary
        assert!(raw_body(cut, false).starts_with("00000000"));
        assert_eq!(raw_body(bytes, false), text);
        // invalid bytes in the middle stay binary even when truncated
        assert!(raw_body(b"a\xffb", true).starts_with("00000000"));
    }

    #[test]
    fn hexdump_format() {
        let d = hexdump(b"Hello, World!\x00\x01\x02\xff");
        assert_eq!(
            d,
            "00000000  48 65 6c 6c 6f 2c 20 57  6f 72 6c 64 21 00 01 02  |Hello, World!...|\n\
             00000010  ff                                                |.|\n"
        );
        assert_eq!(hexdump(&[]), "");
    }
}
