//! Pin to screen: borderless, always-on-top floating images (layer-shell overlay where
//! supported, a plain undecorated window otherwise).

#![allow(dead_code)]

use super::effects::{to_surface_fitted, to_texture};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const SHADOW_MARGIN: i32 = 14;
const MIN_ZOOM: f64 = 0.05;
const MAX_ZOOM: f64 = 16.0;

thread_local! {
    static PINS: RefCell<Vec<glib::WeakRef<gtk::Window>>> = const { RefCell::new(Vec::new()) };
}

struct Pin {
    /// Weak: the window keeps the `Pin` alive, not the other way round.
    window: glib::WeakRef<gtk::Window>,
    area: gtk::DrawingArea,
    frame: gtk::Box,
    img: RgbaImage,
    /// Display surface; downscaled when the image exceeds cairo's size limit.
    surface: gtk::cairo::ImageSurface,
    /// Device scale of the monitor (image pixels per logical pixel at 100 %).
    device_scale: f64,
    zoom: Cell<f64>,
    layer: bool,
    /// Window position (layer-shell margins).
    pos: Cell<(i32, i32)>,
    shadow: Cell<bool>,
    /// A move was sent and not painted yet (throttles drag updates to the frame rate).
    move_pending: Cell<bool>,
}

impl Pin {
    fn logical_size(&self) -> (i32, i32) {
        let f = self.zoom.get() / self.device_scale;
        (
            ((self.img.width() as f64 * f).round() as i32).max(8),
            ((self.img.height() as f64 * f).round() as i32).max(8),
        )
    }

    fn set_zoom(&self, z: f64) {
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom.set(z);
        let (w, h) = self.logical_size();
        self.area.set_content_width(w);
        self.area.set_content_height(h);
        // let the window shrink with its content
        if let Some(w) = self.window.upgrade() {
            w.set_default_size(1, 1);
        }
        self.area.queue_draw();
    }

    fn move_to(&self, x: i32, y: i32) {
        self.pos.set((x, y));
        if self.layer
            && let Some(w) = self.window.upgrade()
        {
            w.set_margin(Edge::Left, x);
            w.set_margin(Edge::Top, y);
        }
    }

    fn close(&self) {
        if let Some(w) = self.window.upgrade() {
            w.close();
        }
    }

    fn set_shadow(&self, on: bool) {
        self.shadow.set(on);
        if on {
            self.frame.add_css_class("pin-shadow");
        } else {
            self.frame.remove_css_class("pin-shadow");
        }
    }

    fn copy(&self) {
        WidgetExt::display(&self.area)
            .clipboard()
            .set_texture(&to_texture(&self.img));
    }

    fn save_as(self: &Rc<Self>) {
        let name = format!(
            "pin-{}.png",
            jiff::ZonedDateTime::now().strftime("%Y-%m-%d_%H-%M-%S")
        );
        let dlg = gtk::FileDialog::builder()
            .title("Save pinned image")
            .initial_name(name)
            .build();
        let pin = self.clone();
        let parent = self.window.upgrade();
        dlg.save(parent.as_ref(), gio::Cancellable::NONE, move |r| {
            if let Some(p) = r.ok().and_then(|f| f.path())
                && let Err(e) = super::thumbnailer::save_image(&pin.img, &p, 95)
            {
                super::host::with(|h| (h.notify)("Save failed", &e.to_string()));
            }
        });
    }
}

fn install_css() {
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "window.waylandshot-pin { background: transparent; box-shadow: none; }
         .pin-frame { margin: 0; }
         .pin-frame.pin-shadow { margin: 14px; box-shadow: 0 3px 12px 2px rgba(0,0,0,0.45); }
         .pin-frame.pin-border { outline: 2px solid @accent_bg_color; outline-offset: -2px; }
         .pin-toolbar { border-radius: 999px; padding: 3px; }
         .pin-toolbar button { min-width: 32px; min-height: 32px; padding: 0; }",
    );
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &d,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Pin an image to the screen, centred on the first monitor.
pub fn pin_image(app: &impl IsA<gtk::Application>, img: RgbaImage) {
    pin_image_at(app, img, None);
}

