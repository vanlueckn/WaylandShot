//! ShareX-style region selector: a full-screen layer-shell overlay on every monitor showing
//! the frozen screen, with window detection, crosshair, magnifier and size info.
//! Also used for window / monitor picking and the screen colour picker.

use crate::capture::{OutputInfo, Rect, Screenshot, WindowInfo};
use crate::imgutil;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Drag a rectangle; click on a highlighted window selects the window.
    Region,
    /// Drag a rectangle without magnifier/window detection.
    RegionLight,
    Window,
    Monitor,
    ColorPick,
}

#[derive(Clone)]
pub struct Options {
    pub mode: Mode,
    pub magnifier: bool,
    pub magnifier_zoom: u32,
    pub crosshair: bool,
    pub info: bool,
    pub detect_windows: bool,
    pub shade_alpha: f64,
    /// Hint shown at the top of the screen.
    pub hint: String,
}

impl Options {
    pub fn from_settings(mode: Mode, s: &crate::config::CaptureSettings) -> Self {
        let light = mode == Mode::RegionLight;
        Self {
            mode,
            magnifier: s.region_show_magnifier && !light,
            magnifier_zoom: s.region_magnifier_zoom.clamp(2, 32),
            crosshair: s.region_show_crosshair && !light,
            info: s.region_show_info,
            detect_windows: s.region_detect_windows && !light,
            shade_alpha: s.region_shade_alpha,
            hint: String::new(),
        }
    }
}

pub enum Selection {
    Region {
        rect: Rect,
        window: Option<WindowInfo>,
    },
    Color {
        rgba: [u8; 4],
    },
    Cancelled,
}

struct State {
    opts: Options,
    shot: Option<Rc<Screenshot>>,
    windows: Vec<WindowInfo>,
    outputs: Vec<OutputInfo>,
    /// Pointer in layout coordinates.
    pointer: Option<(f64, f64)>,
    drag_start: Option<(f64, f64)>,
    dragging: bool,
    areas: Vec<gtk::DrawingArea>,
    windows_gtk: Vec<gtk::Window>,
    callback: Option<Box<dyn FnOnce(Selection)>>,
}

impl State {
    fn selection_rect(&self) -> Option<Rect> {
        let (s, p) = (self.drag_start?, self.pointer?);
        self.dragging.then(|| Rect::from_points(s, p))
    }

    /// Window or monitor under the pointer when not dragging.
    fn hover_rect(&self) -> Option<(Rect, Option<WindowInfo>)> {
        if self.dragging {
            return None;
        }
        let (x, y) = self.pointer?;
        match self.opts.mode {
            Mode::Monitor => self
                .outputs
                .iter()
                .find(|o| o.rect.contains(x, y))
                .map(|o| (o.rect, None)),
            Mode::Window | Mode::Region
                if self.opts.detect_windows || self.opts.mode == Mode::Window =>
            {
                let w = self.windows.iter().find(|w| w.rect.contains(x, y))?;
                // Clip to the monitor the window is on.
                let mon = self
                    .outputs
                    .iter()
                    .find(|o| o.rect.contains(x, y))
                    .map(|o| o.rect);
                let r = mon.and_then(|m| w.rect.intersect(&m)).unwrap_or(w.rect);
                Some((r, Some(w.clone())))
            }
            _ => None,
        }
    }

    fn redraw(&self) {
        for a in &self.areas {
            a.queue_draw();
        }
    }

    fn finish(&mut self, sel: Selection) {
        for w in self.windows_gtk.drain(..) {
            w.close();
        }
        self.areas.clear();
        if let Some(cb) = self.callback.take() {
            // Let the compositor remove the overlay before the caller captures the screen.
            glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || cb(sel));
        }
    }
}

const CSS: &str = "window.ws-overlay, window.ws-overlay > * { background: transparent; }";

