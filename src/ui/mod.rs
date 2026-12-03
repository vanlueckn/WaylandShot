//! User interface (libadwaita).

pub mod destinations;
pub mod dialogs;
pub mod history;
pub mod hotkeys;
pub mod main_window;
pub mod settings;

use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

const CSS: &str = r#"
.task-card { border-radius: 10px; padding: 6px; }
.task-card picture { border-radius: 6px; }
.task-status-error { color: @error_color; }
.task-status-done { color: @success_color; }
.sidebar-menu button { padding: 8px 12px; font-weight: normal; }
.sidebar-menu separator { margin: 6px 12px; }
.sidebar-heading { margin: 12px 12px 4px 12px; }
.sidebar-heading:first-child { margin-top: 6px; }
.thumb-frame { background: alpha(@window_fg_color, 0.05); border-radius: 8px; }
window.ws-floating-toolbar { background: transparent; }
.ws-floating-bar { border-radius: 999px; padding: 4px 4px 4px 14px; }
.ws-floating-bar button { border-radius: 999px; }
"#;

pub fn install_css() {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// A standalone libadwaita window with header bar, returned with its content box.
pub fn tool_window(
    app: &adw::Application,
    title: &str,
    width: i32,
    height: i32,
) -> (adw::Window, adw::ToolbarView, adw::HeaderBar) {
    let win = adw::Window::builder()
        .application(app)
        .title(title)
        .default_width(width)
        .default_height(height)
        .build();
    let view = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    view.add_top_bar(&header);
    win.set_content(Some(&view));
    let keys = gtk::EventControllerKey::new();
    let w = win.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            if let Some(w) = w.upgrade() {
                w.close();
            }
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    win.add_controller(keys);
    (win, view, header)
}

/// Parent window for dialogs: the main window when it is open.
pub fn parent_window() -> Option<gtk::Window> {
    let a = crate::app::app();
    let w = a
        .main_window
        .borrow()
        .as_ref()
        .and_then(|w| w.upgrade())
        .filter(|w| w.is_visible());
    w.map(|w| w.upcast())
}

thread_local! {
    /// Open single-instance dialogs by key (see [`present_existing`]).
    static OPEN_DIALOGS: RefCell<HashMap<String, glib::WeakRef<adw::Dialog>>> =
        RefCell::new(HashMap::new());
}

/// Bring an already open dialog registered under `key` to the front. Returns false when no
/// such dialog is open, in which case the caller builds a new one and calls
/// [`register_dialog`].
pub fn present_existing(key: &str) -> bool {
    let existing = OPEN_DIALOGS.with(|m| m.borrow().get(key).and_then(|w| w.upgrade()));
    let Some(d) = existing else {
        return false;
    };
    match d.root().and_downcast::<gtk::Window>() {
        Some(w) => w.present(),
        None => d.present(parent_window().as_ref()),
    }
    true
}

/// Remember `dialog` as the open instance for `key` until it is closed.
pub fn register_dialog(key: &str, dialog: &impl IsA<adw::Dialog>) {
    let dialog = dialog.upcast_ref::<adw::Dialog>();
    OPEN_DIALOGS.with(|m| {
        m.borrow_mut().insert(key.to_string(), dialog.downgrade());
    });
    let key = key.to_string();
    dialog.connect_closed(move |d| {
        OPEN_DIALOGS.with(|m| {
            let mut m = m.borrow_mut();
            if m.get(&key).and_then(|w| w.upgrade()).as_ref() == Some(d) {
                m.remove(&key);
            }
        });
    });
}

/// Expression for searching drop-downs / combo rows backed by a `gtk::StringList`.
pub fn string_expression() -> gtk::Expression {
    gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<&gtk::Expression>,
        "string",
    )
    .upcast()
}

/// A callback that receives a strong reference to itself (e.g. a list rebuild whose rows want
/// to trigger the next rebuild) without forming an `Rc` cycle: it only keeps a weak reference
/// to itself, so it lives exactly as long as its other owners (usually widget signal handlers).
pub fn self_ref_fn(f: impl Fn(&Rc<dyn Fn()>) + 'static) -> Rc<dyn Fn()> {
    let empty: Weak<dyn Fn()> = Weak::<fn()>::new();
    let cell: Rc<RefCell<Weak<dyn Fn()>>> = Rc::new(RefCell::new(empty));
    let c = cell.clone();
    let rc: Rc<dyn Fn()> = Rc::new(move || {
        let me = c.borrow().upgrade();
        if let Some(me) = me {
            f(&me);
        }
    });
    *cell.borrow_mut() = Rc::downgrade(&rc);
    rc
}

/// A callback that runs `f` from an idle handler (after the current signal has returned) if
/// `f` is still alive then. Holds only a weak reference to `f`.
pub fn deferred(f: &Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    let w = Rc::downgrade(f);
    Rc::new(move || {
        let w = w.clone();
        glib::idle_add_local_once(move || {
            if let Some(f) = w.upgrade() {
                f();
            }
        });
    })
}
