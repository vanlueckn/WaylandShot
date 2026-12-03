//! Main window (ShareX layout): menu sidebar on the left, task list / thumbnails on the right.

use crate::app::{App, app};
use crate::config::{AfterCaptureTasks, AfterUploadTasks, Job};
use crate::task::{TaskRef, TaskStatus};
use crate::upload::Category;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

struct Card {
    root: gtk::FlowBoxChild,
    picture: gtk::Picture,
    title: gtk::Label,
    subtitle: gtk::Label,
    progress: gtk::ProgressBar,
    /// What the picture currently shows, so progress updates do not rebuild the texture.
    shown: Cell<Option<ThumbKey>>,
}

/// Identifies the card picture's content: a category icon or a particular thumbnail image.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ThumbKey {
    Icon(&'static str),
    Image {
        ptr: usize,
        width: u32,
        height: u32,
        sample: u64,
    },
}

fn thumb_key(t: &crate::task::TaskInfo) -> ThumbKey {
    match &t.thumbnail {
        Some(img) => {
            // Cheap fingerprint: buffer address, size and a strided sample of the pixels.
            let raw = img.as_raw();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            let step = (raw.len() / 64).max(1);
            for b in raw.iter().step_by(step) {
                std::hash::Hash::hash(b, &mut h);
            }
            ThumbKey::Image {
                ptr: raw.as_ptr() as usize,
                width: img.width(),
                height: img.height(),
                sample: std::hash::Hasher::finish(&h),
            }
        }
        None => ThumbKey::Icon(crate::ui::dialogs::category_icon(t.kind)),
    }
}

/// Icon and label of a sidebar entry; entries that open a menu get a trailing arrow.
fn sidebar_entry(label: &str, icon: &str, submenu: bool) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&gtk::Image::from_icon_name(icon));
    let l = gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    b.append(&l);
    if submenu {
        let arrow = gtk::Image::from_icon_name("go-next-symbolic");
        arrow.add_css_class("dim-label");
        b.append(&arrow);
    }
    b
}

/// Popover with a vertical list of entries, rebuilt each time it opens (to reflect state).
fn menu_button(
    label: &str,
    icon: &str,
    build: impl Fn(&gtk::Popover) -> gtk::Widget + 'static,
) -> gtk::MenuButton {
    let content = sidebar_entry(label, icon, true);
    let popover = gtk::Popover::new();
    popover.set_position(gtk::PositionType::Right);
    popover.add_css_class("menu");
    let mb = gtk::MenuButton::builder()
        .child(&content)
        .popover(&popover)
        .build();
    mb.add_css_class("flat");
    let build = Rc::new(build);
    popover.connect_show(move |p| {
        let child = build(p);
        let sc = gtk::ScrolledWindow::builder()
            .child(&child)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(700)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        p.set_child(Some(&sc));
    });
    mb
}

fn item_button(label: &str, popover: &gtk::Popover, f: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("flat");
    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
        l.set_xalign(0.0);
    }
    let p = popover.downgrade();
    b.connect_clicked(move |_| {
        if let Some(p) = p.upgrade() {
            p.popdown();
        }
        f();
    });
    b
}

fn vbox() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 0)
}