/// Pin an image at a logical screen position (top-left), or centred when `None`.
pub fn pin_image_at(app: &impl IsA<gtk::Application>, img: RgbaImage, pos: Option<(i32, i32)>) {
    let Some((surface, _)) = to_surface_fitted(&img) else {
        super::host::with(|h| {
            (h.notify)(
                "Cannot pin image",
                &format!("{} × {} px is too large", img.width(), img.height()),
            )
        });
        return;
    };
    install_css();
    let window = gtk::Window::builder()
        .application(app)
        .title("Pinned image")
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("waylandshot-pin");
    let layer = gtk4_layer_shell::is_supported();
    if layer {
        window.init_layer_shell();
        window.set_namespace(Some("waylandshot-pin"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_exclusive_zone(-1);
    }

    let monitor = gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gdk::Monitor>();
    let device_scale = monitor.as_ref().map(|m| m.scale()).unwrap_or(1.0).max(1.0);

    let area = gtk::DrawingArea::new();
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("pin-frame");
    frame.add_css_class("pin-border");
    frame.append(&area);

    let pin = Rc::new(Pin {
        window: window.downgrade(),
        area: area.clone(),
        frame: frame.clone(),
        surface,
        img,
        device_scale,
        zoom: Cell::new(1.0),
        layer,
        pos: Cell::new((0, 0)),
        shadow: Cell::new(true),
        move_pending: Cell::new(false),
    });
    pin.set_shadow(true);
    pin.set_zoom(1.0);

    // initial position
    let (w, h) = pin.logical_size();
    let start = pos.unwrap_or_else(|| {
        let g = monitor
            .as_ref()
            .map(|m| m.geometry())
            .unwrap_or(gdk::Rectangle::new(0, 0, 1920, 1080));
        let n = PINS.with(|p| p.borrow().iter().filter(|w| w.upgrade().is_some()).count()) as i32;
        (
            ((g.width() - w) / 2 - SHADOW_MARGIN + 24 * n).max(0),
            ((g.height() - h) / 2 - SHADOW_MARGIN + 24 * n).max(0),
        )
    });
    pin.move_to(start.0, start.1);

    area.set_draw_func(glib::clone!(
        #[weak]
        pin,
        move |_, cr, w, h| {
            let s = w as f64 / pin.surface.width() as f64;
            let sy = h as f64 / pin.surface.height() as f64;
            cr.scale(s, sy);
            let _ = cr.set_source_surface(&pin.surface, 0.0, 0.0);
            let filter = if s * pin.device_scale >= 2.0 {
                gtk::cairo::Filter::Nearest
            } else {
                gtk::cairo::Filter::Good
            };
            cr.source().set_filter(filter);
            let _ = cr.paint();
        }
    ));

    // hover toolbar
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    toolbar.add_css_class("osd");
    toolbar.add_css_class("pin-toolbar");
    let tb = |icon: &str, tip: &str| {
        let b = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .css_classes(["flat", "circular"])
            .build();
        toolbar.append(&b);
        b
    };
    let b_out = tb("zoom-out-symbolic", "Zoom out");
    let b_100 = tb("zoom-original-symbolic", "Zoom 100 %");
    let b_in = tb("zoom-in-symbolic", "Zoom in");
    let b_copy = tb("edit-copy-symbolic", "Copy");
    let b_save = tb("document-save-symbolic", "Save as…");
    let b_close = tb("window-close-symbolic", "Close");
    let revealer = gtk::Revealer::builder()
        .child(&toolbar)
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(4 + SHADOW_MARGIN)
        .margin_end(4 + SHADOW_MARGIN)
        .build();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&frame));
    overlay.add_overlay(&revealer);
    window.set_child(Some(&overlay));

    b_out.connect_clicked(glib::clone!(
        #[weak]
        pin,
        move |_| pin.set_zoom(pin.zoom.get() / 1.25)
    ));
    b_in.connect_clicked(glib::clone!(
        #[weak]
        pin,
        move |_| pin.set_zoom(pin.zoom.get() * 1.25)
    ));
    b_100.connect_clicked(glib::clone!(
        #[weak]
        pin,
        move |_| pin.set_zoom(1.0)
    ));
    b_copy.connect_clicked(glib::clone!(
        #[weak]
        pin,
        move |b| {
            pin.copy();
            // Brief check mark: the click visibly did something.
            b.set_icon_name("object-select-symbolic");
            let w = b.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
                if let Some(b) = w.upgrade() {
                    b.set_icon_name("edit-copy-symbolic");
                }
            });
        }
    ));
    b_save.connect_clicked(glib::clone!(
        #[weak]
        pin,
        move |_| pin.save_as()
    ));
    b_close.connect_clicked(glib::clone!(
        #[weak]
        window,
        move |_| window.close()
    ));

    let motion = gtk::EventControllerMotion::new();
    motion.connect_enter(glib::clone!(
        #[weak]
        revealer,
        move |_, _, _| revealer.set_reveal_child(true)
    ));
    motion.connect_leave(glib::clone!(
        #[weak]
        revealer,
        move |_| revealer.set_reveal_child(false)
    ));
    overlay.add_controller(motion);

    // drag to move
    let drag = gtk::GestureDrag::new();
    drag.set_button(gdk::BUTTON_PRIMARY);
    drag.connect_drag_update(glib::clone!(
        #[weak]
        pin,
        move |_, dx, dy| {
            if pin.move_pending.get() || (dx == 0.0 && dy == 0.0) {
                return;
            }
            if !pin.layer {
                return;
            }
            let (x, y) = pin.pos.get();
            // drag offsets are relative to the (moving) window, so apply them incrementally
            pin.move_to(x + dx.round() as i32, y + dy.round() as i32);
            pin.move_pending.set(true);
        }
    ));
    drag.connect_drag_begin(glib::clone!(
        #[weak]
        pin,
        move |g, _, _| {
            if !pin.layer {
                // regular toplevel: let the compositor move it
                if let (Some(tl), Some(dev)) = (
                    pin.window
                        .upgrade()
                        .and_then(|w| w.surface())
                        .and_downcast::<gdk::Toplevel>(),
                    g.device(),
                ) {
                    let (x, y) = g.start_point().unwrap_or((0.0, 0.0));
                    tl.begin_move(
                        &dev,
                        gdk::BUTTON_PRIMARY as i32,
                        x,
                        y,
                        g.current_event_time(),
                    );
                }
            }
        }
    ));
    area.add_tick_callback(glib::clone!(
        #[weak]
        pin,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |_, _| {
            pin.move_pending.set(false);
            glib::ControlFlow::Continue
        }
    ));
    area.add_controller(drag);

    // clicks: double-click closes, middle closes, right opens the menu
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let menu_model = build_menu();
    let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
    popover.set_parent(&overlay);
    popover.set_has_arrow(false);
    click.connect_pressed(glib::clone!(
        #[weak]
        window,
        #[weak]
        popover,
        move |g, n, x, y| {
            match g.current_button() {
                gdk::BUTTON_MIDDLE => window.close(),
                gdk::BUTTON_SECONDARY => {
                    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                }
                gdk::BUTTON_PRIMARY if n == 2 => window.close(),
                _ => {}
            }
        }
    ));
    overlay.add_controller(click);
    window.connect_destroy(move |_| popover.unparent());

    // wheel: zoom, Ctrl+wheel: opacity
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(glib::clone!(
        #[weak]
        pin,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |c, _, dy| {
            if dy == 0.0 {
                return glib::Propagation::Stop;
            }
            if c.current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                let o = (pin.frame.opacity() - dy.signum() * 0.1).clamp(0.1, 1.0);
                pin.frame.set_opacity(o);
            } else {
                let f = if dy < 0.0 { 1.1 } else { 1.0 / 1.1 };
                pin.set_zoom(pin.zoom.get() * f);
            }
            glib::Propagation::Stop
        }
    ));
    overlay.add_controller(scroll);

    // keyboard
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        pin,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, k, _, m| {
            let ctrl = m.contains(gdk::ModifierType::CONTROL_MASK);
            match k {
                gdk::Key::Escape => pin.close(),
                gdk::Key::c | gdk::Key::C if ctrl => pin.copy(),
                gdk::Key::s | gdk::Key::S if ctrl => pin.save_as(),
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                    pin.set_zoom(pin.zoom.get() * 1.25)
                }
                gdk::Key::minus | gdk::Key::KP_Subtract => pin.set_zoom(pin.zoom.get() / 1.25),
                gdk::Key::_0 | gdk::Key::KP_0 => pin.set_zoom(1.0),
                gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down if pin.layer => {
                    let step = if m.contains(gdk::ModifierType::SHIFT_MASK) {
                        10
                    } else {
                        1
                    };
                    let (x, y) = pin.pos.get();
                    let (dx, dy) = match k {
                        gdk::Key::Left => (-step, 0),
                        gdk::Key::Right => (step, 0),
                        gdk::Key::Up => (0, -step),
                        _ => (0, step),
                    };
                    pin.move_to(x + dx, y + dy);
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    window.add_controller(keys);

    // actions for the context menu
    let group = gio::SimpleActionGroup::new();
    let act = |name: &str, f: Box<dyn Fn(&Rc<Pin>)>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(
            #[weak]
            pin,
            move |_, _| f(&pin)
        ));
        group.add_action(&a);
    };
    act("copy", Box::new(|p| p.copy()));
    act("save", Box::new(|p| p.save_as()));
    act("zoom100", Box::new(|p| p.set_zoom(1.0)));
    act("close", Box::new(|p| p.close()));
    act("close-all", Box::new(|_| close_all_pins()));
    let opacity = gio::SimpleAction::new("opacity", Some(glib::VariantTy::INT32));
    opacity.connect_activate(glib::clone!(
        #[weak]
        pin,
        move |_, v| {
            if let Some(pct) = v.and_then(|v| v.get::<i32>()) {
                pin.frame.set_opacity(pct as f64 / 100.0);
            }
        }
    ));
    group.add_action(&opacity);
    let shadow = gio::SimpleAction::new_stateful("shadow", None, &true.to_variant());
    shadow.connect_activate(glib::clone!(
        #[weak]
        pin,
        move |a, _| {
            let on = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(true);
            a.set_state(&on.to_variant());
            pin.set_shadow(on);
        }
    ));
    group.add_action(&shadow);
    let border = gio::SimpleAction::new_stateful("border", None, &true.to_variant());
    border.connect_activate(glib::clone!(
        #[weak]
        pin,
        move |a, _| {
            let on = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(true);
            a.set_state(&on.to_variant());
            if on {
                pin.frame.add_css_class("pin-border")
            } else {
                pin.frame.remove_css_class("pin-border")
            }
        }
    ));
    group.add_action(&border);
    window.insert_action_group("pin", Some(&group));

    // keep the Pin alive with its window (no cycle: the Pin only holds a weak reference)
    // and register it
    window.connect_destroy(move |_| {
        let _ = &pin;
    });
    PINS.with(|p| {
        let mut p = p.borrow_mut();
        p.retain(|w| w.upgrade().is_some());
        p.push(window.downgrade());
    });
    window.present();
}

