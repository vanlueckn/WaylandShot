#![allow(dead_code)]
//! Screen ruler (ShareX "Ruler"): a fullscreen layer-shell overlay where you drag to measure a
//! rectangle (size, position, diagonal, angle), optionally on top of a frozen screenshot.

use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::{Rc, Weak};

/// A measurement in (physical) pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measurement {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub diagonal: f64,
    /// Angle of the drag direction in degrees, counter-clockwise from the positive x axis
    /// (screen y points down, so dragging up-right gives 0..90).
    pub angle: f64,
}

impl Measurement {
    /// Measure between two points given in logical coordinates; `scale` converts logical to
    /// physical pixels.
    pub fn between(a: (f64, f64), b: (f64, f64), scale: f64) -> Self {
        let px = |v: f64| (v * scale).round() as i64;
        let (x0, y0, x1, y1) = (px(a.0), px(a.1), px(b.0), px(b.1));
        let (width, height) = ((x1 - x0).abs(), (y1 - y0).abs());
        let diagonal = ((width * width + height * height) as f64).sqrt();
        let angle = if x0 == x1 && y0 == y1 {
            0.0
        } else {
            ((-(y1 - y0)) as f64)
                .atan2((x1 - x0) as f64)
                .to_degrees()
                .rem_euclid(360.0)
        };
        Measurement {
            x: x0.min(x1),
            y: y0.min(y1),
            width,
            height,
            diagonal,
            angle,
        }
    }

    /// `WxH`, as copied with Ctrl+C.
    pub fn size_text(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("{} × {} px", self.width, self.height),
            format!("X: {}  Y: {}", self.x, self.y),
            format!("Diagonal: {:.1} px", self.diagonal),
            format!("Angle: {:.1}°", self.angle),
        ]
    }
}

const HINT: &str = "Drag to measure  ·  Arrows: adjust  ·  Ctrl+C: copy size  ·  Esc: close";

struct Ui {
    win: glib::WeakRef<gtk::Window>,
    area: gtk::DrawingArea,
    /// Physical pixels of the screenshot texture (overrides the surface scale).
    texture_width: Option<i32>,
    start: Cell<Option<(f64, f64)>>,
    end: Cell<Option<(f64, f64)>>,
    cursor: Cell<Option<(f64, f64)>>,
    dragging: Cell<bool>,
    copied: Cell<bool>,
}

impl Ui {
    fn scale(&self) -> f64 {
        let w = self.area.width();
        if let (Some(tw), true) = (self.texture_width, w > 0) {
            return tw as f64 / w as f64;
        }
        self.area
            .native()
            .and_then(|n| n.surface())
            .map(|s| s.scale())
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0)
    }

    fn measurement(&self) -> Option<Measurement> {
        Some(Measurement::between(
            self.start.get()?,
            self.end.get()?,
            self.scale(),
        ))
    }

    fn copy(self: &Rc<Self>) {
        if let Some(m) = self.measurement() {
            self.area.clipboard().set_text(&m.size_text());
            self.copied.set(true);
            self.area.queue_draw();
            let w = Rc::downgrade(self);
            glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                if let Some(ui) = w.upgrade() {
                    ui.copied.set(false);
                    ui.area.queue_draw();
                }
            });
        }
    }

    fn nudge(&self, dx: f64, dy: f64) {
        let (Some(_), Some((x, y))) = (self.start.get(), self.end.get()) else {
            return;
        };
        let s = self.scale();
        self.end.set(Some((x + dx / s, y + dy / s)));
        self.copied.set(false);
        self.area.queue_draw();
    }

    fn draw(&self, cr: &cairo::Context, w: f64, h: f64) {
        let scale = self.scale();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.3);
        cr.rectangle(0.0, 0.0, w, h);
        let sel = match (self.start.get(), self.end.get()) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        };
        if let Some((a, b)) = sel {
            cr.rectangle(
                a.0.min(b.0),
                a.1.min(b.1),
                (b.0 - a.0).abs(),
                (b.1 - a.1).abs(),
            );
        }
        let _ = cr.fill();
        cr.set_fill_rule(cairo::FillRule::Winding);
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(12.0);

        // Crosshair while not dragging.
        if let (Some((cx, cy)), false) = (self.cursor.get(), self.dragging.get()) {
            cr.set_line_width(1.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.6);
            cr.move_to(cx.floor() + 0.5, 0.0);
            cr.line_to(cx.floor() + 0.5, h);
            cr.move_to(0.0, cy.floor() + 0.5);
            cr.line_to(w, cy.floor() + 0.5);
            let _ = cr.stroke();
            let label = format!("{}, {}", (cx * scale).round(), (cy * scale).round());
            label_box(cr, w, h, cx + 14.0, cy + 14.0, &[label]);
        }

        if let Some((a, b)) = sel {
            let (x, y) = (a.0.min(b.0), a.1.min(b.1));
            let (rw, rh) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
            // Border (dark outline + light line for contrast on any background).
            cr.set_line_width(3.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
            cr.rectangle(x.floor() + 0.5, y.floor() + 0.5, rw.round(), rh.round());
            let _ = cr.stroke();
            cr.set_line_width(1.0);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.rectangle(x.floor() + 0.5, y.floor() + 0.5, rw.round(), rh.round());
            let _ = cr.stroke();
            // Diagonal in drag direction.
            cr.set_dash(&[6.0, 4.0], 0.0);
            cr.set_source_rgba(1.0, 0.85, 0.2, 0.9);
            cr.move_to(a.0, a.1);
            cr.line_to(b.0, b.1);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
            draw_ticks(cr, x, y, rw, rh, scale);

            if let Some(m) = self.measurement() {
                let mut lines = m.lines();
                if self.copied.get() {
                    lines.push(format!("Copied \"{}\"", m.size_text()));
                }
                label_box(cr, w, h, x + rw + 10.0, y + rh + 10.0, &lines);
            }
        }

        // Hint at the top.
        cr.set_font_size(14.0);
        let tw = cr.text_extents(HINT).map(|e| e.x_advance()).unwrap_or(0.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.7);
        rounded_rect(cr, (w - tw) / 2.0 - 12.0, 12.0, tw + 24.0, 28.0, 6.0);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to((w - tw) / 2.0, 31.0);
        let _ = cr.show_text(HINT);
    }
}