fn jobs_menu(categories: &'static [&'static str]) -> impl Fn(&gtk::Popover) -> gtk::Widget {
    move |p| {
        let b = vbox();
        for (i, cat) in categories.iter().enumerate() {
            if i > 0 {
                b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            for job in Job::ALL.iter().filter(|j| j.category() == *cat) {
                let job = *job;
                b.append(&item_button(job.label(), p, move || {
                    app().run_job(job, vec![])
                }));
            }
        }
        b.upcast()
    }
}

fn check_list(
    labels: &'static [(&'static str, &'static str)],
    get: impl Fn(&str) -> bool,
    set: impl Fn(&str, bool) + 'static,
) -> gtk::Widget {
    let b = vbox();
    let set = Rc::new(set);
    for (id, label) in labels {
        let c = gtk::CheckButton::with_label(label);
        c.set_active(get(id));
        c.set_margin_start(6);
        c.set_margin_end(6);
        let set = set.clone();
        let id: &'static str = id;
        c.connect_toggled(move |c| set(id, c.is_active()));
        b.append(&c);
    }
    b.upcast()
}

fn destinations_menu(p: &gtk::Popover) -> gtk::Widget {
    let b = vbox();
    let a = app();
    for cat in Category::ALL {
        let cat = *cat;
        let list = crate::upload::destinations_for(cat, &a.config.borrow().uploaders);
        let current = {
            let cfg = a.config.borrow();
            let d = &cfg.app.default_task.destinations;
            match cat {
                Category::Image => d.image.clone(),
                Category::Text => d.text.clone(),
                Category::File => d.file.clone(),
                Category::UrlShortener => d.url_shortener.clone(),
                Category::UrlSharing => d.url_sharing.clone(),
            }
        };
        let names: Vec<&str> = list.iter().map(|(_, n)| n.as_str()).collect();
        let dd = gtk::DropDown::from_strings(&names);
        dd.set_expression(Some(crate::ui::string_expression()));
        dd.set_enable_search(true);
        if let Some(i) = list.iter().position(|(id, _)| *id == current) {
            dd.set_selected(i as u32);
        }
        let ids: Vec<String> = list.iter().map(|(id, _)| id.clone()).collect();
        dd.connect_selected_notify(move |dd| {
            let Some(id) = ids.get(dd.selected() as usize).cloned() else {
                return;
            };
            let a = app();
            {
                let mut cfg = a.config.borrow_mut();
                let d = &mut cfg.app.default_task.destinations;
                match cat {
                    Category::Image => d.image = id,
                    Category::Text => d.text = id,
                    Category::File => d.file = id,
                    Category::UrlShortener => d.url_shortener = id,
                    Category::UrlSharing => d.url_sharing = id,
                }
            }
            a.save_config();
        });
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_start(8);
        row.set_margin_end(8);
        row.set_margin_top(4);
        let l = gtk::Label::new(Some(cat.label()));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        l.set_width_chars(20);
        row.append(&l);
        row.append(&dd);
        b.append(&row);
    }
    b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    b.append(&item_button("Destination settings…", p, || {
        crate::ui::destinations::open(&app())
    }));
    b.append(&item_button("Custom uploader settings…", p, || {
        crate::ui::destinations::open_custom(&app())
    }));
    b.upcast()
}

fn section_heading(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).build();
    l.add_css_class("heading");
    l.add_css_class("dim-label");
    l.add_css_class("sidebar-heading");
    l
}

/// Primary menu: settings, history and about live here, the sidebar keeps the actions.
fn primary_menu(win: &adw::ApplicationWindow) -> gtk::MenuButton {
    let entries: [(&str, fn()); 8] = [
        ("preferences", || {
            crate::ui::settings::open_app_settings(&app())
        }),
        ("task-settings", || {
            crate::ui::settings::open_task_settings(&app(), None)
        }),
        ("hotkeys", || crate::ui::hotkeys::open(&app())),
        ("history", || crate::ui::history::open(&app(), false)),
        ("image-history", || crate::ui::history::open(&app(), true)),
        ("screenshots-folder", || {
            app().run_job(Job::OpenScreenshotsFolder, vec![])
        }),
        ("donate", || {
            crate::notify::open_url(crate::config::DONATE_URL)
        }),
        ("about", || about(&app())),
    ];
    for (name, f) in entries {
        let action = gtk::gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        win.add_action(&action);
    }
    if let Some(gtk_app) = win.application() {
        gtk_app.set_accels_for_action("win.preferences", &["<Control>comma"]);
        gtk_app.set_accels_for_action("win.history", &["<Control>h"]);
    }
    let menu = gtk::gio::Menu::new();
    let settings = gtk::gio::Menu::new();
    settings.append(Some("_Preferences"), Some("win.preferences"));
    settings.append(Some("_Task Settings"), Some("win.task-settings"));
    settings.append(Some("_Hotkeys"), Some("win.hotkeys"));
    menu.append_section(None, &settings);
    let open = gtk::gio::Menu::new();
    open.append(Some("_History"), Some("win.history"));
    open.append(Some("_Image History"), Some("win.image-history"));
    open.append(Some("_Screenshots Folder"), Some("win.screenshots-folder"));
    menu.append_section(None, &open);
    let about = gtk::gio::Menu::new();
    about.append(Some("_Support on Ko-fi"), Some("win.donate"));
    about.append(
        Some(&format!("_About {}", crate::config::APP_NAME)),
        Some("win.about"),
    );
    menu.append_section(None, &about);
    gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .tooltip_text("Main Menu")
        .build()
}