fn build_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    s1.append(Some("Copy"), Some("pin.copy"));
    s1.append(Some("Save as…"), Some("pin.save"));
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    s2.append(Some("Zoom 100 %"), Some("pin.zoom100"));
    let op = gio::Menu::new();
    for pct in [100, 80, 60, 40, 20] {
        let item = gio::MenuItem::new(Some(&format!("{pct} %")), None);
        item.set_action_and_target_value(Some("pin.opacity"), Some(&pct.to_variant()));
        op.append_item(&item);
    }
    s2.append_submenu(Some("Opacity"), &op);
    s2.append(Some("Shadow"), Some("pin.shadow"));
    s2.append(Some("Border"), Some("pin.border"));
    menu.append_section(None, &s2);
    let s3 = gio::Menu::new();
    s3.append(Some("Close"), Some("pin.close"));
    s3.append(Some("Close all pins"), Some("pin.close-all"));
    menu.append_section(None, &s3);
    menu
}

/// Close every open pin.
pub fn close_all_pins() {
    let wins: Vec<gtk::Window> = PINS.with(|p| {
        p.borrow_mut()
            .drain(..)
            .filter_map(|w| w.upgrade())
            .collect()
    });
    for w in wins {
        w.close();
    }
}

/// Number of open pins.
pub fn pin_count() -> usize {
    PINS.with(|p| p.borrow().iter().filter(|w| w.upgrade().is_some()).count())
}
