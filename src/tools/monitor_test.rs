#![allow(dead_code)]
//! Monitor test (ShareX "Monitor test"): fullscreen solid colours, gradients and patterns for
//! spotting dead pixels, backlight bleed, banding and geometry problems.

use adw::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use std::cell::Cell;
use std::rc::{Rc, Weak};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pattern {
    Solid(&'static str, [f64; 3]),
    Custom,
    Gradient(&'static str, [f64; 3], bool),
    Spectrum,
    Grid,
    Checkerboard,
}

const PATTERNS: &[Pattern] = &[
    Pattern::Solid("Black", [0.0, 0.0, 0.0]),
    Pattern::Solid("White", [1.0, 1.0, 1.0]),
    Pattern::Solid("Red", [1.0, 0.0, 0.0]),
    Pattern::Solid("Green", [0.0, 1.0, 0.0]),
    Pattern::Solid("Blue", [0.0, 0.0, 1.0]),
    Pattern::Solid("Gray 50%", [0.5, 0.5, 0.5]),
    Pattern::Custom,
    Pattern::Gradient("Horizontal gradient", [1.0, 1.0, 1.0], true),
    Pattern::Gradient("Vertical gradient", [1.0, 1.0, 1.0], false),
    Pattern::Gradient("Red gradient", [1.0, 0.0, 0.0], true),
    Pattern::Gradient("Green gradient", [0.0, 1.0, 0.0], true),
    Pattern::Gradient("Blue gradient", [0.0, 0.0, 1.0], true),
    Pattern::Spectrum,
    Pattern::Grid,
    Pattern::Checkerboard,
];

impl Pattern {
    fn name(self) -> &'static str {
        match self {
            Pattern::Solid(n, _) | Pattern::Gradient(n, _, _) => n,
            Pattern::Custom => "Custom color",
            Pattern::Spectrum => "Color spectrum",
            Pattern::Grid => "Grid",
            Pattern::Checkerboard => "Checkerboard",
        }
    }
}

const HELP: &str = "→ / Space / Left click: next    ← / Backspace / Right click: previous\n\
                    C / Middle click: choose custom color    H: toggle help    Esc / Q: exit";

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    area: gtk::DrawingArea,
    index: Cell<usize>,
    custom: Cell<[f64; 3]>,
    help: Cell<bool>,
}

impl Ui {
    fn step(&self, delta: isize) {
        let n = PATTERNS.len() as isize;
        let i = (self.index.get() as isize + delta).rem_euclid(n) as usize;
        self.index.set(i);
        self.flash_name();
        self.area.queue_draw();
    }

