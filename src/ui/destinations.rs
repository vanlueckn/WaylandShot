//! Destination settings (auto-generated forms for every uploader) and the custom uploader
//! editor with `.sxcu` import/export and testing.

use crate::app::{App, app};
use crate::upload::custom::{BODY_TYPES, CustomUploaderItem, DESTINATION_FLAGS, METHODS};
use crate::upload::{self, Category, Field, FieldKind, Service, SettingsExt, UploadContext};
use adw::prelude::*;
use gtk::glib;
use indexmap::IndexMap;
use serde_json::Value;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

fn toast(win: &adw::PreferencesDialog, msg: &str) {
    win.add_toast(
        adw::Toast::builder()
            .title(glib::markup_escape_text(msg).as_str())
            .timeout(5)
            .build(),
    );
}

/// Settings form for one service.
fn service_group(win: &adw::PreferencesDialog, service: &dyn Service) -> adw::ExpanderRow {
    let id = service.id().to_string();
    let exp = adw::ExpanderRow::builder().title(service.name()).build();
    let cfg_now = app().config.borrow().uploaders.service(&id);
    let configured = service.is_configured(&cfg_now);
    if !configured {
        exp.set_subtitle("Not configured");
    }
    let fields = service.fields();
    if fields.is_empty() {
        exp.add_row(
            &adw::ActionRow::builder()
                .title("No settings required")
                .build(),
        );
    }
    let set_value = {
        let id = id.clone();
        move |key: &str, v: Value| {
            let a = app();
            let mut cfg = a.config.borrow_mut();
            let mut s = cfg.uploaders.service(&id);
            s.set(key, v);
            cfg.uploaders.set_service(&id, s);
        }
    };
    let set_value = Rc::new(set_value);
    for f in fields {
        let Field {
            key,
            label,
            kind,
            default,
            help,
        } = f;
        let current = cfg_now.get(key).cloned().unwrap_or(default.clone());
        let row: gtk::Widget = match kind {
            FieldKind::Text | FieldKind::Multiline => {
                let r = adw::EntryRow::builder()
                    .title(label)
                    .text(
                        current
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| current.to_string().trim_matches('"').to_string()),
                    )
                    .build();
                let sv = set_value.clone();
                r.connect_changed(move |r| sv(key, Value::String(r.text().to_string())));
                r.upcast()
            }
            FieldKind::Password => {
                let r = adw::PasswordEntryRow::builder()
                    .title(label)
                    .text(current.as_str().unwrap_or(""))
                    .build();
                let sv = set_value.clone();
                r.connect_changed(move |r| sv(key, Value::String(r.text().to_string())));
                r.upcast()
            }
            FieldKind::Bool => {
                let r = adw::SwitchRow::builder()
                    .title(label)
                    .active(
                        current
                            .as_bool()
                            .unwrap_or(current.as_str() == Some("true")),
                    )
                    .build();
                let sv = set_value.clone();
                r.connect_active_notify(move |r| sv(key, Value::Bool(r.is_active())));
                r.upcast()
            }
            FieldKind::Number => {
                let r = adw::SpinRow::with_range(-1e9, 1e9, 1.0);
                r.set_title(label);
                r.set_value(
                    current
                        .as_f64()
                        .or_else(|| current.as_str().and_then(|s| s.parse().ok()))
                        .unwrap_or(0.0),
                );
                let sv = set_value.clone();
                r.connect_value_notify(move |r| sv(key, Value::from(r.value() as i64)));
                r.upcast()
            }
            FieldKind::Choice(options) => {
                let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
                let r = adw::ComboRow::builder()
                    .title(label)
                    .model(&gtk::StringList::new(&labels))
                    .build();
                let cur = current.as_str().unwrap_or("").to_string();
                if let Some(i) = options.iter().position(|(v, _)| *v == cur) {
                    r.set_selected(i as u32);
                }
                let sv = set_value.clone();
                r.connect_selected_notify(move |r| {
                    if let Some((v, _)) = options.get(r.selected() as usize) {
                        sv(key, Value::String(v.to_string()));
                    }
                });
                r.upcast()
            }
            FieldKind::Info => {
                let r = adw::ActionRow::builder().title(label).build();
                r.add_css_class("dim-label");
                r.set_title_lines(0);
                r.upcast()
            }
            FieldKind::Action => {
                let r = adw::ButtonRow::builder().title(label).build();
                let id = id.clone();
                let w = win.downgrade();
                r.connect_activated(move |row| {
                    let id = id.clone();
                    let w = w.clone();
                    let row = row.clone();
                    row.set_sensitive(false);
                    crate::task::glib_spawn(async move {
                        let uploaders = app().config.borrow().uploaders.clone();
                        let (res, changes) = crate::task::blocking(move || {
                            let mut u = uploaders.clone();
                            let r = upload::with_service(&id, &mut u, |s, cfg| s.action(cfg, key));
                            (r, u.changes_since(&uploaders))
                        })
                        .await;
                        app().merge_uploader_settings(changes);
                        row.set_sensitive(true);
                        if let Some(w) = w.upgrade() {
                            match res {
                                Ok(m) => toast(&w, &m),
                                Err(e) => toast(&w, &format!("{e:#}")),
                            }
                        }
                    });
                });
                r.upcast()
            }
        };
        exp.add_row(&row);
        if !help.is_empty() {
            row.set_tooltip_text(Some(help));
            let h = gtk::Label::builder()
                .label(help)
                .wrap(true)
                .xalign(0.0)
                .margin_start(12)
                .margin_end(12)
                .margin_top(2)
                .margin_bottom(6)
                .build();
            h.add_css_class("caption");
            h.add_css_class("dim-label");
            let lr = gtk::ListBoxRow::builder()
                .child(&h)
                .activatable(false)
                .selectable(false)
                .build();
            exp.add_row(&lr);
        }
    }
    // Test button.
    let test = adw::ButtonRow::builder()
        .title("Test")
        .start_icon_name("media-playback-start-symbolic")
        .build();
    {
        let id = id.clone();
        let cats = service.categories().to_vec();
        let w = win.downgrade();
        test.connect_activated(move |row| {
            let id = id.clone();
            let cats = cats.clone();
            let w = w.clone();
            let row = row.clone();
            row.set_sensitive(false);
            crate::task::glib_spawn(async move {
                let uploaders = app().config.borrow().uploaders.clone();
                let (res, changes) = crate::task::blocking(move || {
                    let mut u = uploaders.clone();
                    let r = test_service(&id, &cats, &mut u);
                    (r, u.changes_since(&uploaders))
                })
                .await;
                app().merge_uploader_settings(changes);
                row.set_sensitive(true);
                if let Some(w) = w.upgrade() {
                    match res {
                        Ok(url) => {
                            toast(&w, &format!("Success: {url}"));
                            if !url.is_empty() {
                                crate::clipboard::set_text(&url);
                            }
                        }
                        Err(e) => {
                            crate::ui::dialogs::show_text(&app(), "Test failed", &format!("{e:#}"))
                        }
                    }
                }
            });
        });
    }
    exp.add_row(&test);
    exp
}