/// Show the selector. `shot` is the frozen screen (None = transparent overlay, live screen).
pub fn select(
    app: &adw::Application,
    shot: Option<Rc<Screenshot>>,
    windows: Vec<WindowInfo>,
    opts: Options,
    callback: impl FnOnce(Selection) + 'static,
) {
    let Some(display) = gdk::Display::default() else {
        callback(Selection::Cancelled);
        return;
    };
    thread_local! {
        static CSS_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if !CSS_INSTALLED.replace(true) {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let state = Rc::new(RefCell::new(State {
        opts,
        shot,
        windows,
        outputs: crate::capture::gdk_outputs(),
        pointer: None,
        drag_start: None,
        dragging: false,
        areas: Vec::new(),
        windows_gtk: Vec::new(),
        callback: Some(Box::new(callback)),
    }));

    let monitors = display.monitors();
    for i in 0..monitors.n_items() {
        let Some(monitor) = monitors.item(i).and_downcast::<gdk::Monitor>() else {
            continue;
        };
        let g = monitor.geometry();
        let mrect = Rect::new(g.x(), g.y(), g.width(), g.height());
        let win = build_window(app, &monitor, mrect, &state);
        win.present();
    }
}

fn build_window(
    app: &adw::Application,
    monitor: &gdk::Monitor,
    mrect: Rect,
    state: &Rc<RefCell<State>>,
) -> gtk::Window {
    let win = gtk::Window::builder()
        .application(app)
        .decorated(false)
        .build();
    win.add_css_class("ws-overlay");
    if gtk4_layer_shell::is_supported() {
        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_monitor(Some(monitor));
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::Exclusive);
        win.set_namespace(Some("waylandshot-selection"));
    } else {
        // GNOME (no wlr-layer-shell): a fullscreen undecorated toplevel per monitor.
        win.set_title(Some("WaylandShot selection"));
        win.fullscreen_on_monitor(monitor);
    }

    // Pre-render this monitor's part of the frozen screenshot.
    let background: Option<(cairo::ImageSurface, f64)> =
        state.borrow().shot.as_ref().and_then(|s| {
            s.crop(&mrect)
                .map(|img| (imgutil::to_surface(&img), s.scale()))
        });

    let area = gtk::DrawingArea::new();
    area.set_cursor_from_name(Some("crosshair"));
    area.set_can_focus(true);
    area.set_focusable(true);
    {
        let state = state.clone();
        area.set_draw_func(move |_, cr, _w, _h| {
            draw(cr, &state.borrow(), mrect, background.as_ref());
        });
    }

    let to_layout = move |x: f64, y: f64| (x + mrect.x as f64, y + mrect.y as f64);

    let motion = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        motion.connect_motion(move |_, x, y| {
            let mut s = state.borrow_mut();
            s.pointer = Some(to_layout(x, y));
            s.redraw();
        });
    }
    {
        let state = state.clone();
        motion.connect_enter(move |_, x, y| {
            let mut s = state.borrow_mut();
            s.pointer = Some(to_layout(x, y));
            s.redraw();
        });
    }
    area.add_controller(motion);

    let drag = gtk::GestureDrag::new();
    drag.set_button(gdk::BUTTON_PRIMARY);
    {
        let state = state.clone();
        drag.connect_drag_begin(move |_, x, y| {
            let mut s = state.borrow_mut();
            let p = to_layout(x, y);
            s.drag_start = Some(p);
            s.pointer = Some(p);
            s.dragging = false;
            s.redraw();
        });
    }
    {
        let state = state.clone();
        drag.connect_drag_update(move |g, dx, dy| {
            let mut s = state.borrow_mut();
            if let Some((sx, sy)) = g.start_point() {
                s.pointer = Some(to_layout(sx + dx, sy + dy));
            }
            if (dx.abs() > 3.0 || dy.abs() > 3.0)
                && matches!(s.opts.mode, Mode::Region | Mode::RegionLight)
            {
                s.dragging = true;
            }
            s.redraw();
        });
    }
    {
        let state = state.clone();
        drag.connect_drag_end(move |g, dx, dy| {
            let mut s = state.borrow_mut();
            if let Some((sx, sy)) = g.start_point() {
                s.pointer = Some(to_layout(sx + dx, sy + dy));
            }
            let result = if s.dragging {
                s.selection_rect()
                    .filter(|r| r.w > 1 && r.h > 1)
                    .map(|rect| Selection::Region { rect, window: None })
            } else {
                click_result(&s)
            };
            s.dragging = false;
            s.drag_start = None;
            match result {
                Some(r) => s.finish(r),
                None => s.redraw(),
            }
        });
    }
    area.add_controller(drag);

    // Right click cancels (like ShareX).
    let right = gtk::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let state = state.clone();
        right.connect_pressed(move |_, _, _, _| {
            let mut s = state.borrow_mut();
            if s.dragging {
                s.dragging = false;
                s.drag_start = None;
                s.redraw();
            } else {
                s.finish(Selection::Cancelled);
            }
        });
    }
    area.add_controller(right);

    // Mouse wheel changes magnifier zoom.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    {
        let state = state.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let mut s = state.borrow_mut();
            let z = s.opts.magnifier_zoom as f64 * if dy < 0.0 { 1.25 } else { 0.8 };
            s.opts.magnifier_zoom = (z.round() as u32).clamp(2, 32);
            s.redraw();
            glib::Propagation::Stop
        });
    }
    area.add_controller(scroll);

    let keys = gtk::EventControllerKey::new();
    {
        let state = state.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let mut s = state.borrow_mut();
            match key {
                gdk::Key::Escape => s.finish(Selection::Cancelled),
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                    if let Some(r) = click_result(&s) {
                        s.finish(r);
                    }
                }
                gdk::Key::m => {
                    s.opts.magnifier = !s.opts.magnifier;
                    s.redraw();
                }
                gdk::Key::c if s.opts.mode != Mode::ColorPick => {
                    s.opts.crosshair = !s.opts.crosshair;
                    s.redraw();
                }
                gdk::Key::w => {
                    s.opts.detect_windows = !s.opts.detect_windows;
                    s.redraw();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }
    win.add_controller(keys);

    win.set_child(Some(&area));
    let mut s = state.borrow_mut();
    s.areas.push(area);
    s.windows_gtk.push(win.clone());
    win
}

