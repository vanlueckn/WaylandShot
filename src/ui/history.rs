//! History and image history windows.

use crate::app::{App, app};
use crate::history::{self, HistoryItem};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const PAGE: usize = 120;

fn item_menu(item: &HistoryItem, anchor: &gtk::Widget, x: f64, y: f64, reload: Rc<dyn Fn()>) {
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    popover.set_has_arrow(false);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.add_css_class("menu");
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let mut add = |label: &str, f: Box<dyn Fn()>| {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("flat");
        if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        let p = popover.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            f();
        });
        b.append(&btn);
    };
    let url = item.best_url().to_string();
    if !url.is_empty() {
        let u = url.clone();
        add("Open URL", Box::new(move || crate::notify::open_uri(&u)));
        let u = url.clone();
        add("Copy URL", Box::new(move || crate::clipboard::set_text(&u)));
        if !item.thumbnail_url.is_empty() {
            let u = item.thumbnail_url.clone();
            add(
                "Copy thumbnail URL",
                Box::new(move || crate::clipboard::set_text(&u)),
            );
        }
        if !item.deletion_url.is_empty() {
            let u = item.deletion_url.clone();
            add(
                "Copy deletion URL",
                Box::new(move || crate::clipboard::set_text(&u)),
            );
            let u = item.deletion_url.clone();
            add(
                "Open deletion URL",
                Box::new(move || crate::notify::open_uri(&u)),
            );
        }
        let u = url.clone();
        add(
            "Copy as Markdown",
            Box::new(move || crate::clipboard::set_text(&format!("![]({u})"))),
        );
        let u = url.clone();
        add(
            "Copy as HTML",
            Box::new(move || crate::clipboard::set_text(&format!("<img src=\"{u}\"/>"))),
        );
        let u = url.clone();
        add(
            "Copy as BBCode",
            Box::new(move || crate::clipboard::set_text(&format!("[img]{u}[/img]"))),
        );
        let u = url.clone();
        add(
            "Show QR code",
            Box::new(move || crate::tools::qr::open_qr_window(&app().gtk, Some(u.clone()))),
        );
    }
    let path = PathBuf::from(&item.file_path);
    if path.is_file() {
        let p = path.clone();
        add(
            "Open file",
            Box::new(move || crate::notify::open_uri(&p.to_string_lossy())),
        );
        let p = path.clone();
        add(
            "Show in folder",
            Box::new(move || crate::notify::show_in_folder(&p)),
        );
        let p = path.clone();
        add(
            "Copy file",
            Box::new(move || crate::clipboard::set_file(&p)),
        );
        let p = path.clone();
        add(
            "Copy file path",
            Box::new(move || crate::clipboard::set_text(&p.to_string_lossy())),
        );
        if item.is_image() {
            let p = path.clone();
            add(
                "Copy image",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        crate::clipboard::set_image(&i.to_rgba8());
                    }
                }),
            );
            let p = path.clone();
            add(
                "Edit image…",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        let s = app().config.borrow().app.default_task.clone();
                        crate::jobs::open_editor_task(i.to_rgba8(), Some(p.clone()), s);
                    }
                }),
            );
            let p = path.clone();
            add(
                "Pin to screen",
                Box::new(move || {
                    if let Ok(i) = image::open(&p) {
                        crate::tools::pin::pin_image(&app().gtk, i.to_rgba8());
                    }
                }),
            );
        }
        let p = path.clone();
        add(
            "Upload again",
            Box::new(move || {
                let s = app().config.borrow().app.default_task.clone();
                crate::task::glib_spawn(crate::task::upload_file(p.clone(), s));
            }),
        );
    }
    let id = item.id.clone();
    add(
        "Remove from history",
        Box::new(move || {
            history::remove(std::slice::from_ref(&id));
            reload();
        }),
    );
    popover.set_child(Some(&b));
    popover.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

fn matches(item: &HistoryItem, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let q = q.to_lowercase();
    [
        &item.file_name,
        &item.url,
        &item.host,
        &item.window_title,
        &item.process_name,
        &item.date,
    ]
    .iter()
    .any(|s| s.to_lowercase().contains(&q))
}

fn list_row(item: &HistoryItem) -> adw::ActionRow {
    let date = chrono::DateTime::parse_from_rfc3339(&item.date)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    let subtitle = if item.best_url().is_empty() {
        item.file_path.clone()
    } else {
        item.best_url().to_string()
    };
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&item.file_name).as_str())
        .subtitle(
            glib::markup_escape_text(&format!(
                "{date} · {} · {subtitle}",
                if item.host.is_empty() {
                    "local"
                } else {
                    &item.host
                }
            ))
            .as_str(),
        )
        .activatable(true)
        .build();
    let icon = match item.kind.as_str() {
        "Image" => "image-x-generic-symbolic",
        "Text" => "text-x-generic-symbolic",
        "URL" => "web-browser-symbolic",
        _ => "folder-documents-symbolic",
    };
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