/// Upload a small test payload that matches the service's first category.
fn test_service(
    id: &str,
    cats: &[Category],
    u: &mut crate::config::UploadersConfig,
) -> anyhow::Result<String> {
    let ctx = UploadContext::default();
    let png = {
        let img = image::RgbaImage::from_fn(64, 64, |x, y| {
            image::Rgba([(x * 4) as u8, (y * 4) as u8, 200, 255])
        });
        crate::imgutil::encode(&img, crate::config::ImageFormat::Png, 90)?
    };
    upload::with_service(id, u, |s, cfg| {
        let r = if cats.contains(&Category::Image) || cats.contains(&Category::File) {
            s.upload_file(
                cfg,
                &ctx,
                &upload::FileRequest::new(&png, "waylandshot-test.png"),
            )?
        } else if cats.contains(&Category::Text) {
            s.upload_text(cfg, &ctx, "WaylandShot test upload", "waylandshot-test.txt")?
        } else if cats.contains(&Category::UrlShortener) {
            s.shorten_url(cfg, &ctx, "https://github.com/")?
        } else {
            let open = s.share_url(cfg, &ctx, "https://github.com/")?;
            if !open.is_empty() {
                crate::notify::open_url(&open);
            }
            return Ok(upload::UploadResult::url(open));
        };
        Ok(r)
    })
    .map(|r| r.best_url().to_string())
}