fn sidebar(a: &App) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.add_css_class("sidebar-menu");
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    b.set_margin_start(6);
    b.set_margin_end(6);
    b.append(&section_heading("Actions"));
    b.append(&menu_button(
        "Capture",
        "camera-photo-symbolic",
        jobs_menu(&["Screen capture", "Screen record"]),
    ));
    b.append(&menu_button(
        "Upload",
        "send-to-symbolic",
        jobs_menu(&["Upload"]),
    ));
    b.append(&menu_button(
        "Workflows",
        "media-playlist-repeat-symbolic",
        |p| {
            let b = vbox();
            let a = app();
            let list: Vec<String> = a
                .config
                .borrow()
                .hotkeys
                .hotkeys
                .iter()
                .map(|h| {
                    if h.trigger.is_empty() {
                        h.display_name()
                    } else {
                        format!("{}    ({})", h.display_name(), h.trigger)
                    }
                })
                .collect();
            for (i, name) in list.iter().enumerate() {
                b.append(&item_button(name, p, move || app().run_workflow(i)));
            }
            if list.is_empty() {
                b.append(&gtk::Label::new(Some("No workflows")));
            }
            b.upcast()
        },
    ));
    b.append(&menu_button(
        "Tools",
        "applications-utilities-symbolic",
        jobs_menu(&["Tools"]),
    ));
    b.append(&section_heading("Defaults"));
    b.append(&menu_button(
        "After capture tasks",
        "checkbox-checked-symbolic",
        |_| {
            let a = app();
            let cur = a.config.borrow().app.default_task.after_capture.clone();
            check_list(
                AfterCaptureTasks::LABELS,
                move |id| cur.get(id),
                |id, v| {
                    let a = app();
                    a.config
                        .borrow_mut()
                        .app
                        .default_task
                        .after_capture
                        .set(id, v);
                    a.save_config();
                },
            )
        },
    ));
    b.append(&menu_button(
        "After upload tasks",
        "document-send-symbolic",
        |_| {
            let a = app();
            let cur = a.config.borrow().app.default_task.after_upload.clone();
            check_list(
                AfterUploadTasks::LABELS,
                move |id| cur.get(id),
                |id, v| {
                    let a = app();
                    a.config
                        .borrow_mut()
                        .app
                        .default_task
                        .after_upload
                        .set(id, v);
                    a.save_config();
                },
            )
        },
    ));
    b.append(&menu_button(
        "Destinations",
        "network-server-symbolic",
        destinations_menu,
    ));
    let _ = a;
    gtk::ScrolledWindow::builder()
        .child(&b)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
        .upcast()
}

fn about(_a: &App) {
    let about = adw::AboutDialog::builder()
        .application_name(crate::config::APP_NAME)
        .application_icon(crate::config::app_icon_name())
        .version(env!("CARGO_PKG_VERSION"))
        .comments(
            "Screen capture, file sharing and productivity tool for Wayland, inspired by ShareX.",
        )
        .license_type(gtk::License::MitX11)
        .website(crate::config::WEBSITE_URL)
        .issue_url(crate::config::ISSUES_URL)
        .build();
    about.add_link("Support on Ko-fi", crate::config::DONATE_URL);
    about.present(crate::ui::parent_window().as_ref());
}

fn status_text(t: &crate::task::TaskInfo) -> String {
    match t.status {
        TaskStatus::Completed => {
            let url = t.result.best_url();
            if !url.is_empty() {
                url.to_string()
            } else if let Some(p) = &t.file_path {
                p.to_string_lossy().into_owned()
            } else {
                "Done".into()
            }
        }
        TaskStatus::Failed => format!("Error: {}", t.error),
        TaskStatus::Uploading => format!("Uploading to {} – {:.0}%", t.host, t.progress * 100.0),
        s => s.label().to_string(),
    }
}