fn thumb_tile(item: &HistoryItem) -> gtk::Widget {
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    pic.set_size_request(180, 120);
    pic.add_css_class("thumb-frame");
    let path = PathBuf::from(&item.file_path);
    let weak = pic.downgrade();
    crate::task::glib_spawn(async move {
        let thumb = crate::task::blocking(move || {
            image::open(&path)
                .ok()
                .map(|i| crate::imgutil::thumbnail(&i.to_rgba8(), 360, 240))
        })
        .await;
        if let (Some(t), Some(p)) = (thumb, weak.upgrade()) {
            p.set_paintable(Some(&crate::imgutil::to_texture(&t)));
        }
    });
    let label = gtk::Label::builder()
        .label(&item.file_name)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .max_width_chars(22)
        .build();
    label.add_css_class("caption");
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&pic);
    b.append(&label);
    b.set_tooltip_text(Some(&format!("{}\n{}", item.file_path, item.best_url())));
    b.upcast()
}

pub fn open(a: &App, images: bool) {
    let (win, view, header) = crate::ui::tool_window(
        &a.gtk,
        if images { "Image history" } else { "History" },
        960,
        640,
    );
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search file name, URL, host, window…")
        .hexpand(true)
        .build();
    header.set_title_widget(Some(&search));
    let clear = gtk::Button::from_icon_name("user-trash-symbolic");
    clear.set_tooltip_text(Some("Clear history"));
    header.pack_end(&clear);

    let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&container)
        .vexpand(true)
        .build();
    view.set_content(Some(&scroll));

    let shown = Rc::new(RefCell::new(PAGE));
    let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let do_reload: Rc<dyn Fn()> = {
        let container = container.downgrade();
        let search = search.downgrade();
        let shown = shown.clone();
        let reload = reload.clone();
        Rc::new(move || {
            let (Some(container), Some(search)) = (container.upgrade(), search.upgrade()) else {
                return;
            };
            while let Some(c) = container.first_child() {
                container.remove(&c);
            }
            let q = search.text().to_string();
            let items: Vec<HistoryItem> = history::load()
                .into_iter()
                .filter(|i| (!images || i.is_image()) && matches(i, &q))
                .collect();
            if items.is_empty() {
                container.append(
                    &adw::StatusPage::builder()
                        .icon_name("document-open-recent-symbolic")
                        .title("No history")
                        .build(),
                );
                return;
            }
            let total = items.len();
            let limit = *shown.borrow();
            let r = reload.borrow().clone().unwrap();
            if images {
                let flow = gtk::FlowBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .max_children_per_line(10)
                    .row_spacing(8)
                    .column_spacing(8)
                    .margin_start(12)
                    .margin_end(12)
                    .margin_top(12)
                    .build();
                for item in items.into_iter().take(limit) {
                    let tile = thumb_tile(&item);
                    let gesture = gtk::GestureClick::new();
                    gesture.set_button(0);
                    let r = r.clone();
                    let t2 = tile.clone();
                    gesture.connect_pressed(move |g, n, x, y| {
                        if g.current_button() == gdk::BUTTON_SECONDARY {
                            item_menu(&item, &t2, x, y, r.clone());
                        } else if n == 2 {
                            crate::tools::image_viewer::open_image_viewer(
                                &app().gtk,
                                PathBuf::from(&item.file_path),
                                None,
                            );
                        }
                    });
                    tile.add_controller(gesture);
                    flow.insert(&tile, -1);
                }
                container.append(&flow);
            } else {
                let list = gtk::ListBox::new();
                list.add_css_class("boxed-list");
                list.set_margin_start(12);
                list.set_margin_end(12);
                list.set_margin_top(12);
                list.set_selection_mode(gtk::SelectionMode::None);
                for item in items.into_iter().take(limit) {
                    let row = list_row(&item);
                    let gesture = gtk::GestureClick::new();
                    gesture.set_button(gdk::BUTTON_SECONDARY);
                    let r2 = r.clone();
                    let i2 = item.clone();
                    let row2 = row.clone();
                    gesture.connect_pressed(move |_, _, x, y| {
                        item_menu(&i2, row2.upcast_ref(), x, y, r2.clone())
                    });
                    row.add_controller(gesture);
                    row.connect_activated(move |_| {
                        let u = item.best_url();
                        if !u.is_empty() {
                            crate::notify::open_uri(u);
                        } else if !item.file_path.is_empty() {
                            crate::notify::open_uri(&item.file_path);
                        }
                    });
                    list.append(&row);
                }
                container.append(&list);
            }
            if total > limit {
                let more = gtk::Button::with_label(&format!("Show more ({} of {total})", limit));
                more.set_halign(gtk::Align::Center);
                more.set_margin_top(8);
                more.set_margin_bottom(12);
                let shown = shown.clone();
                let r = r.clone();
                more.connect_clicked(move |_| {
                    *shown.borrow_mut() += PAGE;
                    r();
                });
                container.append(&more);
            }
        })
    };
    *reload.borrow_mut() = Some(do_reload.clone());
    {
        let r = do_reload.clone();
        search.connect_search_changed(move |_| r());
    }
    {
        let r = do_reload.clone();
        clear.connect_clicked(move |_| {
            let r = r.clone();
            let dialog = adw::AlertDialog::new(
                Some("Clear history?"),
                Some("This removes all history entries (files are not deleted)."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear")]);
            dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
            dialog.connect_response(None, move |_, resp| {
                if resp == "clear" {
                    history::rewrite(&[]);
                    r();
                }
            });
            dialog.present(crate::ui::parent_window().as_ref());
        });
    }
    {
        let weak_win = win.downgrade();
        let r = do_reload.clone();
        a.on_history_changed(move || {
            if weak_win.upgrade().is_some() {
                r();
            }
        });
    }
    do_reload();
    win.present();
}