pub fn open(_a: &App) {
    const KEY: &str = "destinations";
    if crate::ui::present_existing(KEY) {
        return;
    }
    let win = adw::PreferencesDialog::builder()
        .title("Destination settings")
        .content_width(760)
        .content_height(760)
        .search_enabled(true)
        .build();
    for cat in [
        Category::Image,
        Category::Text,
        Category::File,
        Category::UrlShortener,
        Category::UrlSharing,
    ] {
        let page = adw::PreferencesPage::builder()
            .title(match cat {
                Category::Image => "Image",
                Category::Text => "Text",
                Category::File => "File",
                Category::UrlShortener => "Shorteners",
                Category::UrlSharing => "Sharing",
            })
            .icon_name(crate::ui::dialogs::category_icon(cat))
            .build();
        let group = adw::PreferencesGroup::builder().title(cat.label()).build();
        let mut count = 0;
        for s in upload::builtin_services() {
            // Show every service once, under its first category.
            if s.categories().first() == Some(&cat) {
                group.add(&service_group(&win, s.as_ref()));
                count += 1;
            }
        }
        if count == 0 {
            continue;
        }
        page.add(&group);
        win.add(&page);
    }
    // Custom uploaders shortcut page.
    let page = adw::PreferencesPage::builder()
        .title("Custom")
        .icon_name("applications-engineering-symbolic")
        .build();
    let g = adw::PreferencesGroup::builder()
        .title("Custom uploaders")
        .description("ShareX-compatible .sxcu uploaders")
        .build();
    let b = adw::ButtonRow::builder()
        .title("Open custom uploader settings…")
        .build();
    b.connect_activated(|_| open_custom(&app()));
    g.add(&b);
    page.add(&g);
    win.add(&page);
    win.connect_closed(|_| {
        let a = app();
        if let Err(e) = a.config.borrow().save_uploaders() {
            crate::notify::error("Saving uploader settings failed", &e.to_string());
        }
        a.save_config();
    });
    crate::ui::register_dialog(KEY, &win);
    win.present(crate::ui::parent_window().as_ref());
}

// ---------------------------------------------------------------------------------------------
// Custom uploaders
// ---------------------------------------------------------------------------------------------