    fn flash_name(&self) {
        // Redraw once the OSD period is over so the pattern name disappears.
        let area = self.area.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1550), move || {
            if let Some(area) = area.upgrade() {
                area.queue_draw();
            }
        });
    }

    fn toggle_help(&self) {
        self.help.set(!self.help.get());
        self.area
            .set_cursor_from_name(if self.help.get() { None } else { Some("none") });
        self.area.queue_draw();
    }

    fn choose_custom(self: &Rc<Self>) {
        let [r, g, b] = self.custom.get();
        let initial = gdk::RGBA::new(r as f32, g as f32, b as f32, 1.0);
        let dialog = gtk::ColorDialog::builder()
            .title("Custom color")
            .with_alpha(false)
            .build();
        let w = Rc::downgrade(self);
        dialog.choose_rgba(
            self.win.upgrade().as_ref(),
            Some(&initial),
            None::<&gio::Cancellable>,
            move |res| {
                let (Some(ui), Ok(c)) = (w.upgrade(), res) else {
                    return;
                };
                ui.custom
                    .set([c.red() as f64, c.green() as f64, c.blue() as f64]);
                if let Some(i) = PATTERNS.iter().position(|p| *p == Pattern::Custom) {
                    ui.index.set(i);
                }
                ui.area.queue_draw();
            },
        );
    }

    fn draw(&self, cr: &cairo::Context, w: f64, h: f64, osd_visible: bool) {
        let pattern = PATTERNS[self.index.get()];
        match pattern {
            Pattern::Solid(_, [r, g, b]) => {
                cr.set_source_rgb(r, g, b);
                let _ = cr.paint();
            }
            Pattern::Custom => {
                let [r, g, b] = self.custom.get();
                cr.set_source_rgb(r, g, b);
                let _ = cr.paint();
            }
            Pattern::Gradient(_, [r, g, b], horizontal) => {
                let grad = if horizontal {
                    cairo::LinearGradient::new(0.0, 0.0, w, 0.0)
                } else {
                    cairo::LinearGradient::new(0.0, 0.0, 0.0, h)
                };
                grad.add_color_stop_rgb(0.0, 0.0, 0.0, 0.0);
                grad.add_color_stop_rgb(1.0, r, g, b);
                if cr.set_source(&grad).is_ok() {
                    let _ = cr.paint();
                }
            }
            Pattern::Spectrum => {
                let hue = cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                let stops = [
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 1.0, 1.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [1.0, 0.0, 0.0],
                ];
                for (i, [r, g, b]) in stops.iter().enumerate() {
                    hue.add_color_stop_rgb(i as f64 / 6.0, *r, *g, *b);
                }
                if cr.set_source(&hue).is_ok() {
                    let _ = cr.paint();
                }
                let shade = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
                shade.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
                shade.add_color_stop_rgba(0.5, 1.0, 1.0, 1.0, 0.0);
                shade.add_color_stop_rgba(0.5, 0.0, 0.0, 0.0, 0.0);
                shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
                if cr.set_source(&shade).is_ok() {
                    let _ = cr.paint();
                }
            }
            Pattern::Grid => {
                cr.set_source_rgb(0.0, 0.0, 0.0);
                let _ = cr.paint();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.set_line_width(1.0);
                let step = 32.0;
                let mut x = 0.0;
                while x <= w {
                    cr.move_to(x.floor() + 0.5, 0.0);
                    cr.line_to(x.floor() + 0.5, h);
                    x += step;
                }
                let mut y = 0.0;
                while y <= h {
                    cr.move_to(0.0, y.floor() + 0.5);
                    cr.line_to(w, y.floor() + 0.5);
                    y += step;
                }
                let _ = cr.stroke();
                // Border, centre cross and diagonals for geometry checks.
                cr.set_source_rgb(1.0, 0.2, 0.2);
                cr.set_line_width(2.0);
                cr.rectangle(1.0, 1.0, w - 2.0, h - 2.0);
                cr.move_to(w / 2.0, 0.0);
                cr.line_to(w / 2.0, h);
                cr.move_to(0.0, h / 2.0);
                cr.line_to(w, h / 2.0);
                cr.move_to(0.0, 0.0);
                cr.line_to(w, h);
                cr.move_to(w, 0.0);
                cr.line_to(0.0, h);
                let _ = cr.stroke();
                cr.arc(
                    w / 2.0,
                    h / 2.0,
                    h.min(w) / 2.0 - 2.0,
                    0.0,
                    std::f64::consts::TAU,
                );
                let _ = cr.stroke();
            }
            Pattern::Checkerboard => {
                cr.set_source_rgb(0.0, 0.0, 0.0);
                let _ = cr.paint();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                let s = 32.0;
                let (cols, rows) = ((w / s).ceil() as i64, (h / s).ceil() as i64);
                for row in 0..rows {
                    for col in 0..cols {
                        if (row + col) % 2 == 0 {
                            cr.rectangle(col as f64 * s, row as f64 * s, s, s);
                        }
                    }
                }
                let _ = cr.fill();
            }
        }

        let mut lines: Vec<String> = Vec::new();
        if self.help.get() || osd_visible {
            lines.push(format!(
                "{} ({}/{})",
                pattern.name(),
                self.index.get() + 1,
                PATTERNS.len()
            ));
        }
        if self.help.get() {
            lines.extend(HELP.lines().map(|l| l.trim().to_string()));
        }
        if !lines.is_empty() {
            draw_text_box(cr, w, h, &lines);
        }
    }
}