fn update_card(card: &Card, t: &crate::task::TaskInfo) {
    card.title.set_text(&t.name);
    let status = status_text(t);
    card.subtitle.set_text(&status);
    card.subtitle.set_tooltip_text(Some(&status));
    card.subtitle.remove_css_class("task-status-error");
    card.subtitle.remove_css_class("task-status-done");
    match t.status {
        TaskStatus::Failed => card.subtitle.add_css_class("task-status-error"),
        TaskStatus::Completed => card.subtitle.add_css_class("task-status-done"),
        _ => {}
    }
    card.progress.set_visible(matches!(
        t.status,
        TaskStatus::Uploading | TaskStatus::Working
    ));
    card.progress.set_fraction(t.progress);
    let key = thumb_key(t);
    if card.shown.get() == Some(key) {
        return;
    }
    card.shown.set(Some(key));
    match (&t.thumbnail, key) {
        (Some(th), _) => card
            .picture
            .set_paintable(Some(&crate::imgutil::to_texture(th))),
        (None, ThumbKey::Icon(icon)) => {
            let Some(display) = gdk::Display::default() else {
                return;
            };
            let paintable = gtk::IconTheme::for_display(&display).lookup_icon(
                icon,
                &[],
                64,
                1,
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            );
            card.picture.set_paintable(Some(&paintable));
        }
        (None, ThumbKey::Image { .. }) => {}
    }
}

/// Show a toast in the main window that contains `w`.
fn toast_near(w: &gtk::Widget, msg: &str) {
    if let Some(overlay) = w
        .ancestor(adw::ToastOverlay::static_type())
        .and_downcast::<adw::ToastOverlay>()
    {
        overlay.add_toast(
            adw::Toast::builder()
                .title(glib::markup_escape_text(msg).as_str())
                .timeout(5)
                .build(),
        );
    }
}

