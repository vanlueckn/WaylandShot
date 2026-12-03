//! History and image history windows.

use crate::app::{App, app};
use crate::history::{self, HistoryItem};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

const PAGE: usize = 120;
/// Thumbnails decoded at the same time.
const THUMB_WORKERS: usize = 3;
/// Cached thumbnails per window before the cache is reset.
const THUMB_CACHE_MAX: usize = 2000;

/// State of one history window. Widgets are referenced weakly; the state itself is owned by
/// the window's signal handlers, so it goes away with the window.
struct State {
    images: bool,
    container: glib::WeakRef<gtk::Box>,
    search: glib::WeakRef<gtk::SearchEntry>,
    title: glib::WeakRef<adw::WindowTitle>,
    clear_button: glib::WeakRef<gtk::Button>,
    /// All history items, newest first (`None` until the first load finished). Searching and
    /// paging filter this in memory instead of re-reading the file.
    items: RefCell<Option<Vec<HistoryItem>>>,
    shown: Cell<usize>,
    /// Bumped for every load and every local change; results of older loads are dropped.
    load_gen: Cell<u64>,
    /// Decoded thumbnails by file path (`None`: not decodable).
    thumbs: RefCell<HashMap<String, Option<gdk::Texture>>>,
    /// Pending thumbnail decodes of the current view.
    queue: RefCell<VecDeque<(String, glib::WeakRef<gtk::Picture>)>>,
    workers: Cell<usize>,
}

impl State {
    /// (Re)read the history file off the main thread, then show it.
    fn load(self: &Rc<Self>) {
        let generation = self.load_gen.get() + 1;
        self.load_gen.set(generation);
        let weak = Rc::downgrade(self);
        crate::task::glib_spawn(async move {
            let items = crate::task::blocking(history::load).await;
            let Some(st) = weak.upgrade() else { return };
            if st.load_gen.get() != generation {
                return;
            }
            *st.items.borrow_mut() = Some(items);
            st.render();
        });
    }

    /// Apply a local change to the in-memory list and write the file in the background.
    fn change(
        self: &Rc<Self>,
        edit: impl FnOnce(&mut Vec<HistoryItem>),
        write: impl FnOnce() + Send + 'static,
    ) {
        // A load that is still running read the file before this change.
        self.load_gen.set(self.load_gen.get() + 1);
        if let Some(items) = self.items.borrow_mut().as_mut() {
            edit(items);
        }
        self.render();
        crate::task::glib_spawn(crate::task::blocking(write));
    }

    fn remove(self: &Rc<Self>, id: String) {
        let ids = vec![id];
        let filter = ids.clone();
        self.change(
            move |items| items.retain(|i| !filter.contains(&i.id)),
            move || history::remove(&ids),
        );
    }

    fn clear(self: &Rc<Self>) {
        self.change(|items| items.clear(), || history::rewrite(&[]));
    }

    /// Show `pic`'s thumbnail from the cache or queue it for decoding.
    fn request_thumb(self: &Rc<Self>, path: String, pic: &gtk::Picture) {
        if let Some(cached) = self.thumbs.borrow().get(&path) {
            if let Some(t) = cached {
                pic.set_paintable(Some(t));
            }
            return;
        }
        self.queue.borrow_mut().push_back((path, pic.downgrade()));
        while self.workers.get() < THUMB_WORKERS {
            self.workers.set(self.workers.get() + 1);
            crate::task::glib_spawn(thumb_worker(Rc::downgrade(self)));
        }
    }