fn draw_text_box(cr: &cairo::Context, w: f64, h: f64, lines: &[String]) {
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(18.0);
    let line_h = 26.0;
    let widths: Vec<f64> = lines
        .iter()
        .map(|l| cr.text_extents(l).map(|e| e.x_advance()).unwrap_or(0.0))
        .collect();
    let box_w = widths.iter().cloned().fold(0.0, f64::max) + 40.0;
    let box_h = line_h * lines.len() as f64 + 24.0;
    let (x, y) = ((w - box_w) / 2.0, (h - box_h) / 2.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
    cr.rectangle(x, y, box_w, box_h);
    let _ = cr.fill();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    for (i, (l, lw)) in lines.iter().zip(&widths).enumerate() {
        cr.move_to((w - lw) / 2.0, y + 12.0 + line_h * (i as f64 + 0.75));
        let _ = cr.show_text(l);
    }
}

/// Open the fullscreen monitor test.
pub fn open_monitor_test(app: &adw::Application) {
    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .focusable(true)
        .build();
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Monitor Test")
        .content(&area)
        .build();

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        area: area.clone(),
        index: Cell::new(0),
        custom: Cell::new([0.5, 0.25, 0.75]),
        help: Cell::new(true),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    // OSD: pattern name shown for a moment after switching.
    let osd_until: Rc<Cell<Option<std::time::Instant>>> = Rc::new(Cell::new(None));
    let w = weak.clone();
    let until = osd_until.clone();
    area.set_draw_func(move |_, cr, width, height| {
        if let Some(ui) = w.upgrade() {
            let visible = until.get().is_some_and(|t| std::time::Instant::now() < t);
            ui.draw(cr, width as f64, height as f64, visible);
        }
    });
    let step = {
        let w = weak.clone();
        let until = osd_until.clone();
        move |delta: isize| {
            if let Some(ui) = w.upgrade() {
                until.set(Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(1500),
                ));
                ui.step(delta);
            }
        }
    };

    let keys = gtk::EventControllerKey::new();
    let w = weak.clone();
    let s = step.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(ui) = w.upgrade() else {
            return glib::Propagation::Proceed;
        };
        match key {
            gdk::Key::Escape | gdk::Key::q | gdk::Key::Q => {
                if let Some(win) = ui.win.upgrade() {
                    win.close();
                }
            }
            gdk::Key::Right
            | gdk::Key::Down
            | gdk::Key::space
            | gdk::Key::Return
            | gdk::Key::Page_Down
            | gdk::Key::n => s(1),
            gdk::Key::Left
            | gdk::Key::Up
            | gdk::Key::BackSpace
            | gdk::Key::Page_Up
            | gdk::Key::p => s(-1),
            gdk::Key::Home => {
                ui.index.set(0);
                s(0);
            }
            gdk::Key::h | gdk::Key::H | gdk::Key::F1 => ui.toggle_help(),
            gdk::Key::c | gdk::Key::C => ui.choose_custom(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);

    let click = gtk::GestureClick::builder().button(0).build();
    let w = weak.clone();
    let s = step.clone();
    click.connect_pressed(move |g, _, _, _| {
        let Some(ui) = w.upgrade() else { return };
        match g.current_button() {
            1 => s(1),
            3 => s(-1),
            2 => ui.choose_custom(),
            _ => {}
        }
    });
    area.add_controller(click);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let s = step.clone();
    scroll.connect_scroll(move |_, _, dy| {
        if dy > 0.0 {
            s(1);
        } else if dy < 0.0 {
            s(-1);
        }
        glib::Propagation::Stop
    });
    area.add_controller(scroll);

    keep_alive(&win, ui);
    win.fullscreen();
    win.present();
    area.grab_focus();
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_have_names_and_custom() {
        assert!(PATTERNS.contains(&Pattern::Custom));
        assert!(PATTERNS.iter().all(|p| !p.name().is_empty()));
    }
}