/// Ask before deleting a task's file; afterwards the card no longer offers the file.
fn confirm_delete_file(task: &TaskRef, file: PathBuf, anchor: &gtk::Widget) {
    let dialog = adw::AlertDialog::new(
        Some("Delete file?"),
        Some(&format!(
            "\"{}\" will be deleted permanently.",
            file.display()
        )),
    );
    dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let task = task.clone();
    // The toast goes to the window's overlay; the card itself may be gone by then.
    let overlay = anchor
        .ancestor(adw::ToastOverlay::static_type())
        .map(|w| w.downgrade());
    dialog.connect_response(None, move |_, resp| {
        if resp != "delete" {
            return;
        }
        let toast_widget = overlay.as_ref().and_then(|w| w.upgrade());
        match std::fs::remove_file(&file) {
            Ok(()) => {
                let changed = {
                    let mut t = task.borrow_mut();
                    if t.file_path.as_deref() == Some(file.as_path()) {
                        t.file_path = None;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    app().task_changed(&task);
                }
                if let Some(w) = toast_widget {
                    toast_near(&w, "File deleted");
                }
            }
            Err(e) => match toast_widget {
                Some(w) => toast_near(&w, &format!("Deleting {} failed: {e}", file.display())),
                None => crate::notify::error("Deleting the file failed", &e.to_string()),
            },
        }
    });
    dialog.present(Some(anchor));
}

fn context_menu(task: &TaskRef, anchor: &gtk::Widget, x: f64, y: f64) {
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    popover.set_has_arrow(false);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.add_css_class("menu");
    let b = vbox();
    let t = task.borrow();
    let r = t.result.clone();
    let file = t.file_path.clone();
    let add = |label: &str, f: Box<dyn Fn()>| {
        b.append(&item_button(label, &popover, f));
    };
    if !r.url.is_empty() {
        let u = r.best_url().to_string();
        add("Open URL", Box::new(move || crate::notify::open_url(&u)));
        let u = r.url.clone();
        add("Copy URL", Box::new(move || crate::clipboard::set_text(&u)));
        if !r.shortened_url.is_empty() {
            let u = r.shortened_url.clone();
            add(
                "Copy shortened URL",
                Box::new(move || crate::clipboard::set_text(&u)),
            );
        }
        if !r.thumbnail_url.is_empty() {
            let u = r.thumbnail_url.clone();
            add(
                "Copy thumbnail URL",
                Box::new(move || crate::clipboard::set_text(&u)),
            );
        }
        if !r.deletion_url.is_empty() {
            let u = r.deletion_url.clone();
            add(
                "Copy deletion URL",
                Box::new(move || crate::clipboard::set_text(&u)),
            );
            let u = r.deletion_url.clone();
            add(
                "Open deletion URL",
                Box::new(move || crate::notify::open_url(&u)),
            );
        }
        let u = r.best_url().to_string();
        add(
            "Show QR code",
            Box::new(move || crate::tools::qr::open_qr_window(&app().gtk, Some(u.clone()))),
        );
        let u = r.best_url().to_string();
        add(
            "Shorten URL",
            Box::new(move || {
                let s = app().config.borrow().app.default_task.clone();
                crate::task::glib_spawn(crate::task::shorten_url(u.clone(), s));
            }),
        );
    }
    if let Some(f) = file.clone().filter(|f| f.exists()) {
        let p = f.clone();
        add(
            "Open file",
            Box::new(move || crate::notify::open_uri(&p.to_string_lossy())),
        );
        let p = f.clone();
        add(
            "Show in folder",
            Box::new(move || crate::notify::show_in_folder(&p)),
        );
        let p = f.clone();
        add(
            "Copy file",
            Box::new(move || crate::clipboard::set_file(&p)),
        );
        let p = f.clone();
        add(
            "Copy file path",
            Box::new(move || crate::clipboard::set_text(&p.to_string_lossy())),
        );
        if t.kind == Category::Image {
            let p = f.clone();
            add(
                "Copy image",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        crate::clipboard::set_image(&i.to_rgba8());
                    }
                }),
            );
            let p = f.clone();
            add(
                "Edit image…",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        let s = app().config.borrow().app.default_task.clone();
                        crate::jobs::open_editor_task(i.to_rgba8(), Some(p.clone()), s);
                    }
                }),
            );
            let p = f.clone();
            add(
                "Pin to screen",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        crate::tools::pin::pin_image(&app().gtk, i.to_rgba8());
                    }
                }),
            );
        }
        let p = f.clone();
        add(
            "Upload",
            Box::new(move || {
                let s = app().config.borrow().app.default_task.clone();
                crate::task::glib_spawn(crate::task::upload_file(p.clone(), s));
            }),
        );
    }
    if !r.response.is_empty() {
        let resp = r.response.clone();
        add(
            "Show response",
            Box::new(move || crate::ui::dialogs::show_text(&app(), "Response", &resp)),
        );
    }
    if !t.error.is_empty() {
        let e = t.error.clone();
        add(
            "Show error",
            Box::new(move || crate::ui::dialogs::show_text(&app(), "Error", &e)),
        );
    }
    if matches!(t.status, TaskStatus::Uploading) {
        let ctx = t.upload_ctx.clone();
        add(
            "Stop upload",
            Box::new(move || {
                ctx.cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed)
            }),
        );
    }
    let id = t.id;
    add(
        "Remove from list",
        Box::new(move || {
            let a = app();
            a.tasks.borrow_mut().retain(|t| t.borrow().id != id);
            a.history_changed();
        }),
    );
    if let Some(f) = file.filter(|f| f.exists()) {
        let task = task.clone();
        let anchor = anchor.downgrade();
        add(
            "Delete file locally…",
            Box::new(move || {
                if let Some(a) = anchor.upgrade() {
                    confirm_delete_file(&task, f.clone(), &a);
                }
            }),
        );
    }
    drop(t);
    popover.set_child(Some(&b));
    popover.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