/// Import a `.sxcu` file and offer to make it the active destination.
pub fn import_sxcu(a: &App, path: &Path) {
    match CustomUploaderItem::from_file(path) {
        Ok(item) => {
            let name = item.name.clone();
            let cats = item.destination_categories();
            a.config.borrow_mut().uploaders.add_custom(item);
            a.save_config();
            let dialog = adw::AlertDialog::new(
                Some("Custom uploader imported"),
                Some(&format!(
                    "\"{name}\" was added. Use it as the default destination for {}?",
                    cats.iter()
                        .map(|c| c.label())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            );
            dialog.add_responses(&[("no", "No"), ("yes", "Set as default")]);
            dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
            dialog.connect_response(None, move |_, r| {
                if r == "yes" {
                    set_default_destination(&name, &cats);
                }
            });
            dialog.present(crate::ui::parent_window().as_ref());
        }
        Err(e) => crate::notify::error("Import failed", &format!("{}: {e:#}", path.display())),
    }
}

fn set_default_destination(name: &str, cats: &[Category]) {
    let a = app();
    {
        let mut cfg = a.config.borrow_mut();
        let d = &mut cfg.app.default_task.destinations;
        let id = format!("custom:{name}");
        for c in cats {
            match c {
                Category::Image => d.image = id.clone(),
                Category::Text => d.text = id.clone(),
                Category::File => d.file = id.clone(),
                Category::UrlShortener => d.url_shortener = id.clone(),
                Category::UrlSharing => d.url_sharing = id.clone(),
            }
        }
    }
    a.save_config();
}

/// Editable key/value table.
fn kv_editor(
    title: &str,
    initial: &IndexMap<String, String>,
    on_change: Rc<dyn Fn(IndexMap<String, String>)>,
) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    g.set_header_suffix(Some(&add));
    let rows: Rc<RefCell<Vec<(gtk::Box, gtk::Entry, gtk::Entry)>>> = Rc::default();
    let emit = {
        let rows = rows.clone();
        let on_change = on_change.clone();
        Rc::new(move || {
            let map: IndexMap<String, String> = rows
                .borrow()
                .iter()
                .map(|(_, k, v)| (k.text().to_string(), v.text().to_string()))
                .filter(|(k, _)| !k.is_empty())
                .collect();
            on_change(map);
        })
    };
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    g.add(&list);
    let add_row: Rc<dyn Fn(&str, &str)> = {
        let rows = rows.clone();
        let list = list.downgrade();
        let emit = emit.clone();
        Rc::new(move |k: &str, v: &str| {
            let Some(list) = list.upgrade() else { return };
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            b.set_margin_start(6);
            b.set_margin_end(6);
            b.set_margin_top(4);
            b.set_margin_bottom(4);
            let ke = gtk::Entry::builder()
                .text(k)
                .placeholder_text("Name")
                .hexpand(true)
                .build();
            let ve = gtk::Entry::builder()
                .text(v)
                .placeholder_text("Value")
                .hexpand(true)
                .build();
            let del = gtk::Button::from_icon_name("user-trash-symbolic");
            del.add_css_class("flat");
            b.append(&ke);
            b.append(&ve);
            b.append(&del);
            list.append(&b);
            for e in [&ke, &ve] {
                let emit = emit.clone();
                e.connect_changed(move |_| emit());
            }
            {
                let rows = rows.clone();
                let emit = emit.clone();
                let b2 = b.clone();
                let list = list.downgrade();
                del.connect_clicked(move |_| {
                    rows.borrow_mut().retain(|(bx, _, _)| bx != &b2);
                    if let (Some(l), Some(row)) = (list.upgrade(), b2.parent()) {
                        l.remove(&row);
                    }
                    emit();
                });
            }
            rows.borrow_mut().push((b, ke, ve));
        })
    };
    for (k, v) in initial {
        add_row(k, v);
    }
    {
        let add_row = add_row.clone();
        add.connect_clicked(move |_| add_row("", ""));
    }
    g
}

/// Point every reference to the custom uploader `old` (`custom:old`: default task and
/// workflow destinations, secondary uploaders) at `new`.
fn rename_custom_refs(cfg: &mut crate::config::Config, old: &str, new: &str) {
    let (old, new) = (format!("custom:{old}"), format!("custom:{new}"));
    let fix = |id: &mut String| {
        if *id == old {
            id.clone_from(&new);
        }
    };
    let fix_dest = |d: &mut crate::config::Destinations| {
        for id in [
            &mut d.image,
            &mut d.text,
            &mut d.file,
            &mut d.url_shortener,
            &mut d.url_sharing,
        ] {
            fix(id);
        }
    };
    fix_dest(&mut cfg.app.default_task.destinations);
    for h in &mut cfg.hotkeys.hotkeys {
        fix_dest(&mut h.task.destinations);
    }
    let app = &mut cfg.app;
    for id in app
        .secondary_image_uploaders
        .iter_mut()
        .chain(app.secondary_text_uploaders.iter_mut())
        .chain(app.secondary_file_uploaders.iter_mut())
    {
        fix(id);
    }
}

/// Position of the custom uploader named `name`, preferring `index` (where it was when the
/// editor was opened) so the editor keeps addressing the same entry if the list changes.
fn locate_custom(list: &[CustomUploaderItem], index: usize, name: &str) -> Option<usize> {
    if list.get(index).is_some_and(|c| c.name == name) {
        Some(index)
    } else {
        list.iter().position(|c| c.name == name)
    }
}

/// Whether `name` can be used for the uploader currently named `current`: custom uploaders are
/// referenced by name, so names must be non-empty and unique.
fn custom_name_available(list: &[CustomUploaderItem], current: &str, name: &str) -> bool {
    !name.trim().is_empty() && (name == current || !list.iter().any(|c| c.name == name))
}

fn editor_page(
    win: &adw::PreferencesDialog,
    index: usize,
    reload: Rc<dyn Fn()>,
) -> Option<adw::NavigationPage> {
    let item = app()
        .config
        .borrow()
        .uploaders
        .custom_uploaders
        .get(index)?
        .clone();
    // Name under which the entry is stored in the configuration (identifies it).
    let stored_name = Rc::new(RefCell::new(item.name.clone()));
    let state = Rc::new(RefCell::new(item));
    let page = adw::PreferencesPage::new();
    let commit = {
        let state = state.clone();
        let stored_name = stored_name.clone();
        Rc::new(move || {
            let a = app();
            let mut cfg = a.config.borrow_mut();
            let Some(pos) = locate_custom(
                &cfg.uploaders.custom_uploaders,
                index,
                &stored_name.borrow(),
            ) else {
                // Deleted or replaced elsewhere.
                return;
            };
            let item = state.borrow().clone();
            let old = stored_name.replace(item.name.clone());
            if old != item.name {
                rename_custom_refs(&mut cfg, &old, &item.name);
            }
            cfg.uploaders.custom_uploaders[pos] = item;
        })
    };
    macro_rules! text_row {
        ($group:expr, $title:expr, $field:ident) => {{
            let r = adw::EntryRow::builder()
                .title($title)
                .text(&state.borrow().$field)
                .build();
            let state = state.clone();
            let commit = commit.clone();
            r.connect_changed(move |r| {
                state.borrow_mut().$field = r.text().to_string();
                commit();
            });
            $group.add(&r);
        }};
    }

    let g = adw::PreferencesGroup::builder().title("General").build();
    {
        let r = adw::EntryRow::builder()
            .title("Name")
            .text(&state.borrow().name)
            .build();
        let state = state.clone();
        let commit = commit.clone();
        let stored_name = stored_name.clone();
        r.connect_changed(move |r| {
            let name = r.text().to_string();
            let ok = custom_name_available(
                &app().config.borrow().uploaders.custom_uploaders,
                &stored_name.borrow(),
                &name,
            );
            if !ok {
                r.add_css_class("error");
                r.set_tooltip_text(Some(
                    "The name must not be empty or used by another custom uploader",
                ));
                return;
            }
            r.remove_css_class("error");
            r.set_tooltip_text(None);
            state.borrow_mut().name = name;
            commit();
        });
        g.add(&r);
    }
    let types = adw::ExpanderRow::builder()
        .title("Destination type")
        .subtitle(glib::markup_escape_text(&state.borrow().destination_type).as_str())
        .build();
    for (flag, _) in DESTINATION_FLAGS {
        let flag: &'static str = flag;
        let r = adw::SwitchRow::builder()
            .title(flag)
            .active(
                state
                    .borrow()
                    .destination_type
                    .split(',')
                    .any(|f| f.trim().eq_ignore_ascii_case(flag)),
            )
            .build();
        let state = state.clone();
        let commit = commit.clone();
        let types_weak = types.downgrade();
        r.connect_active_notify(move |r| {
            let mut flags: Vec<String> = state
                .borrow()
                .destination_type
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(flag) && s != "None")
                .collect();
            if r.is_active() {
                flags.push(flag.to_string());
            }
            let v = if flags.is_empty() {
                "None".to_string()
            } else {
                flags.join(", ")
            };
            state.borrow_mut().destination_type = v.clone();
            if let Some(t) = types_weak.upgrade() {
                t.set_subtitle(glib::markup_escape_text(&v).as_str());
            }
            commit();
        });
        types.add_row(&r);
    }
    g.add(&types);
    page.add(&g);

    let g = adw::PreferencesGroup::builder().title("Request").build();
    let method = adw::ComboRow::builder()
        .title("Method")
        .model(&gtk::StringList::new(METHODS))
        .build();
    if let Some(i) = METHODS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(&state.borrow().request_method))
    {
        method.set_selected(i as u32);
    }
    {
        let state = state.clone();
        let commit = commit.clone();
        method.connect_selected_notify(move |r| {
            state.borrow_mut().request_method = METHODS[r.selected() as usize].to_string();
            commit();
        });
    }
    g.add(&method);
    text_row!(g, "Request URL", request_url);
    let body = adw::ComboRow::builder()
        .title("Body")
        .model(&gtk::StringList::new(BODY_TYPES))
        .build();
    if let Some(i) = BODY_TYPES
        .iter()
        .position(|m| m.eq_ignore_ascii_case(&state.borrow().body))
    {
        body.set_selected(i as u32);
    }
    {
        let state = state.clone();
        let commit = commit.clone();
        body.connect_selected_notify(move |r| {
            state.borrow_mut().body = BODY_TYPES[r.selected() as usize].to_string();
            commit();
        });
    }
    g.add(&body);
    text_row!(g, "File form name (multipart)", file_form_name);
    text_row!(g, "Data (JSON / XML body)", data);
    page.add(&g);

    let map_editor =
        |title: &str,
         get: fn(&CustomUploaderItem) -> &IndexMap<String, String>,
         set: fn(&mut CustomUploaderItem, IndexMap<String, String>)| {
            let state2 = state.clone();
            let commit = commit.clone();
            kv_editor(
                title,
                get(&state.borrow()),
                Rc::new(move |m| {
                    set(&mut state2.borrow_mut(), m);
                    commit();
                }),
            )
        };
    page.add(&map_editor(
        "URL parameters",
        |i| &i.parameters,
        |i, m| i.parameters = m,
    ));
    page.add(&map_editor("Headers", |i| &i.headers, |i, m| i.headers = m));
    page.add(&map_editor(
        "Arguments (form / multipart fields)",
        |i| &i.arguments,
        |i, m| i.arguments = m,
    ));

    let g = adw::PreferencesGroup::builder()
        .title("Response")
        .description("Syntax: {response} {responseurl} {header:name} {json:path} {xml:xpath} {regex:pattern|group} {filename} {input} {random:a|b} {select:a|b} {inputbox:title|default} {base64:text} {outputurl}")
        .build();
    text_row!(g, "URL", url);
    text_row!(g, "Thumbnail URL", thumbnail_url);
    text_row!(g, "Deletion URL", deletion_url);
    text_row!(g, "Error message", error_message);
    page.add(&g);

    // Test / export / delete.
    let g = adw::PreferencesGroup::builder().title("Tools").build();
    for (label, cat) in [
        ("Test image upload", Category::Image),
        ("Test text upload", Category::Text),
        ("Test file upload", Category::File),
        ("Test URL shortener", Category::UrlShortener),
    ] {
        let r = adw::ButtonRow::builder().title(label).build();
        let state = state.clone();
        let w = win.downgrade();
        r.connect_activated(move |row| {
            let item = state.borrow().clone();
            let row = row.clone();
            let w = w.clone();
            row.set_sensitive(false);
            crate::task::glib_spawn(async move {
                let res = crate::task::blocking(move || custom_test(&item, cat)).await;
                row.set_sensitive(true);
                match res {
                    Ok((url, response)) => {
                        if let Some(w) = w.upgrade() {
                            toast(&w, &format!("Result: {url}"));
                        }
                        crate::ui::dialogs::show_text(
                            &app(),
                            "Response",
                            &format!("Result URL: {url}\n\n{response}"),
                        );
                    }
                    Err(e) => {
                        crate::ui::dialogs::show_text(&app(), "Test failed", &format!("{e:#}"))
                    }
                }
            });
        });
        g.add(&r);
    }
    let set_default = adw::ButtonRow::builder()
        .title("Use as default destination")
        .build();
    {
        let state = state.clone();
        let w = win.downgrade();
        set_default.connect_activated(move |_| {
            let item = state.borrow().clone();
            set_default_destination(&item.name, &item.destination_categories());
            if let Some(w) = w.upgrade() {
                toast(&w, "Default destinations updated");
            }
        });
    }
    g.add(&set_default);
    let export = adw::ButtonRow::builder()
        .title("Export to .sxcu file…")
        .build();
    {
        let state = state.clone();
        export.connect_activated(move |_| {
            let item = state.borrow().clone();
            crate::task::glib_spawn(async move {
                if let Some(p) = crate::ui::dialogs::save_file_dialog(
                    &app(),
                    &format!(
                        "{}.sxcu",
                        crate::namepattern::sanitize_file_name(&item.name)
                    ),
                )
                .await
                    && let Err(e) = std::fs::write(&p, item.to_json())
                {
                    crate::notify::error("Export failed", &e.to_string());
                }
            });
        });
    }
    g.add(&export);
    let copy = adw::ButtonRow::builder()
        .title("Copy .sxcu JSON to clipboard")
        .build();
    {
        let state = state.clone();
        copy.connect_activated(move |_| crate::clipboard::set_text(&state.borrow().to_json()));
    }
    g.add(&copy);
    let del = adw::ButtonRow::builder().title("Delete uploader").build();
    del.add_css_class("destructive-action");
    {
        let w = win.downgrade();
        del.connect_activated(move |row| {
            // Ignore repeated activations; remove the entry this editor shows, wherever it is.
            row.set_sensitive(false);
            let a = app();
            let removed = {
                let mut cfg = a.config.borrow_mut();
                let list = &mut cfg.uploaders.custom_uploaders;
                match locate_custom(list, index, &stored_name.borrow()) {
                    Some(pos) => {
                        list.remove(pos);
                        true
                    }
                    None => false,
                }
            };
            if removed {
                a.save_config();
            }
            if let Some(w) = w.upgrade() {
                w.pop_subpage();
            }
            reload();
        });
    }
    g.add(&del);
    page.add(&g);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    let title = state.borrow().name.clone();
    Some(
        adw::NavigationPage::builder()
            .title(if title.is_empty() {
                "Custom uploader".to_string()
            } else {
                title
            })
            .child(&view)
            .build(),
    )
}

