//! Hotkey settings (workflows): job, trigger, per-workflow task settings, portal registration
//! and compositor config export.

use crate::app::{App, app};
use crate::config::{HotkeySetting, Job};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// Keys that only modify other keys (or toggle a lock) and cannot be a trigger on their own.
const IGNORED_KEYS: &[&str] = &[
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
    "Hyper_L",
    "Hyper_R",
    "ISO_Level3_Shift",
    "ISO_Level5_Shift",
    "Caps_Lock",
    "Shift_Lock",
    "Num_Lock",
    "Scroll_Lock",
];

/// The modifiers that matter for shortcuts (the set of `gtk::accelerator_get_default_mod_mask`):
/// lock states such as Caps Lock / Num Lock are dropped.
fn shortcut_mods(mods: gdk::ModifierType) -> gdk::ModifierType {
    mods & (gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::HYPER_MASK
        | gdk::ModifierType::META_MASK)
}

/// Convert a key press into XDG shortcut syntax ("CTRL+SHIFT+Print"). `key` should already be
/// the unshifted key (see [`unshifted_key`]); letters are normalised here so Shift / Caps Lock
/// do not change the name.
fn trigger_from(key: gdk::Key, mods: gdk::ModifierType) -> Option<String> {
    let name = key.to_lower().name()?.to_string();
    if IGNORED_KEYS.contains(&name.as_str()) {
        return None;
    }
    let mods = shortcut_mods(mods);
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

/// With Shift held GTK reports the shifted keysym (Shift+1 → `exclam`). Shortcuts are named
/// after the unshifted key, so look up the level-0 keysym of the hardware key in the active
/// layout. Without Shift the reported key is kept (e.g. keypad digits with Num Lock).
fn unshifted_key(
    c: &gtk::EventControllerKey,
    key: gdk::Key,
    keycode: u32,
    mods: gdk::ModifierType,
) -> gdk::Key {
    if !mods.contains(gdk::ModifierType::SHIFT_MASK) {
        return key;
    }
    let layout = c
        .current_event()
        .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
        .map(|e| e.layout() as i32);
    let Some(display) = gdk::Display::default() else {
        return key;
    };
    display
        .map_keycode(keycode)
        .and_then(|entries| {
            entries
                .into_iter()
                .find(|(k, _)| k.level() == 0 && layout.is_none_or(|l| k.group() == l))
                .map(|(_, v)| v)
        })
        .unwrap_or(key)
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
    keys.connect_key_pressed(move |c, key, keycode, mods| {
        let Some(win) = w.upgrade() else {
            return glib::Propagation::Stop;
        };
        let mods = shortcut_mods(mods);
        match key {
            gdk::Key::Escape => win.close(),
            gdk::Key::BackSpace if mods.is_empty() => {
                done(String::new());
                win.close();
            }
            _ => {
                if let Some(t) = trigger_from(unshifted_key(c, key, keycode, mods), mods) {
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

/// Whether `a` and `b` are the same workflow entry as far as the hotkey rows are concerned
/// (everything except the per-workflow task settings, which the task settings dialog edits).
fn same_workflow(a: &HotkeySetting, b: &HotkeySetting) -> bool {
    a.job == b.job
        && a.description == b.description
        && a.trigger == b.trigger
        && a.enabled == b.enabled
        && a.use_default_settings == b.use_default_settings
}

fn trigger_label(trigger: &str, none: &str) -> String {
    if trigger.is_empty() {
        none.to_string()
    } else {
        glib::markup_escape_text(trigger).to_string()
    }
}

fn workflow_row(
    win: &adw::PreferencesDialog,
    i: usize,
    h: &HotkeySetting,
    rebuild: Rc<dyn Fn()>,
) -> adw::ExpanderRow {
    let exp = adw::ExpanderRow::builder()
        .title(glib::markup_escape_text(&h.display_name()).as_str())
        .subtitle(trigger_label(&h.trigger, "No hotkey"))
        .show_enable_switch(true)
        .enable_expansion(h.enabled)
        .build();
    // The entry this row was built for. Edits only apply while `hotkeys[i]` still is that
    // entry; otherwise the list changed elsewhere (another dialog, an import) and the rows
    // are rebuilt instead of overwriting a different workflow.
    let known = Rc::new(RefCell::new(h.clone()));
    let update: Rc<dyn Fn(&dyn Fn(&mut HotkeySetting))> = {
        let known = known.clone();
        let rebuild = rebuild.clone();
        Rc::new(move |f: &dyn Fn(&mut HotkeySetting)| {
            let a = app();
            let applied = {
                let mut cfg = a.config.borrow_mut();
                match cfg.hotkeys.hotkeys.get_mut(i) {
                    Some(h) if same_workflow(h, &known.borrow()) => {
                        f(h);
                        *known.borrow_mut() = h.clone();
                        true
                    }
                    _ => false,
                }
            };
            if !applied {
                rebuild();
            }
        })
    };
    {
        let update = update.clone();
        exp.connect_enable_expansion_notify(move |e| {
            let v = e.enables_expansion();
            update(&|h| h.enabled = v)
        });
    }

    let (model, jobs) = job_model();
    let job_row = adw::ComboRow::builder()
        .title("Task")
        .model(&model)
        .expression(crate::ui::string_expression())
        .enable_search(true)
        .build();
    if let Some(pos) = jobs.iter().position(|j| *j == h.job) {
        job_row.set_selected(pos as u32);
    }
    {
        let exp = exp.downgrade();
        let update = update.clone();
        job_row.connect_selected_notify(move |r| {
            if let Some(job) = jobs.get(r.selected() as usize).copied() {
                update(&|h| h.job = job);
                if let Some(e) = exp.upgrade() {
                    e.set_title(glib::markup_escape_text(job.label()).as_str());
                }
            }
        });
    }
    exp.add_row(&job_row);

    let desc = adw::EntryRow::builder()
        .title("Description (optional)")
        .text(&h.description)
        .build();
    {
        let update = update.clone();
        desc.connect_changed(move |r| {
            let t = r.text().to_string();
            update(&|h| h.description = t.clone());
        });
    }
    exp.add_row(&desc);

    let trig = adw::ActionRow::builder()
        .title("Hotkey")
        .subtitle(trigger_label(&h.trigger, "None"))
        .build();
    let rec = gtk::Button::with_label("Change…");
    rec.set_valign(gtk::Align::Center);
    {
        let win = win.downgrade();
        let trig = trig.downgrade();
        let exp = exp.downgrade();
        let update = update.clone();
        rec.connect_clicked(move |_| {
            let Some(w) = win.upgrade() else { return };
            let trig = trig.clone();
            let exp = exp.clone();
            let update = update.clone();
            record_trigger(&w, move |t| {
                update(&|h| h.trigger = t.clone());
                if let Some(r) = trig.upgrade() {
                    r.set_subtitle(&trigger_label(&t, "None"));
                }
                if let Some(e) = exp.upgrade() {
                    e.set_subtitle(&trigger_label(&t, "No hotkey"));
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
        let update = update.clone();
        use_default.connect_active_notify(move |r| {
            let v = r.is_active();
            // Read the defaults before `update` borrows the configuration mutably.
            let defaults = app().config.borrow().app.default_task.clone();
            update(&|h| {
                if !v && h.use_default_settings {
                    // Start from the current defaults.
                    h.task = defaults.clone();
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
    cmd.connect_clicked(move |_| {
        // Read the entry at click time: "use default settings" changes the command.
        let h = app().config.borrow().hotkeys.hotkeys.get(i).cloned();
        if let Some(h) = h {
            crate::clipboard::set_text(&crate::hotkeys::command_for(i, &h));
        }
    });
    let del = gtk::Button::with_label("Remove");
    del.add_css_class("destructive-action");
    del.connect_clicked(move |b| {
        // The rebuild runs from idle; ignore further clicks until then.
        b.set_sensitive(false);
        {
            let a = app();
            let mut cfg = a.config.borrow_mut();
            let list = &mut cfg.hotkeys.hotkeys;
            if list
                .get(i)
                .is_some_and(|h| same_workflow(h, &known.borrow()))
            {
                list.remove(i);
            }
        }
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

const DIALOG_KEY: &str = "hotkeys";

pub fn open(_a: &App) {
    if crate::ui::present_existing(DIALOG_KEY) {
        return;
    }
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
        .start_icon_name("document-properties-symbolic")
        .build();
    export.connect_activated(|_| config_dialog(&app()));
    let reregister = adw::ButtonRow::builder()
        .title("Register hotkeys with the desktop portal")
        .start_icon_name("view-refresh-symbolic")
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

    // Rows are tracked weakly and the rebuild only refers to itself weakly, so nothing here
    // keeps the dialog alive once it is closed.
    let rows: Rc<RefCell<Vec<glib::WeakRef<adw::ExpanderRow>>>> = Rc::default();
    let rebuild = {
        let group = group.downgrade();
        let win = win.downgrade();
        crate::ui::self_ref_fn(move |me| {
            let (Some(group), Some(win)) = (group.upgrade(), win.upgrade()) else {
                return;
            };
            for r in rows.borrow_mut().drain(..) {
                if let Some(r) = r.upgrade() {
                    group.remove(&r);
                }
            }
            let list = app().config.borrow().hotkeys.hotkeys.clone();
            for (i, h) in list.iter().enumerate() {
                let r = workflow_row(&win, i, h, crate::ui::deferred(me));
                group.add(&r);
                rows.borrow_mut().push(r.downgrade());
            }
        })
    };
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
    crate::ui::register_dialog(DIALOG_KEY, &win);
    win.present(crate::ui::parent_window().as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdk::ModifierType as M;

    #[test]
    fn trigger_plain_and_modified_keys() {
        assert_eq!(
            trigger_from(gdk::Key::Print, M::empty()).as_deref(),
            Some("Print")
        );
        assert_eq!(
            trigger_from(gdk::Key::Print, M::CONTROL_MASK | M::SHIFT_MASK).as_deref(),
            Some("CTRL+SHIFT+Print")
        );
        assert_eq!(
            trigger_from(gdk::Key::_4, M::SUPER_MASK).as_deref(),
            Some("LOGO+4")
        );
    }

    #[test]
    fn trigger_letters_ignore_case() {
        // Shift+a reports "A"; Caps Lock reports "A" with LOCK_MASK.
        assert_eq!(
            trigger_from(gdk::Key::A, M::SHIFT_MASK).as_deref(),
            Some("SHIFT+A")
        );
        assert_eq!(
            trigger_from(gdk::Key::A, M::LOCK_MASK).as_deref(),
            Some("A")
        );
        assert_eq!(trigger_from(gdk::Key::a, M::empty()).as_deref(), Some("A"));
    }

    #[test]
    fn lock_states_are_not_modifiers() {
        assert!(shortcut_mods(M::LOCK_MASK).is_empty());
        assert_eq!(
            shortcut_mods(M::LOCK_MASK | M::CONTROL_MASK | M::BUTTON1_MASK),
            M::CONTROL_MASK
        );
    }

    #[test]
    fn modifier_and_lock_keys_alone_are_ignored() {
        for k in [
            gdk::Key::Shift_L,
            gdk::Key::Control_R,
            gdk::Key::Caps_Lock,
            gdk::Key::Num_Lock,
            gdk::Key::Scroll_Lock,
        ] {
            assert_eq!(trigger_from(k, M::empty()), None, "{k:?}");
        }
    }

    #[test]
    fn workflow_identity_ignores_task_settings() {
        let a = HotkeySetting::new(Job::RectangleRegion, "Print");
        let mut b = a.clone();
        b.task.show_notification = !b.task.show_notification;
        assert!(same_workflow(&a, &b));
        b.trigger = "SHIFT+Print".into();
        assert!(!same_workflow(&a, &b));
    }
}
