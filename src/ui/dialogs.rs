//! Dialogs used by the task pipeline: quick task menu, after-capture / before-upload /
//! after-upload windows, file choosers, text input, drop target, auto capture.

use super::{parent_window, tool_window};
use crate::app::App;
use crate::config::{AfterCaptureTasks, AfterUploadTasks, TaskSettings};
use crate::upload::{Category, UploadResult};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn picture_for(img: &RgbaImage, max: i32) -> gtk::Picture {
    let thumb = crate::imgutil::thumbnail(img, max as u32 * 2, max as u32 * 2);
    let pic = gtk::Picture::for_paintable(&crate::imgutil::to_texture(&thumb));
    pic.set_content_fit(gtk::ContentFit::Contain);
    pic.set_size_request(max, max * 2 / 3);
    pic.add_css_class("thumb-frame");
    pic
}

/// ShareX "Quick task menu": choose what to do with the capture.
pub async fn quick_task_menu(app: &App) -> Option<AfterCaptureTasks> {
    let (win, view, _) = tool_window(&app.gtk, "What to do with the capture?", 360, 580);
    let (tx, rx) = async_channel::bounded::<Option<AfterCaptureTasks>>(1);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list.set_valign(gtk::Align::Start);
    let presets: Vec<(&str, &str, Vec<&str>)> = vec![
        ("Save", "document-save-symbolic", vec!["save_image_to_file"]),
        (
            "Copy",
            "edit-copy-symbolic",
            vec!["copy_image_to_clipboard"],
        ),
        (
            "Save and copy",
            "document-save-as-symbolic",
            vec!["save_image_to_file", "copy_image_to_clipboard"],
        ),
        (
            "Save and upload",
            "send-to-symbolic",
            vec!["save_image_to_file", "upload_image_to_host"],
        ),
        (
            "Annotate, save, copy",
            "document-edit-symbolic",
            vec![
                "annotate_image",
                "save_image_to_file",
                "copy_image_to_clipboard",
            ],
        ),
        (
            "Annotate, save, upload",
            "document-edit-symbolic",
            vec![
                "annotate_image",
                "save_image_to_file",
                "upload_image_to_host",
            ],
        ),
        ("Pin to screen", "view-pin-symbolic", vec!["pin_to_screen"]),
        (
            "Recognize text (OCR)",
            "insert-text-symbolic",
            vec!["do_ocr"],
        ),
        ("Scan QR code", "view-grid-symbolic", vec!["scan_qr_code"]),
    ];
    let mut rows = Vec::new();
    for (n, (label, icon, flags)) in presets.into_iter().enumerate() {
        let row = adw::ActionRow::builder()
            .title(label)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        // Number keys pick a row directly.
        let key = gtk::Label::new(Some(&(n + 1).to_string()));
        key.add_css_class("dim-label");
        key.add_css_class("numeric");
        row.add_suffix(&key);
        rows.push(row.clone());
        let tx = tx.clone();
        let w = win.downgrade();
        row.connect_activated(move |_| {
            let mut t = AfterCaptureTasks::default();
            for (id, _) in AfterCaptureTasks::LABELS {
                t.set(id, false);
            }
            for f in &flags {
                t.set(f, true);
            }
            let _ = tx.try_send(Some(t));
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        list.append(&row);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .build();
    list.set_margin_start(12);
    list.set_margin_end(12);
    list.set_margin_top(12);
    list.set_margin_bottom(12);
    view.set_content(Some(&scroll));
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        let n = key.to_unicode().and_then(|c| c.to_digit(10)).unwrap_or(0) as usize;
        match n.checked_sub(1).and_then(|i| rows.get(i)) {
            Some(row) => {
                WidgetExt::activate(row);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    win.add_controller(keys);
    win.connect_close_request(move |_| {
        let _ = tx.try_send(None);
        glib::Propagation::Proceed
    });
    win.present();
    rx.recv().await.ok().flatten()
}

/// Check-box list for a flags struct.
fn flag_group<F: Fn(&str) -> bool + 'static>(
    title: &str,
    labels: &'static [(&'static str, &'static str)],
    get: F,
) -> (
    adw::PreferencesGroup,
    Rc<std::cell::RefCell<Vec<(&'static str, gtk::CheckButton)>>>,
) {
    let group = adw::PreferencesGroup::builder().title(title).build();
    let checks = Rc::new(std::cell::RefCell::new(Vec::new()));
    for (id, label) in labels {
        let check = gtk::CheckButton::new();
        check.set_active(get(id));
        let row = adw::ActionRow::builder()
            .title(*label)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        group.add(&row);
        checks.borrow_mut().push((*id, check));
    }
    (group, checks)
}

/// ShareX "After capture" window: preview + choose tasks before continuing.
pub async fn after_capture_window(
    app: &App,
    img: &RgbaImage,
    settings: TaskSettings,
) -> Option<TaskSettings> {
    let (win, view, header) = tool_window(&app.gtk, "After capture", 520, 720);
    let (tx, rx) = async_channel::bounded::<Option<TaskSettings>>(1);
    let page = adw::PreferencesPage::new();
    let preview = adw::PreferencesGroup::new();
    preview.add(&picture_for(img, 460));
    page.add(&preview);
    let ac = settings.after_capture.clone();
    let (g1, checks1) = flag_group(
        "After capture tasks",
        AfterCaptureTasks::LABELS,
        move |id| ac.get(id),
    );
    let au = settings.after_upload.clone();
    let (g2, checks2) = flag_group("After upload tasks", AfterUploadTasks::LABELS, move |id| {
        au.get(id)
    });
    // The window itself must not reopen.
    for (id, c) in checks1.borrow().iter() {
        if *id == "show_after_capture_window" {
            c.set_active(false);
            if let Some(row) = c.ancestor(adw::ActionRow::static_type()) {
                row.set_visible(false);
            }
        }
    }
    page.add(&g1);
    page.add(&g2);
    view.set_content(Some(&page));
    let go = gtk::Button::with_label("Continue");
    go.add_css_class("suggested-action");
    header.pack_end(&go);
    {
        let tx = tx.clone();
        let w = win.downgrade();
        go.connect_clicked(move |_| {
            let mut s = settings.clone();
            for (id, c) in checks1.borrow().iter() {
                s.after_capture.set(id, c.is_active());
            }
            for (id, c) in checks2.borrow().iter() {
                s.after_upload.set(id, c.is_active());
            }
            let _ = tx.try_send(Some(s));
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    win.connect_close_request(move |_| {
        let _ = tx.try_send(None);
        glib::Propagation::Proceed
    });
    win.present();
    rx.recv().await.ok().flatten()
}

/// Confirm an upload (ShareX "Before upload" window). `host` is the destination's display
/// name. When the upload is bound to fail (the host is not set up and nothing else can take
/// over), the dialog offers to open Destinations instead of uploading.
pub async fn before_upload(
    app: &App,
    name: &str,
    host: &str,
    will_fail: bool,
    img: Option<&RgbaImage>,
) -> bool {
    let (heading, body) = if !will_fail {
        (
            "Upload?".to_string(),
            format!("Upload \"{name}\" to {host}?"),
        )
    } else {
        (
            format!("{host} Is Not Set Up"),
            format!("Uploading \"{name}\" will fail until {host} is set up in Destinations."),
        )
    };
    let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
    if let Some(img) = img {
        dialog.set_extra_child(Some(&picture_for(img, 320)));
    }
    if !will_fail {
        dialog.add_responses(&[("cancel", "Cancel"), ("upload", "Upload")]);
        dialog.set_response_appearance("upload", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("upload"));
    } else {
        dialog.add_responses(&[("cancel", "Cancel"), ("setup", "Open Destinations")]);
        dialog.set_response_appearance("setup", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("setup"));
    }
    dialog.set_close_response("cancel");
    match dialog
        .choose_future(parent_window().as_ref())
        .await
        .as_str()
    {
        "upload" => true,
        "setup" => {
            crate::ui::destinations::open(app);
            false
        }
        _ => false,
    }
}

/// ShareX "After upload" window: links with copy/open buttons and QR code.
pub fn after_upload_window(app: &App, r: &UploadResult, file: Option<&Path>) {
    let (win, view, _) = tool_window(&app.gtk, "Upload completed", 560, 640);
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder().title("Links").build();
    let mut entries: Vec<(&str, String)> = vec![
        ("URL", r.url.clone()),
        ("Shortened URL", r.shortened_url.clone()),
        ("Thumbnail URL", r.thumbnail_url.clone()),
        ("Deletion URL", r.deletion_url.clone()),
    ];
    if let Some(f) = file {
        entries.push(("File path", f.to_string_lossy().into_owned()));
    }
    let url = r.best_url().to_string();
    for (label, value) in entries.into_iter().filter(|(_, v)| !v.is_empty()) {
        let row = adw::ActionRow::builder()
            .title(label)
            // Rows render markup; URLs and paths may contain `&` or `<`.
            .subtitle(glib::markup_escape_text(&value).as_str())
            .subtitle_selectable(true)
            .build();
        let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
        copy.set_valign(gtk::Align::Center);
        copy.add_css_class("flat");
        copy.set_tooltip_text(Some("Copy"));
        let v = value.clone();
        copy.connect_clicked(move |b| {
            crate::clipboard::set_text(&v);
            copied_feedback(b);
        });
        let open = gtk::Button::from_icon_name("adw-external-link-symbolic");
        open.set_valign(gtk::Align::Center);
        open.add_css_class("flat");
        open.set_tooltip_text(Some("Open"));
        let v = value.clone();
        let is_path = label == "File path";
        open.connect_clicked(move |_| {
            if is_path {
                crate::notify::open_uri(&v);
            } else {
                crate::notify::open_url(&v);
            }
        });
        row.add_suffix(&copy);
        row.add_suffix(&open);
        group.add(&row);
    }
    page.add(&group);
    if !url.is_empty()
        && let Ok(qr) = qr_image(&url)
    {
        let g = adw::PreferencesGroup::builder().title("QR code").build();
        let pic = gtk::Picture::for_paintable(&crate::imgutil::to_texture(&qr));
        pic.set_size_request(180, 180);
        pic.set_content_fit(gtk::ContentFit::Contain);
        g.add(&pic);
        page.add(&g);
    }
    view.set_content(Some(&page));
    win.present();
}

/// Briefly turn a copy button into a check mark, so the click visibly did something.
pub fn copied_feedback(b: &gtk::Button) {
    b.set_icon_name("object-select-symbolic");
    b.set_tooltip_text(Some("Copied"));
    let w = b.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
        if let Some(b) = w.upgrade() {
            b.set_icon_name("edit-copy-symbolic");
            b.set_tooltip_text(Some("Copy"));
        }
    });
}

fn qr_image(text: &str) -> anyhow::Result<RgbaImage> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    let w = code.width();
    let colors = code.to_colors();
    let scale = 6u32;
    let border = 4u32;
    let size = (w as u32 + border * 2) * scale;
    Ok(RgbaImage::from_fn(size, size, |x, y| {
        let (cx, cy) = (x / scale, y / scale);
        let dark = cx >= border
            && cy >= border
            && cx - border < w as u32
            && cy - border < w as u32
            && colors[((cy - border) * w as u32 + (cx - border)) as usize] == qrcode::Color::Dark;
        if dark {
            image::Rgba([0, 0, 0, 255])
        } else {
            image::Rgba([255, 255, 255, 255])
        }
    }))
}

pub fn print_image(app: &App, img: &RgbaImage) {
    let op = gtk::PrintOperation::new();
    op.set_n_pages(1);
    op.set_embed_page_setup(true);
    let surface = crate::imgutil::to_surface(img);
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    op.connect_draw_page(move |_, ctx, _| {
        let cr = ctx.cairo_context();
        let (pw, ph) = (ctx.width(), ctx.height());
        let s = (pw / iw).min(ph / ih).min(1.0);
        cr.scale(s, s);
        let _ = cr.set_source_surface(&surface, 0.0, 0.0);
        let _ = cr.paint();
    });
    let parent = parent_window();
    let _ = app;
    if let Err(e) = op.run(gtk::PrintOperationAction::PrintDialog, parent.as_ref()) {
        crate::notify::error("Printing failed", &e.to_string());
    }
}

fn image_filter() -> gtk::FileFilter {
    let f = gtk::FileFilter::new();
    f.set_name(Some("Images"));
    f.add_mime_type("image/*");
    f
}

pub async fn save_file_dialog(_app: &App, suggested: &str) -> Option<PathBuf> {
    let d = gtk::FileDialog::builder()
        .title("Save as")
        .initial_name(suggested)
        .modal(true)
        .build();
    d.save_future(parent_window().as_ref())
        .await
        .ok()
        .and_then(|f| f.path())
}

pub async fn open_file_dialog(_app: &App, title: &str, images: bool) -> Option<PathBuf> {
    let d = gtk::FileDialog::builder().title(title).modal(true).build();
    if images {
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&image_filter());
        d.set_filters(Some(&filters));
    }
    d.open_future(parent_window().as_ref())
        .await
        .ok()
        .and_then(|f| f.path())
}

pub async fn open_files_dialog(_app: &App, title: &str) -> Vec<PathBuf> {
    let d = gtk::FileDialog::builder().title(title).modal(true).build();
    match d.open_multiple_future(parent_window().as_ref()).await {
        Ok(list) => (0..list.n_items())
            .filter_map(|i| list.item(i).and_downcast::<gio::File>()?.path())
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub async fn open_folder_dialog(_app: &App, title: &str) -> Option<PathBuf> {
    let d = gtk::FileDialog::builder().title(title).modal(true).build();
    d.select_folder_future(parent_window().as_ref())
        .await
        .ok()
        .and_then(|f| f.path())
}

/// Ask for text (single line or multi-line).
/// Ask for a text (`multiline`) or a single line. `action` labels the confirm button and
/// `field` names the single-line field. Returns `None` when the window is closed.
/// `subtitle` names where the text goes (empty for none). In the multi-line variant `field` is
/// the placeholder shown while the text is empty.
pub async fn text_input(
    app: &App,
    title: &str,
    subtitle: &str,
    action: &str,
    field: &str,
    initial: &str,
    multiline: bool,
) -> Option<String> {
    let (win, view, header) = tool_window(&app.gtk, title, 520, if multiline { 420 } else { 120 });
    if !subtitle.is_empty() {
        header.set_title_widget(Some(&adw::WindowTitle::new(title, subtitle)));
    }
    let (tx, rx) = async_channel::bounded::<Option<String>>(1);
    let ok = gtk::Button::with_label(action);
    ok.add_css_class("suggested-action");
    ok.set_sensitive(!initial.trim().is_empty());
    header.pack_end(&ok);

    let get_text: Rc<dyn Fn() -> String> = if multiline {
        let tv = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .monospace(true)
            .top_margin(12)
            .bottom_margin(12)
            .left_margin(12)
            .right_margin(12)
            .build();
        tv.buffer().set_text(initial);
        // GtkTextView has no placeholder of its own.
        let placeholder = gtk::Label::builder()
            .label(field)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_start(12)
            .margin_top(12)
            .can_target(false)
            .visible(initial.is_empty())
            .build();
        placeholder.add_css_class("dim-label");
        let okc = ok.downgrade();
        let ph = placeholder.downgrade();
        tv.buffer().connect_changed(move |b| {
            // Same rule as the initial state: whitespace alone is nothing to upload.
            let text = b.text(&b.start_iter(), &b.end_iter(), false);
            if let Some(ok) = okc.upgrade() {
                ok.set_sensitive(!text.trim().is_empty());
            }
            if let Some(ph) = ph.upgrade() {
                ph.set_visible(text.is_empty());
            }
        });
        let sc = gtk::ScrolledWindow::builder()
            .child(&tv)
            .vexpand(true)
            .build();
        let overlay = gtk::Overlay::builder().child(&sc).build();
        overlay.add_overlay(&placeholder);
        view.set_content(Some(&overlay));
        tv.grab_focus();
        Rc::new(move || {
            let b = tv.buffer();
            b.text(&b.start_iter(), &b.end_iter(), false).to_string()
        })
    } else {
        let entry = adw::EntryRow::builder().title(field).text(initial).build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .valign(gtk::Align::Start)
            .build();
        list.add_css_class("boxed-list");
        list.append(&entry);
        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .child(&list)
            .build();
        view.set_content(Some(&clamp));
        let okc = ok.downgrade();
        entry.connect_changed(move |e| {
            if let Some(ok) = okc.upgrade() {
                ok.set_sensitive(!e.text().trim().is_empty());
            }
        });
        let okc = ok.clone();
        entry.connect_entry_activated(move |_| {
            if okc.is_sensitive() {
                okc.emit_clicked();
            }
        });
        entry.grab_focus();
        Rc::new(move || entry.text().to_string())
    };
    {
        let tx = tx.clone();
        let w = win.downgrade();
        ok.connect_clicked(move |_| {
            let _ = tx.try_send(Some(get_text()));
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    win.connect_close_request(move |_| {
        let _ = tx.try_send(None);
        glib::Propagation::Proceed
    });
    win.present();
    rx.recv().await.ok().flatten()
}

/// ShareX "Drag and drop upload" window.
pub fn drop_window(app: &App, settings: TaskSettings) {
    let (win, view, _) = tool_window(&app.gtk, "Drop files to upload", 340, 320);
    let status = adw::StatusPage::builder()
        .icon_name("folder-download-symbolic")
        .title("Drop Here")
        .description("Files, images, text or URLs")
        .build();
    // The full-size status page does not fit a window this small.
    status.add_css_class("compact");
    view.set_content(Some(&status));
    let target = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    target.set_types(&[
        gdk::FileList::static_type(),
        gdk::Texture::static_type(),
        String::static_type(),
    ]);
    target.connect_drop(move |_, value, _, _| {
        let s = settings.clone();
        if let Ok(files) = value.get::<gdk::FileList>() {
            let paths: Vec<PathBuf> = files.files().iter().filter_map(|f| f.path()).collect();
            crate::task::glib_spawn(async move {
                for p in paths {
                    if p.is_dir() {
                        crate::task::upload_folder(p, s.clone()).await;
                    } else {
                        crate::task::upload_file(p, s.clone()).await;
                    }
                }
            });
            return true;
        }
        if let Ok(tex) = value.get::<gdk::Texture>() {
            let mut s = s;
            s.after_capture.upload_image_to_host = true;
            crate::task::glib_spawn(crate::task::process_image(
                crate::imgutil::from_texture(&tex),
                s,
                None,
            ));
            return true;
        }
        if let Ok(text) = value.get::<String>() {
            let t = text.trim().to_string();
            if t.starts_with("http") {
                crate::task::glib_spawn(crate::task::upload_from_url(t, s));
            } else {
                crate::task::glib_spawn(crate::task::upload_text(text, s));
            }
            return true;
        }
        false
    });
    status.add_controller(target);
    win.present();
}

/// Floating "Done" control for scrolling capture. Returns the stop flag and the window (hidden
/// while a frame is captured, since it may overlap the scrolling area).
pub fn scrolling_controls(app: &App, auto: bool) -> (Rc<Cell<bool>>, gtk::Window) {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    let stop = Rc::new(Cell::new(false));
    let win = gtk::Window::builder()
        .application(&app.gtk)
        .decorated(false)
        .build();
    if gtk4_layer_shell::is_supported() {
        // Transparent window; the rounded bar inside carries the background.
        win.add_css_class("ws-floating-toolbar");
        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_namespace(Some("waylandshot-scrolling"));
        win.set_keyboard_mode(KeyboardMode::None);
        win.set_anchor(Edge::Bottom, true);
        win.set_margin(Edge::Bottom, 24);
    } else {
        win.set_title(Some("WaylandShot scrolling capture"));
        win.set_resizable(false);
    }
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bx.add_css_class("osd");
    bx.add_css_class("ws-floating-bar");
    bx.append(&gtk::Label::new(Some(if auto {
        "Scrolling capture…"
    } else {
        "Scroll the content, then press Done"
    })));
    let done = gtk::Button::with_label("Done");
    done.add_css_class("suggested-action");
    bx.append(&done);
    win.set_child(Some(&bx));
    {
        let stop = stop.clone();
        let w = win.downgrade();
        done.connect_clicked(move |_| {
            stop.set(true);
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    {
        let stop = stop.clone();
        let w = win.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
            if stop.get() {
                if let Some(w) = w.upgrade() {
                    w.close();
                }
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
    win.present();
    (stop, win)
}

/// Auto capture settings: (interval secs, use region, repeat).
pub async fn auto_capture_dialog(app: &App, settings: &TaskSettings) -> Option<(f64, bool, bool)> {
    let (win, view, header) = tool_window(&app.gtk, "Auto capture", 420, 300);
    let (tx, rx) = async_channel::bounded::<Option<(f64, bool, bool)>>(1);
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::new();
    let interval = adw::SpinRow::with_range(1.0, 86400.0, 1.0);
    interval.set_title("Interval (seconds)");
    interval.set_value(settings.capture.auto_capture_interval_secs);
    let region = adw::SwitchRow::builder()
        .title("Capture a region")
        .subtitle("Otherwise the whole screen")
        .build();
    let repeat = adw::SwitchRow::builder()
        .title("Repeat")
        .active(settings.capture.auto_capture_repeat)
        .build();
    g.add(&interval);
    g.add(&region);
    g.add(&repeat);
    page.add(&g);
    view.set_content(Some(&page));
    let start = gtk::Button::with_label("Start");
    start.add_css_class("suggested-action");
    header.pack_end(&start);
    {
        let tx = tx.clone();
        let w = win.downgrade();
        start.connect_clicked(move |_| {
            let _ = tx.try_send(Some((
                interval.value(),
                region.is_active(),
                repeat.is_active(),
            )));
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    win.connect_close_request(move |_| {
        let _ = tx.try_send(None);
        glib::Propagation::Proceed
    });
    win.present();
    rx.recv().await.ok().flatten()
}

/// Show a long text (e.g. an uploader response) in a window.
pub fn show_text(app: &App, title: &str, text: &str) {
    let (win, view, _) = tool_window(&app.gtk, title, 640, 480);
    let tv = gtk::TextView::builder()
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .left_margin(8)
        .build();
    tv.buffer().set_text(text);
    view.set_content(Some(&gtk::ScrolledWindow::builder().child(&tv).build()));
    win.present();
}

#[allow(dead_code)]
pub fn category_icon(c: Category) -> &'static str {
    match c {
        Category::Image => "image-x-generic-symbolic",
        Category::Text => "text-x-generic-symbolic",
        Category::File => "folder-documents-symbolic",
        Category::UrlShortener => "insert-link-symbolic",
        Category::UrlSharing => "mail-forward-symbolic",
    }
}