fn build_card(task: &TaskRef) -> Card {
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_size_request(200, 130);
    picture.add_css_class("thumb-frame");
    let title = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .max_width_chars(24)
        .build();
    title.add_css_class("heading");
    let subtitle = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .build();
    subtitle.add_css_class("caption");
    subtitle.add_css_class("dim-label");
    let progress = gtk::ProgressBar::new();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("task-card");
    b.add_css_class("card");
    b.append(&picture);
    b.append(&title);
    b.append(&subtitle);
    b.append(&progress);
    let root = gtk::FlowBoxChild::new();
    root.set_child(Some(&b));
    root.set_size_request(216, -1);

    let click = gtk::GestureClick::new();
    click.set_button(0);
    let t = task.clone();
    let rw = root.downgrade();
    click.connect_pressed(move |g, n, x, y| {
        let Some(root) = rw.upgrade() else { return };
        if g.current_button() == gdk::BUTTON_SECONDARY {
            context_menu(&t, root.upcast_ref(), x, y);
        } else if n == 2 {
            let ti = t.borrow();
            let url = ti.result.best_url().to_string();
            if !url.is_empty() {
                crate::notify::open_url(&url);
            } else if let Some(p) = &ti.file_path {
                crate::notify::open_uri(&p.to_string_lossy());
            }
        }
    });
    root.add_controller(click);

    // Drag the file out of the window (e.g. into a chat app).
    let drag = gtk::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY);
    let t = task.clone();
    drag.connect_prepare(move |_, _, _| {
        let p = t.borrow().file_path.clone()?;
        let file = gtk::gio::File::for_path(p);
        Some(gdk::ContentProvider::for_value(
            &gdk::FileList::from_array(&[file]).to_value(),
        ))
    });
    root.add_controller(drag);

    let card = Card {
        root,
        picture,
        title,
        subtitle,
        progress,
        shown: Cell::new(None),
    };
    update_card(&card, &task.borrow());
    card
}

/// Capture a region with the main window hidden, then show the window again.
fn capture_region_hiding_window() {
    let a = app();
    let win = a.main_window.borrow().as_ref().and_then(|w| w.upgrade());
    if let Some(w) = &win {
        w.set_visible(false);
    }
    let win = win.map(|w| w.downgrade());
    // Give the compositor time to hide the window before freezing the screen.
    glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
        let settings = app().config.borrow().task_settings_for(None);
        crate::task::glib_spawn(async move {
            crate::jobs::run(Job::RectangleRegion, settings, vec![]).await;
            // Bring the window back once the capture is done or was cancelled.
            if let Some(w) = win.and_then(|w| w.upgrade()) {
                w.present();
            }
        });
    });
}

/// Whether "Clear finished tasks" has anything to remove.
fn has_finished_tasks() -> bool {
    app().tasks.borrow().iter().any(|t| {
        matches!(
            t.borrow().status,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Stopped
        )
    })
}

/// Empty state with the two things people come here for.
fn empty_page() -> adw::StatusPage {
    let capture = gtk::Button::builder()
        .label("Capture Region")
        .halign(gtk::Align::Center)
        .build();
    capture.add_css_class("pill");
    capture.add_css_class("suggested-action");
    capture.connect_clicked(|_| capture_region_hiding_window());
    let upload = gtk::Button::builder()
        .label("Upload File…")
        .halign(gtk::Align::Center)
        .build();
    upload.add_css_class("pill");
    upload.connect_clicked(|_| app().run_job(Job::FileUpload, vec![]));
    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
    buttons.set_halign(gtk::Align::Center);
    buttons.set_homogeneous(true);
    buttons.append(&capture);
    buttons.append(&upload);
    adw::StatusPage::builder()
        .icon_name(crate::config::app_icon_name())
        .title("No Captures Yet")
        .description(
            "Capture from here, the tray icon or your hotkeys. Drop files anywhere in this window to upload them.",
        )
        .child(&buttons)
        .build()
}