/// Tick marks along all four edges: every 10 px (small), 50 px (medium), 100 px (large, with a
/// label on the top and left edge). Spacing is in physical pixels.
fn draw_ticks(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, scale: f64) {
    let step = 10.0 / scale;
    cr.set_line_width(1.0);
    cr.set_font_size(10.0);
    let tick_len = |i: i64| {
        if i % 10 == 0 {
            12.0
        } else if i % 5 == 0 {
            8.0
        } else {
            4.0
        }
    };
    for horizontal in [true, false] {
        let len = if horizontal { w } else { h };
        let count = (len / step).floor() as i64;
        for i in 0..=count {
            let off = (i as f64 * step).floor() + 0.5;
            let t = tick_len(i);
            for (pass, color) in [(0, (0.0, 0.0, 0.0, 0.7)), (1, (1.0, 1.0, 1.0, 1.0))] {
                cr.set_source_rgba(color.0, color.1, color.2, color.3);
                let d = if pass == 0 { 1.0 } else { 0.0 };
                if horizontal {
                    cr.move_to(x + off + d, y);
                    cr.line_to(x + off + d, y + t);
                    cr.move_to(x + off + d, y + h);
                    cr.line_to(x + off + d, y + h - t);
                } else {
                    cr.move_to(x, y + off + d);
                    cr.line_to(x + t, y + off + d);
                    cr.move_to(x + w, y + off + d);
                    cr.line_to(x + w - t, y + off + d);
                }
                let _ = cr.stroke();
            }
            if i > 0 && i % 10 == 0 {
                let label = (i * 10).to_string();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                if horizontal {
                    cr.move_to(x + off + 2.0, y + 22.0);
                } else {
                    cr.move_to(x + 14.0, y + off + 4.0);
                }
                let _ = cr.show_text(&label);
            }
        }
    }
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// Text box near (x, y), kept inside the screen.
fn label_box(cr: &cairo::Context, sw: f64, sh: f64, x: f64, y: f64, lines: &[String]) {
    cr.set_font_size(13.0);
    let line_h = 18.0;
    let tw = lines
        .iter()
        .map(|l| cr.text_extents(l).map(|e| e.x_advance()).unwrap_or(0.0))
        .fold(0.0, f64::max);
    let (bw, bh) = (tw + 16.0, line_h * lines.len() as f64 + 10.0);
    let bx = x.min(sw - bw - 4.0).max(4.0);
    let by = y.min(sh - bh - 4.0).max(4.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
    rounded_rect(cr, bx, by, bw, bh, 5.0);
    let _ = cr.fill();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    for (i, l) in lines.iter().enumerate() {
        cr.move_to(bx + 8.0, by + 5.0 + line_h * (i as f64 + 0.78));
        let _ = cr.show_text(l);
    }
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

/// Add the ruler's CSS to the display once (not once per opened ruler).
fn install_css(display: &gdk::Display) {
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string("window.waylandshot-ruler { background: transparent; }");
    gtk::style_context_add_provider_for_display(
        display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Open the ruler overlay on the current monitor, optionally over a frozen `screenshot`
/// (measurements are then in screenshot pixels).
pub fn open_ruler(app: &adw::Application, screenshot: Option<gdk::Texture>) {
    let win = gtk::Window::builder()
        .application(app)
        .title("Ruler")
        .decorated(false)
        .css_classes(["waylandshot-ruler"])
        .build();

    install_css(&WidgetExt::display(&win));

    if gtk4_layer_shell::is_supported() {
        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_namespace(Some("waylandshot-ruler"));
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::Exclusive);
    } else {
        win.fullscreen();
    }

    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .can_focus(true)
        .focusable(true)
        .build();
    area.set_cursor_from_name(Some("crosshair"));
    let overlay = gtk::Overlay::new();
    let texture_width = screenshot.as_ref().map(|t| t.width());
    if let Some(tex) = &screenshot {
        let pic = gtk::Picture::builder()
            .paintable(tex)
            .content_fit(gtk::ContentFit::Fill)
            .can_shrink(true)
            .build();
        overlay.set_child(Some(&pic));
        overlay.add_overlay(&area);
    } else {
        overlay.set_child(Some(&area));
    }
    win.set_child(Some(&overlay));

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        area: area.clone(),
        texture_width,
        start: Cell::new(None),
        end: Cell::new(None),
        cursor: Cell::new(None),
        dragging: Cell::new(false),
        copied: Cell::new(false),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    let w = weak.clone();
    area.set_draw_func(move |_, cr, width, height| {
        if let Some(ui) = w.upgrade() {
            ui.draw(cr, width as f64, height as f64);
        }
    });

    let motion = gtk::EventControllerMotion::new();
    let w = weak.clone();
    motion.connect_motion(move |_, x, y| {
        if let Some(ui) = w.upgrade() {
            ui.cursor.set(Some((x, y)));
            ui.area.queue_draw();
        }
    });
    let w = weak.clone();
    motion.connect_leave(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.cursor.set(None);
            ui.area.queue_draw();
        }
    });
    area.add_controller(motion);

    let drag = gtk::GestureDrag::new();
    let w = weak.clone();
    drag.connect_drag_begin(move |_, x, y| {
        if let Some(ui) = w.upgrade() {
            ui.start.set(Some((x, y)));
            ui.end.set(Some((x, y)));
            ui.dragging.set(true);
            ui.copied.set(false);
            ui.area.queue_draw();
        }
    });
    let w = weak.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        if let Some(ui) = w.upgrade()
            && let Some((sx, sy)) = ui.start.get()
        {
            ui.end.set(Some((sx + dx, sy + dy)));
            ui.area.queue_draw();
        }
    });
    let w = weak.clone();
    drag.connect_drag_end(move |_, _, _| {
        if let Some(ui) = w.upgrade() {
            ui.dragging.set(false);
            ui.area.queue_draw();
        }
    });
    area.add_controller(drag);

    let keys = gtk::EventControllerKey::new();
    let w = weak.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        let Some(ui) = w.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let step = if state.contains(gdk::ModifierType::SHIFT_MASK) {
            10.0
        } else {
            1.0
        };
        match key {
            gdk::Key::Escape => {
                if let Some(win) = ui.win.upgrade() {
                    win.close();
                }
            }
            gdk::Key::c | gdk::Key::C if state.contains(gdk::ModifierType::CONTROL_MASK) => {
                ui.copy()
            }
            gdk::Key::Left => ui.nudge(-step, 0.0),
            gdk::Key::Right => ui.nudge(step, 0.0),
            gdk::Key::Up => ui.nudge(0.0, -step),
            gdk::Key::Down => ui.nudge(0.0, step),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);

    keep_alive(&win, ui);
    win.present();
    area.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurement() {
        let m = Measurement::between((10.0, 20.0), (40.0, 60.0), 1.0);
        assert_eq!((m.x, m.y, m.width, m.height), (10, 20, 30, 40));
        assert!((m.diagonal - 50.0).abs() < 1e-9);
        // Dragging right and down → negative y in math coords → 360 - 53.13.
        assert!((m.angle - 306.869_897_645).abs() < 1e-6);
        assert_eq!(m.size_text(), "30x40");

        let m = Measurement::between((100.0, 100.0), (50.0, 50.0), 2.0);
        assert_eq!((m.x, m.y, m.width, m.height), (100, 100, 100, 100));
        assert!((m.angle - 135.0).abs() < 1e-9);

        let m = Measurement::between((5.0, 5.0), (5.0, 5.0), 1.5);
        assert_eq!((m.width, m.height, m.angle), (0, 0, 0.0));
        let m = Measurement::between((0.0, 0.0), (10.0, 0.0), 1.0);
        assert_eq!(m.angle, 0.0);
        assert_eq!(m.lines()[0], "10 × 0 px");
    }
}