fn custom_test(item: &CustomUploaderItem, cat: Category) -> anyhow::Result<(String, String)> {
    use crate::upload::custom::Payload;
    let ctx = UploadContext::default();
    let png = crate::imgutil::encode(
        &image::RgbaImage::from_pixel(32, 32, image::Rgba([60, 120, 220, 255])),
        crate::config::ImageFormat::Png,
        90,
    )?;
    let file = upload::FileRequest::new(&png, "waylandshot-test.png");
    let (r, info) = match cat {
        Category::Text => item.execute(
            &ctx,
            Payload::Text {
                text: "WaylandShot test",
                file_name: "test.txt",
            },
        )?,
        Category::UrlShortener | Category::UrlSharing => {
            item.execute(&ctx, Payload::Url("https://github.com/"))?
        }
        _ => item.execute(&ctx, Payload::File(&file))?,
    };
    let headers = info
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok((
        r.url.clone(),
        format!("HTTP {}\n{headers}\n\n{}", info.status, info.text),
    ))
}

fn push_editor(w: &adw::PreferencesDialog, index: usize, reload: Rc<dyn Fn()>) {
    if let Some(p) = editor_page(w, index, reload) {
        w.push_subpage(&p);
    }
}

pub fn open_custom(a: &App) {
    const KEY: &str = "custom-uploaders";
    if crate::ui::present_existing(KEY) {
        return;
    }
    let win = adw::PreferencesDialog::builder()
        .title("Custom uploader settings")
        .content_width(760)
        .content_height(780)
        .build();
    let page = adw::PreferencesPage::new();
    let actions = adw::PreferencesGroup::builder()
        .description("Custom uploaders use the ShareX .sxcu format. Import files from the ShareX custom uploader repository or your own server.")
        .build();
    let list_group = adw::PreferencesGroup::builder().title("Uploaders").build();
    page.add(&actions);
    page.add(&list_group);
    win.add(&page);

    // Rows are tracked weakly and the reload refers to itself weakly, so no Rc cycle keeps
    // the dialog alive; the config listener below only holds a weak reference.
    let rows: Rc<RefCell<Vec<glib::WeakRef<adw::ActionRow>>>> = Rc::default();
    let reload: Rc<dyn Fn()> = {
        let lg = list_group.downgrade();
        let w = win.downgrade();
        crate::ui::self_ref_fn(move |me| {
            let (Some(lg), Some(w)) = (lg.upgrade(), w.upgrade()) else {
                return;
            };
            for r in rows.borrow_mut().drain(..) {
                if let Some(r) = r.upgrade() {
                    lg.remove(&r);
                }
            }
            let items = app().config.borrow().uploaders.custom_uploaders.clone();
            lg.set_description(
                items
                    .is_empty()
                    .then_some("No custom uploaders yet. Create one or import a .sxcu file."),
            );
            for (i, item) in items.iter().enumerate() {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&item.name).as_str())
                    .subtitle(
                        glib::markup_escape_text(&format!(
                            "{} {} · {}",
                            item.request_method, item.request_url, item.destination_type
                        ))
                        .as_str(),
                    )
                    .activatable(true)
                    .build();
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                let w2 = w.downgrade();
                let reload = Rc::downgrade(me);
                row.connect_activated(move |_| {
                    if let (Some(w), Some(reload)) = (w2.upgrade(), reload.upgrade()) {
                        push_editor(&w, i, reload);
                    }
                });
                lg.add(&row);
                rows.borrow_mut().push(row.downgrade());
            }
        })
    };

    let new = adw::ButtonRow::builder()
        .title("New custom uploader")
        .start_icon_name("list-add-symbolic")
        .build();
    {
        let reload = reload.clone();
        let w = win.downgrade();
        new.connect_activated(move |_| {
            let a = app();
            let idx = {
                let mut cfg = a.config.borrow_mut();
                let list = &cfg.uploaders.custom_uploaders;
                // A name no other uploader has (add_custom would replace a same-named one).
                let name = (list.len() + 1..)
                    .map(|n| format!("New uploader {n}"))
                    .find(|n| !list.iter().any(|c| c.name == *n))
                    .unwrap_or_default();
                // new_default sets FileFormName to "file" (the serde default is empty, as in ShareX).
                cfg.uploaders
                    .add_custom(CustomUploaderItem::new_default(name))
            };
            reload();
            if let Some(w) = w.upgrade() {
                push_editor(&w, idx, reload.clone());
            }
        });
    }
    let import = adw::ButtonRow::builder()
        .title("Import .sxcu file…")
        .start_icon_name("document-open-symbolic")
        .build();
    {
        let reload = reload.clone();
        import.connect_activated(move |_| {
            let reload = reload.clone();
            crate::task::glib_spawn(async move {
                for p in
                    crate::ui::dialogs::open_files_dialog(&app(), "Import custom uploaders").await
                {
                    import_sxcu(&app(), &p);
                }
                reload();
            });
        });
    }
    let from_clip = adw::ButtonRow::builder()
        .title("Import from clipboard")
        .start_icon_name("edit-paste-symbolic")
        .build();
    {
        let reload = reload.clone();
        let w = win.downgrade();
        from_clip.connect_activated(move |_| {
            let reload = reload.clone();
            let w = w.clone();
            crate::task::glib_spawn(async move {
                if let crate::clipboard::ClipContent::Text(t) = crate::clipboard::read().await {
                    match CustomUploaderItem::from_json(&t) {
                        Ok(item) => {
                            app().config.borrow_mut().uploaders.add_custom(item);
                            app().save_config();
                            reload();
                        }
                        Err(e) => {
                            if let Some(w) = w.upgrade() {
                                toast(&w, &format!("{e:#}"));
                            }
                        }
                    }
                }
            });
        });
    }
    let from_url = adw::ButtonRow::builder()
        .title("Import from URL…")
        .start_icon_name("web-browser-symbolic")
        .build();
    {
        let reload = reload.clone();
        let w = win.downgrade();
        from_url.connect_activated(move |_| {
            let reload = reload.clone();
            let w = w.clone();
            crate::task::glib_spawn(async move {
                let Some(url) = crate::ui::dialogs::text_input(
                    &app(),
                    "Import .sxcu from URL",
                    "",
                    "Import",
                    "URL",
                    "",
                    false,
                )
                .await
                else {
                    return;
                };
                let res = crate::task::blocking(move || -> anyhow::Result<CustomUploaderItem> {
                    let text = crate::upload::http::send_text(
                        crate::upload::http::client().get(url.trim()),
                    )?;
                    CustomUploaderItem::from_json(&text)
                })
                .await;
                match res {
                    Ok(item) => {
                        app().config.borrow_mut().uploaders.add_custom(item);
                        app().save_config();
                        reload();
                    }
                    Err(e) => {
                        if let Some(w) = w.upgrade() {
                            toast(&w, &format!("{e:#}"));
                        }
                    }
                }
            });
        });
    }
    actions.add(&new);
    actions.add(&import);
    actions.add(&from_clip);
    actions.add(&from_url);
    reload();
    {
        let reload = Rc::downgrade(&reload);
        a.on_config_changed(move || {
            let Some(reload) = reload.upgrade() else {
                return false;
            };
            reload();
            true
        });
    }
    win.connect_closed(|_| {
        app().save_config();
    });
    crate::ui::register_dialog(KEY, &win);
    win.present(crate::ui::parent_window().as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, HotkeySetting, Job};

    fn item(name: &str) -> CustomUploaderItem {
        CustomUploaderItem {
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn rename_rewrites_all_references() {
        let mut cfg = Config::default();
        cfg.app.default_task.destinations.image = "custom:Old".into();
        cfg.app.default_task.destinations.text = "custom:Other".into();
        let mut h = HotkeySetting::new(Job::RectangleRegion, "");
        h.task.destinations.file = "custom:Old".into();
        cfg.hotkeys.hotkeys.push(h);
        cfg.app.secondary_image_uploaders = vec!["imgur".into(), "custom:Old".into()];

        rename_custom_refs(&mut cfg, "Old", "New");

        assert_eq!(cfg.app.default_task.destinations.image, "custom:New");
        assert_eq!(cfg.app.default_task.destinations.text, "custom:Other");
        assert_eq!(cfg.hotkeys.hotkeys[0].task.destinations.file, "custom:New");
        assert_eq!(cfg.app.secondary_image_uploaders, ["imgur", "custom:New"]);
    }

    #[test]
    fn names_must_be_unique_and_non_empty() {
        let list = [item("A"), item("B")];
        assert!(custom_name_available(&list, "A", "A"));
        assert!(custom_name_available(&list, "A", "C"));
        assert!(!custom_name_available(&list, "A", "B"));
        assert!(!custom_name_available(&list, "A", "  "));
    }

    #[test]
    fn locate_prefers_index_then_name() {
        let list = [item("A"), item("B"), item("C")];
        assert_eq!(locate_custom(&list, 1, "B"), Some(1));
        // "B" moved after an earlier entry was removed.
        assert_eq!(locate_custom(&list[1..], 1, "B"), Some(0));
        assert_eq!(locate_custom(&list, 1, "Z"), None);
        assert_eq!(locate_custom(&list, 9, "C"), Some(2));
    }
}