    fn render(self: &Rc<Self>) {
        let (Some(container), Some(search)) = (self.container.upgrade(), self.search.upgrade())
        else {
            return;
        };
        // Thumbnails queued for the previous view are no longer needed.
        self.queue.borrow_mut().clear();
        while let Some(c) = container.first_child() {
            container.remove(&c);
        }
        let q = search.text().to_string();
        let images = self.images;
        let (items, all_count): (Vec<HistoryItem>, usize) = match self.items.borrow().as_ref() {
            Some(all) => (
                all.iter()
                    .filter(|i| (!images || i.is_image()) && matches(i, &q))
                    .cloned()
                    .collect(),
                all.iter().filter(|i| !images || i.is_image()).count(),
            ),
            // Still loading.
            None => return,
        };
        if let Some(t) = self.title.upgrade() {
            t.set_subtitle(&match (all_count, q.trim().is_empty()) {
                (0, _) => String::new(),
                (1, true) => "1 entry".into(),
                (n, true) => format!("{n} entries"),
                (n, false) => format!("{} of {n} entries", items.len()),
            });
        }
        if let Some(b) = self.clear_button.upgrade() {
            // Clearing always removes the whole history, not only the image entries.
            b.set_sensitive(self.items.borrow().as_ref().is_some_and(|i| !i.is_empty()));
        }
        if items.is_empty() {
            let page = if all_count > 0 {
                adw::StatusPage::builder()
                    .icon_name("edit-find-symbolic")
                    .title("No results")
                    .description("Nothing matches the search.")
            } else if images {
                adw::StatusPage::builder()
                    .icon_name("image-x-generic-symbolic")
                    .title("No images yet")
                    .description("Screenshots and uploaded images appear here.")
            } else {
                adw::StatusPage::builder()
                    .icon_name("document-open-recent-symbolic")
                    .title("No history yet")
                    .description("Captures, uploads and shortened links appear here.")
            };
            container.append(&page.vexpand(true).build());
            return;
        }
        let total = items.len();
        let limit = self.shown.get();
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
                let tile = thumb_tile(self, &item);
                let gesture = gtk::GestureClick::new();
                gesture.set_button(0);
                let st = Rc::downgrade(self);
                // Take the tile from the gesture: capturing it would be a reference cycle.
                gesture.connect_pressed(move |g, n, x, y| {
                    if g.current_button() == gdk::BUTTON_SECONDARY {
                        if let Some(w) = g.widget() {
                            item_menu(&item, &w, x, y, st.clone());
                        }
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
                let st = Rc::downgrade(self);
                let i2 = item.clone();
                gesture.connect_pressed(move |g, _, x, y| {
                    if let Some(w) = g.widget() {
                        item_menu(&i2, &w, x, y, st.clone());
                    }
                });
                row.add_controller(gesture);
                row.connect_activated(move |_| {
                    let u = item.best_url();
                    if !u.is_empty() {
                        crate::notify::open_url(u);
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
            let st = Rc::downgrade(self);
            more.connect_clicked(move |_| {
                if let Some(st) = st.upgrade() {
                    st.shown.set(st.shown.get() + PAGE);
                    st.render();
                }
            });
            container.append(&more);
        }
    }
}

/// Decode queued thumbnails one at a time until the queue is empty.
async fn thumb_worker(st: Weak<State>) {
    loop {
        let next = {
            let Some(s) = st.upgrade() else { return };
            let next = s.queue.borrow_mut().pop_front();
            if next.is_none() {
                s.workers.set(s.workers.get().saturating_sub(1));
            }
            next
        };
        let Some((path, pic)) = next else { return };
        if pic.upgrade().is_none() {
            continue;
        }
        let cached = st
            .upgrade()
            .and_then(|s| s.thumbs.borrow().get(&path).cloned());
        let texture = match cached {
            Some(t) => t,
            None => {
                let p = PathBuf::from(&path);
                let thumb = crate::task::blocking(move || {
                    image::open(&p)
                        .ok()
                        .map(|i| crate::imgutil::thumbnail(&i.to_rgba8(), 360, 240))
                })
                .await;
                let texture = thumb.map(|t| crate::imgutil::to_texture(&t));
                let Some(s) = st.upgrade() else { return };
                let mut cache = s.thumbs.borrow_mut();
                if cache.len() >= THUMB_CACHE_MAX {
                    cache.clear();
                }
                cache.insert(path, texture.clone());
                texture
            }
        };
        if let (Some(t), Some(p)) = (texture, pic.upgrade()) {
            p.set_paintable(Some(&t));
        }
    }
}

fn item_menu(item: &HistoryItem, anchor: &gtk::Widget, x: f64, y: f64, st: Weak<State>) {
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    popover.set_has_arrow(false);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.add_css_class("menu");
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let add = |label: &str, f: Box<dyn Fn()>| {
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
        add("Open URL", Box::new(move || crate::notify::open_url(&u)));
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
                Box::new(move || crate::notify::open_url(&u)),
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
            if let Some(st) = st.upgrade() {
                st.remove(id.clone());
            }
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
    let date = crate::history::display_date(&item.date, jiff::tz::TimeZone::system());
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

fn thumb_tile(st: &Rc<State>, item: &HistoryItem) -> gtk::Widget {
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    pic.set_size_request(180, 120);
    pic.add_css_class("thumb-frame");
    st.request_thumb(item.file_path.clone(), &pic);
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
    let title = adw::WindowTitle::new(if images { "Image history" } else { "History" }, "");
    header.set_title_widget(Some(&title));
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search file name, URL, host, window…")
        .hexpand(true)
        .build();
    let search_bar = gtk::SearchBar::builder()
        .child(
            &adw::Clamp::builder()
                .maximum_size(560)
                .child(&search)
                .build(),
        )
        .search_mode_enabled(true)
        .build();
    search_bar.connect_entry(&search);
    search_bar.set_key_capture_widget(Some(&win));
    view.add_top_bar(&search_bar);
    let search_toggle = gtk::ToggleButton::builder()
        .icon_name("edit-find-symbolic")
        .tooltip_text("Search")
        .active(true)
        .build();
    search_toggle
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();
    header.pack_start(&search_toggle);
    let clear = gtk::Button::from_icon_name("user-trash-symbolic");
    clear.set_tooltip_text(Some("Clear history"));
    clear.set_sensitive(false);
    header.pack_end(&clear);

    let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&container)
        .vexpand(true)
        .build();
    view.set_content(Some(&scroll));

    let st = Rc::new(State {
        images,
        container: container.downgrade(),
        search: search.downgrade(),
        title: title.downgrade(),
        clear_button: clear.downgrade(),
        items: RefCell::new(None),
        shown: Cell::new(PAGE),
        load_gen: Cell::new(0),
        thumbs: RefCell::new(HashMap::new()),
        queue: RefCell::new(VecDeque::new()),
        workers: Cell::new(0),
    });
    // The search entry's handler owns the state (it lives as long as the window); everything
    // else refers to it weakly.
    {
        let st = st.clone();
        search.connect_search_changed(move |_| st.render());
    }
    {
        let st = Rc::downgrade(&st);
        clear.connect_clicked(move |b| {
            let st = st.clone();
            let dialog = adw::AlertDialog::new(
                Some("Clear history?"),
                Some("This removes all history entries (files are not deleted)."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear")]);
            dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
            dialog.connect_response(None, move |_, resp| {
                if resp == "clear"
                    && let Some(st) = st.upgrade()
                {
                    st.clear();
                }
            });
            dialog.present(Some(b));
        });
    }
    {
        // Registered with the app for good: holds only a weak reference.
        let st = Rc::downgrade(&st);
        a.on_history_changed(move || {
            let Some(st) = st.upgrade() else {
                return false;
            };
            st.load();
            true
        });
    }
    st.load();
    win.present();
}
