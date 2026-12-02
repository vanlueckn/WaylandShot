//! User interface (libadwaita).

pub mod destinations;
pub mod dialogs;
pub mod history;
pub mod hotkeys;
pub mod main_window;
pub mod settings;

use adw::prelude::*;

const CSS: &str = r#"
.task-card { border-radius: 10px; padding: 6px; }
.task-card picture { border-radius: 6px; }
.task-status-error { color: @error_color; }
.task-status-done { color: @success_color; }
.sidebar-menu button { padding: 8px 12px; }
.thumb-frame { background: alpha(@window_fg_color, 0.05); border-radius: 8px; }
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
