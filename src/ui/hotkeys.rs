//! Hotkey settings (workflows): job, trigger, per-workflow task settings, portal registration
//! and compositor config export.

use crate::app::{App, app};
use crate::config::{HotkeySetting, Job};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::rc::Rc;

/// Convert a key press into XDG shortcut syntax ("CTRL+SHIFT+Print").
fn trigger_from(key: gdk::Key, mods: gdk::ModifierType) -> Option<String> {
    let name = key.name()?.to_string();
    if [
        "Control_L",
        "Control_R",
        "Shift_L",
        "Shift_R",
        "Alt_L",
        "Alt_R",
        "Super_L",
        "Super_R",
        "Meta_L",
        "Meta_R",
        "ISO_Level3_Shift",
    ]
    .contains(&name.as_str())
    {
        return None;
    }
    let mut parts = Vec::new();
    if mods.contains(gdk::ModifierType::CONTROL_MASK) {
        parts.push("CTRL");
    }
    if mods.contains(gdk::ModifierType::ALT_MASK) {
        parts.push("ALT");
    }
    if mods.contains(gdk::ModifierType::SHIFT_MASK) {
        parts.push("SHIFT");
    }
    if mods.contains(gdk::ModifierType::SUPER_MASK) || mods.contains(gdk::ModifierType::META_MASK) {
        parts.push("LOGO");
    }
    let key = if name.len() == 1 {
        name.to_ascii_uppercase()
    } else {
        name
    };
    Some(
        parts
            .into_iter()
            .map(String::from)
            .chain(std::iter::once(key))
            .collect::<Vec<_>>()
            .join("+"),
    )
}