fn click_result(s: &State) -> Option<Selection> {
    let (x, y) = s.pointer?;
    match s.opts.mode {
        Mode::ColorPick => {
            let rgba = s.shot.as_ref().and_then(|shot| shot.pixel(x, y))?;
            Some(Selection::Color { rgba })
        }
        _ => s
            .hover_rect()
            .map(|(rect, window)| Selection::Region { rect, window }),
    }
}

fn draw(cr: &cairo::Context, s: &State, m: Rect, bg: Option<&(cairo::ImageSurface, f64)>) {
    let (w, h) = (m.w as f64, m.h as f64);
    // Frozen screen.
    if let Some((surface, scale)) = bg {
        cr.save().ok();
        cr.scale(1.0 / scale, 1.0 / scale);
        cr.set_source_surface(surface, 0.0, 0.0).ok();
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
        cr.restore().ok();
    }
    let local = |r: &Rect| Rect::new(r.x - m.x, r.y - m.y, r.w, r.h);
    let sel = s
        .selection_rect()
        .or_else(|| s.hover_rect().map(|(r, _)| r));

    // Shade everything except the selection.
    if s.opts.mode != Mode::ColorPick {
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.rectangle(0.0, 0.0, w, h);
        if let Some(r) = sel.as_ref().map(local) {
            cr.rectangle(r.x as f64, r.y as f64, r.w as f64, r.h as f64);
        }
        cr.set_source_rgba(0.0, 0.0, 0.0, s.opts.shade_alpha);
        cr.fill().ok();
        cr.set_fill_rule(cairo::FillRule::Winding);
    }

    // Selection / hover outline.
    if let Some(r) = sel.as_ref().map(local) {
        let dragging = s.selection_rect().is_some();
        cr.set_line_width(if dragging { 1.0 } else { 3.0 });
        cr.set_source_rgba(0.21, 0.52, 0.89, 1.0);
        cr.rectangle(
            r.x as f64 + 0.5,
            r.y as f64 + 0.5,
            r.w as f64 - 1.0,
            r.h as f64 - 1.0,
        );
        cr.stroke().ok();
        if dragging {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
            cr.set_dash(&[4.0, 4.0], 0.0);
            cr.rectangle(
                r.x as f64 + 0.5,
                r.y as f64 + 0.5,
                r.w as f64 - 1.0,
                r.h as f64 - 1.0,
            );
            cr.stroke().ok();
            cr.set_dash(&[], 0.0);
        }
        if s.opts.info {
            let full = sel.unwrap();
            let text = format!("{} × {}", full.w, full.h);
            let (tx, ty) = (r.x as f64, (r.y as f64 - 8.0).max(18.0));
            label(cr, &text, tx, ty, false);
        }
    }

    let Some((px, py)) = s.pointer else { return };
    let (lx, ly) = (px - m.x as f64, py - m.y as f64);
    let on_this = lx >= 0.0 && ly >= 0.0 && lx < w && ly < h;

    // Hint text.
    if !s.opts.hint.is_empty() && on_this {
        label(cr, &s.opts.hint, w / 2.0, 30.0, true);
    }
    if !on_this {
        return;
    }
    // Key legend, until the user starts dragging.
    if s.selection_rect().is_none() {
        label(cr, key_legend(s.opts.mode), w / 2.0, h - 48.0, true);
    }

    if s.opts.crosshair {
        cr.set_line_width(1.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.55);
        cr.move_to(0.0, ly.floor() + 0.5);
        cr.line_to(w, ly.floor() + 0.5);
        cr.move_to(lx.floor() + 0.5, 0.0);
        cr.line_to(lx.floor() + 0.5, h);
        cr.stroke().ok();
    }

    if s.opts.magnifier || s.opts.mode == Mode::ColorPick {
        if let Some(shot) = &s.shot {
            draw_magnifier(
                cr,
                shot,
                s.opts.magnifier_zoom,
                px,
                py,
                lx,
                ly,
                w,
                h,
                s.opts.info,
            );
        }
    } else if s.opts.info && s.selection_rect().is_none() {
        label(
            cr,
            &format!("X: {}  Y: {}", px as i32, py as i32),
            lx + 16.0,
            ly + 32.0,
            false,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_magnifier(
    cr: &cairo::Context,
    shot: &Screenshot,
    zoom: u32,
    px: f64,
    py: f64,
    lx: f64,
    ly: f64,
    w: f64,
    h: f64,
    info: bool,
) {
    const CELLS: i32 = 15;
    let zoom = zoom as f64;
    let size = CELLS as f64 * zoom;
    // Position: bottom-right of the cursor, flipped near screen edges.
    let mut mx = lx + 20.0;
    let mut my = ly + 20.0;
    if mx + size > w {
        mx = lx - 20.0 - size;
    }
    if my + size + 44.0 > h {
        my = ly - 20.0 - size - 44.0;
    }
    let scale = shot.scale();
    // Sample native pixels around the pointer.
    let cx = ((px - shot.area.x as f64) * scale).floor() as i64;
    let cy = ((py - shot.area.y as f64) * scale).floor() as i64;
    cr.save().ok();
    cr.rectangle(mx, my, size, size);
    cr.clip();
    let half = CELLS / 2;
    for j in -half..=half {
        for i in -half..=half {
            let (sx, sy) = (cx + i as i64, cy + j as i64);
            let c = if sx >= 0
                && sy >= 0
                && (sx as u32) < shot.image.width()
                && (sy as u32) < shot.image.height()
            {
                shot.image.get_pixel(sx as u32, sy as u32).0
            } else {
                [0, 0, 0, 255]
            };
            cr.set_source_rgb(
                c[0] as f64 / 255.0,
                c[1] as f64 / 255.0,
                c[2] as f64 / 255.0,
            );
            cr.rectangle(
                mx + (i + half) as f64 * zoom,
                my + (j + half) as f64 * zoom,
                zoom,
                zoom,
            );
            cr.fill().ok();
        }
    }
    // Grid.
    if zoom >= 6.0 {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.15);
        cr.set_line_width(1.0);
        for k in 0..=CELLS {
            let o = k as f64 * zoom;
            cr.move_to(mx + o, my);
            cr.line_to(mx + o, my + size);
            cr.move_to(mx, my + o);
            cr.line_to(mx + size, my + o);
        }
        cr.stroke().ok();
    }
    // Centre pixel.
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
    cr.set_line_width(2.0);
    cr.rectangle(mx + half as f64 * zoom, my + half as f64 * zoom, zoom, zoom);
    cr.stroke().ok();
    cr.restore().ok();
    // Frame.
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.set_line_width(2.0);
    cr.rectangle(mx, my, size, size);
    cr.stroke().ok();

    if info {
        let color = shot.pixel(px, py).unwrap_or([0, 0, 0, 255]);
        let text = format!(
            "X: {}  Y: {}\n{}  rgb({}, {}, {})",
            px as i32,
            py as i32,
            imgutil::hex(color),
            color[0],
            color[1],
            color[2]
        );
        label(cr, &text, mx, my + size + 8.0, false);
        // Colour swatch.
        cr.set_source_rgb(
            color[0] as f64 / 255.0,
            color[1] as f64 / 255.0,
            color[2] as f64 / 255.0,
        );
        cr.rectangle(mx + size - 18.0, my + size + 10.0, 16.0, 16.0);
        cr.fill().ok();
    }
}

fn key_legend(mode: Mode) -> &'static str {
    match mode {
        Mode::Region => "Drag to select  ·  Click a window  ·  Esc: cancel",
        Mode::RegionLight => "Drag to select  ·  Esc: cancel",
        Mode::Window => "Click a window  ·  Esc: cancel",
        Mode::Monitor => "Click a monitor  ·  Esc: cancel",
        Mode::ColorPick => "Click to pick the color  ·  Esc: cancel",
    }
}

/// Text in a rounded dark box. `y` is the top of the box.
fn label(cr: &cairo::Context, text: &str, x: f64, y: f64, centered: bool) {
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(12.0);
    let lines: Vec<&str> = text.lines().collect();
    let width = lines
        .iter()
        .filter_map(|l| cr.text_extents(l).ok())
        .map(|e| e.x_advance())
        .fold(0.0, f64::max);
    let line_h = 16.0;
    let (bw, bh) = (width + 14.0, lines.len() as f64 * line_h + 8.0);
    let bx = if centered { x - bw / 2.0 } else { x };
    rounded(cr, bx, y, bw, bh, 5.0);
    cr.set_source_rgba(0.08, 0.08, 0.1, 0.85);
    cr.fill().ok();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    for (i, l) in lines.iter().enumerate() {
        cr.move_to(bx + 7.0, y + 4.0 + 12.0 + i as f64 * line_h);
        cr.show_text(l).ok();
    }
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}