pub fn build(a: &App) -> adw::ApplicationWindow {
    let win = adw::ApplicationWindow::builder()
        .application(&a.gtk)
        .title(crate::config::APP_NAME)
        .default_width(1000)
        .default_height(640)
        .build();

    let flow = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .max_children_per_line(12)
        .row_spacing(10)
        .column_spacing(10)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let cards: Rc<RefCell<HashMap<u64, Card>>> = Rc::new(RefCell::new(HashMap::new()));
    for t in a.tasks.borrow().iter().rev() {
        let c = build_card(t);
        flow.insert(&c.root, 0);
        cards.borrow_mut().insert(t.borrow().id, c);
    }

    let empty = empty_page();
    let clear = gtk::Button::from_icon_name("edit-clear-all-symbolic");
    clear.set_tooltip_text(Some("Clear finished tasks"));
    clear.set_sensitive(has_finished_tasks());
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(
        &gtk::ScrolledWindow::builder()
            .child(&flow)
            .vexpand(true)
            .build(),
        Some("tasks"),
    );
    stack.set_visible_child_name(if a.tasks.borrow().is_empty() {
        "empty"
    } else {
        "tasks"
    });

    // The listeners below stay registered with the app forever, so they only hold weak
    // references; the cards live as long as the window.
    {
        let cards = cards.clone();
        win.connect_destroy(move |_| cards.borrow_mut().clear());
    }
    {
        let flow = flow.downgrade();
        let stack = stack.downgrade();
        let cards = Rc::downgrade(&cards);
        let clear = clear.downgrade();
        a.on_task(move |t, is_new| {
            let (Some(flow), Some(stack), Some(cards)) =
                (flow.upgrade(), stack.upgrade(), cards.upgrade())
            else {
                return false;
            };
            if let Some(c) = clear.upgrade() {
                c.set_sensitive(has_finished_tasks());
            }
            let id = t.borrow().id;
            if is_new {
                let c = build_card(t);
                flow.insert(&c.root, 0);
                cards.borrow_mut().insert(id, c);
                stack.set_visible_child_name("tasks");
            } else if let Some(c) = cards.borrow().get(&id) {
                update_card(c, &t.borrow());
            }
            true
        });
    }
    {
        // Removing from list.
        let flow = flow.downgrade();
        let stack = stack.downgrade();
        let cards = Rc::downgrade(&cards);
        let clear = clear.downgrade();
        a.on_history_changed(move || {
            let (Some(flow), Some(stack), Some(cards)) =
                (flow.upgrade(), stack.upgrade(), cards.upgrade())
            else {
                return false;
            };
            if let Some(c) = clear.upgrade() {
                c.set_sensitive(has_finished_tasks());
            }
            let live: Vec<u64> = app().tasks.borrow().iter().map(|t| t.borrow().id).collect();
            let mut cards = cards.borrow_mut();
            cards.retain(|id, c| {
                let keep = live.contains(id);
                if !keep {
                    flow.remove(&c.root);
                }
                keep
            });
            if cards.is_empty() {
                stack.set_visible_child_name("empty");
            }
            true
        });
    }

    // Drop files anywhere on the window to upload.
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    target.connect_drop(|_, v, _, _| {
        let Ok(files) = v.get::<gdk::FileList>() else {
            return false;
        };
        let paths: Vec<_> = files.files().iter().filter_map(|f| f.path()).collect();
        let s = app().config.borrow().app.default_task.clone();
        crate::task::glib_spawn(async move {
            for p in paths {
                if p.is_dir() {
                    crate::task::upload_folder(p, s.clone()).await;
                } else {
                    crate::task::upload_file(p, s.clone()).await;
                }
            }
        });
        true
    });
    stack.add_controller(target);

    let split = adw::OverlaySplitView::new();
    split.set_sidebar(Some(&sidebar(a)));
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&stack));
    split.set_content(Some(&toasts));
    split.set_min_sidebar_width(230.0);
    split.set_max_sidebar_width(280.0);

    let header = adw::HeaderBar::new();
    let toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .active(true)
        .tooltip_text("Show actions")
        .build();
    toggle
        .bind_property("active", &split, "show-sidebar")
        .bidirectional()
        .build();
    header.pack_start(&toggle);
    let capture = gtk::Button::from_icon_name("camera-photo-symbolic");
    capture.set_tooltip_text(Some("Capture region"));
    capture.connect_clicked(|_| capture_region_hiding_window());
    header.pack_start(&capture);
    clear.connect_clicked(|_| {
        let a = app();
        a.tasks.borrow_mut().retain(|t| {
            !matches!(
                t.borrow().status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Stopped
            )
        });
        a.history_changed();
    });
    header.pack_end(&primary_menu(&win));
    header.pack_end(&clear);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&split));
    win.set_content(Some(&view));

    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        640.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(&split, "collapsed", Some(&true.to_value()));
    win.add_breakpoint(bp);

    win.connect_close_request(|w| {
        let a = app();
        if a.config.borrow().app.run_in_background {
            w.set_visible(false);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win
}