/// Small window that records the next key combination.
fn record_trigger(parent: &adw::PreferencesDialog, done: impl Fn(String) + 'static) {
    let win = adw::Window::builder()
        .modal(true)
        .title("Press a key combination")
        .default_width(360)
        .default_height(160)
        .build();
    win.set_transient_for(parent.root().and_downcast::<gtk::Window>().as_ref());
    let status = adw::StatusPage::builder()
        .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
        .title("Press keys…")
        .description("Esc to cancel, Backspace to clear")
        .build();
    win.set_content(Some(&status));
    let keys = gtk::EventControllerKey::new();
    let w = win.downgrade();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(win) = w.upgrade() else {
            return glib::Propagation::Stop;
        };
        match key {
            gdk::Key::Escape => win.close(),
            gdk::Key::BackSpace if mods.is_empty() => {
                done(String::new());
                win.close();
            }
            _ => {
                if let Some(t) = trigger_from(key, mods) {
                    done(t);
                    win.close();
                }
            }
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    win.present();
}

fn job_model() -> (gtk::StringList, Vec<Job>) {
    let jobs: Vec<Job> = Job::ALL.to_vec();
    let labels: Vec<String> = jobs
        .iter()
        .map(|j| format!("{} › {}", j.category(), j.label()))
        .collect();
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    (gtk::StringList::new(&refs), jobs)
}

fn workflow_row(
    win: &adw::PreferencesDialog,
    i: usize,
    h: &HotkeySetting,
    rebuild: Rc<dyn Fn()>,
) -> adw::ExpanderRow {
    let exp = adw::ExpanderRow::builder()
        .title(glib::markup_escape_text(&h.display_name()).as_str())
        .subtitle(if h.trigger.is_empty() {
            "No hotkey".to_string()
        } else {
            h.trigger.clone()
        })
        .show_enable_switch(true)
        .enable_expansion(h.enabled)
        .build();
    let update = move |f: &dyn Fn(&mut HotkeySetting)| {
        let a = app();
        if let Some(h) = a.config.borrow_mut().hotkeys.hotkeys.get_mut(i) {
            f(h);
        }
    };
    exp.connect_enable_expansion_notify(move |e| update(&|h| h.enabled = e.enables_expansion()));

    let (model, jobs) = job_model();
    let job_row = adw::ComboRow::builder()
        .title("Task")
        .model(&model)
        .enable_search(true)
        .build();
    if let Some(pos) = jobs.iter().position(|j| *j == h.job) {
        job_row.set_selected(pos as u32);
    }
    {
        let exp = exp.downgrade();
        job_row.connect_selected_notify(move |r| {
            if let Some(job) = jobs.get(r.selected() as usize).copied() {
                update(&|h| h.job = job);
                if let Some(e) = exp.upgrade() {
                    e.set_title(job.label());
                }
            }
        });
    }
    exp.add_row(&job_row);

    let desc = adw::EntryRow::builder()
        .title("Description (optional)")
        .text(&h.description)
        .build();
    desc.connect_changed(move |r| {
        let t = r.text().to_string();
        update(&|h| h.description = t.clone());
    });
    exp.add_row(&desc);

    let trig = adw::ActionRow::builder()
        .title("Hotkey")
        .subtitle(if h.trigger.is_empty() {
            "None"
        } else {
            &h.trigger
        })
        .build();
    let rec = gtk::Button::with_label("Change…");
    rec.set_valign(gtk::Align::Center);
    {
        let win = win.downgrade();
        let trig = trig.downgrade();
        let exp = exp.downgrade();
        rec.connect_clicked(move |_| {
            let Some(w) = win.upgrade() else { return };
            let trig = trig.clone();
            let exp = exp.clone();
            record_trigger(&w, move |t| {
                update(&|h| h.trigger = t.clone());
                let label = if t.is_empty() {
                    "None".to_string()
                } else {
                    t.clone()
                };
                if let Some(r) = trig.upgrade() {
                    r.set_subtitle(&label);
                }
                if let Some(e) = exp.upgrade() {
                    e.set_subtitle(&label);
                }
            });
        });
    }
    trig.add_suffix(&rec);
    exp.add_row(&trig);

    let use_default = adw::SwitchRow::builder()
        .title("Use default task settings")
        .active(h.use_default_settings)
        .build();
    let settings_btn = adw::ButtonRow::builder()
        .title("Task settings for this workflow…")
        .sensitive(!h.use_default_settings)
        .build();
    {
        let sb = settings_btn.downgrade();
        use_default.connect_active_notify(move |r| {
            let v = r.is_active();
            update(&|h| {
                if !v && h.use_default_settings {
                    // Start from the current defaults.
                    h.task = app().config.borrow().app.default_task.clone();
                }
                h.use_default_settings = v;
            });
            if let Some(b) = sb.upgrade() {
                b.set_sensitive(!v);
            }
        });
    }
    settings_btn
        .connect_activated(move |_| crate::ui::settings::open_task_settings(&app(), Some(i)));
    exp.add_row(&use_default);
    exp.add_row(&settings_btn);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_margin_top(6);
    actions.set_margin_bottom(6);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_end(6);
    let run = gtk::Button::with_label("Run now");
    run.connect_clicked(move |_| app().run_workflow(i));
    let cmd = gtk::Button::with_label("Copy command");
    {
        let h = h.clone();
        cmd.connect_clicked(move |_| {
            crate::clipboard::set_text(&crate::hotkeys::command_for(i, &h))
        });
    }
    let del = gtk::Button::with_label("Remove");
    del.add_css_class("destructive-action");
    del.connect_clicked(move |_| {
        app().config.borrow_mut().hotkeys.hotkeys.remove(i);
        rebuild();
    });
    actions.append(&run);
    actions.append(&cmd);
    actions.append(&del);
    let row = gtk::ListBoxRow::builder()
        .child(&actions)
        .activatable(false)
        .build();
    exp.add_row(&row);
    exp
}

fn config_dialog(a: &App) {
    let (win, view, _) = crate::ui::tool_window(&a.gtk, "Compositor key bindings", 720, 480);
    let stack = adw::ViewStack::new();
    let cfg = a.config.borrow().hotkeys.clone();
    let mut tabs = vec![
        ("hyprland", "Hyprland"),
        ("hyprland-lua", "Hyprland (Lua)"),
        ("sway", "Sway / i3"),
        ("niri", "niri"),
    ];
    if crate::hotkeys::hyprland_uses_lua() {
        tabs.swap(0, 1);
    }
    for (id, title) in tabs {
        let text = crate::hotkeys::config_snippet(id, &cfg);
        let tv = gtk::TextView::builder()
            .editable(false)
            .monospace(true)
            .top_margin(10)
            .left_margin(10)
            .build();
        tv.buffer().set_text(&text);
        let copy = gtk::Button::with_label("Copy");
        copy.set_halign(gtk::Align::End);
        copy.set_margin_end(10);
        copy.set_margin_bottom(10);
        copy.connect_clicked(move |_| crate::clipboard::set_text(&text));
        let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
        b.append(
            &gtk::ScrolledWindow::builder()
                .child(&tv)
                .vexpand(true)
                .build(),
        );
        b.append(&copy);
        stack.add_titled(&b, Some(id), title);
    }
    let kde = adw::StatusPage::builder()
        .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
        .title("KDE Plasma / GNOME")
        .description("Hotkeys are registered through the GlobalShortcuts portal. Plasma shows them under System Settings → Shortcuts → WaylandShot, where they can be changed. You can also add a custom shortcut that runs e.g. \"waylandshot region\".")
        .build();
    stack.add_titled(&kde, Some("kde"), "KDE / GNOME");
    let switcher = adw::ViewSwitcher::builder()
        .stack(&stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.append(&switcher);
    b.append(&stack);
    view.set_content(Some(&b));
    win.present();
}

pub fn open(_a: &App) {
    let win = adw::PreferencesDialog::builder()
        .title("Hotkey settings")
        .content_width(720)
        .content_height(680)
        .build();
    let page = adw::PreferencesPage::new();
    let info = adw::PreferencesGroup::builder()
        .description(format!(
            "Wayland does not let apps grab keys directly. WaylandShot registers these workflows with the desktop's GlobalShortcuts portal, and every workflow can also be bound in your compositor to a command such as \"waylandshot region\". Detected desktop: {}.",
            crate::capture::Compositor::detect().name()
        ))
        .build();
    let export = adw::ButtonRow::builder()
        .title("Show compositor key binding config…")
        .build();
    export.connect_activated(|_| config_dialog(&app()));
    let reregister = adw::ButtonRow::builder()
        .title("Register hotkeys with the desktop portal")
        .build();
    reregister.connect_activated(|_| {
        let a = app();
        crate::hotkeys::register_portal(&a.config.borrow().hotkeys);
    });
    info.add(&export);
    info.add(&reregister);
    page.add(&info);

    let group = adw::PreferencesGroup::builder().title("Workflows").build();
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    add.set_tooltip_text(Some("Add workflow"));
    group.set_header_suffix(Some(&add));
    page.add(&group);
    win.add(&page);

    let rows: Rc<std::cell::RefCell<Vec<adw::ExpanderRow>>> = Rc::default();
    let rebuild_cell: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let rebuild: Rc<dyn Fn()> = {
        let group = group.downgrade();
        let win = win.downgrade();
        let rows = rows.clone();
        let cell = rebuild_cell.clone();
        Rc::new(move || {
            let (Some(group), Some(win)) = (group.upgrade(), win.upgrade()) else {
                return;
            };
            for r in rows.borrow_mut().drain(..) {
                group.remove(&r);
            }
            let list = app().config.borrow().hotkeys.hotkeys.clone();
            let rb = cell.borrow().clone().unwrap();
            for (i, h) in list.iter().enumerate() {
                let rb2 = rb.clone();
                let r = workflow_row(
                    &win,
                    i,
                    h,
                    Rc::new(move || {
                        let rb = rb2.clone();
                        glib::idle_add_local_once(move || rb());
                    }),
                );
                group.add(&r);
                rows.borrow_mut().push(r);
            }
        })
    };
    *rebuild_cell.borrow_mut() = Some(rebuild.clone());
    {
        let rebuild = rebuild.clone();
        add.connect_clicked(move |_| {
            app()
                .config
                .borrow_mut()
                .hotkeys
                .hotkeys
                .push(HotkeySetting::new(Job::RectangleRegion, ""));
            rebuild();
        });
    }
    rebuild();
    win.connect_closed(|_| {
        let a = app();
        a.save_config();
        if a.config.borrow().app.register_portal_shortcuts {
            crate::hotkeys::register_portal(&a.config.borrow().hotkeys);
        }
    });
    win.present(crate::ui::parent_window().as_ref());
}
