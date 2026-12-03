#![allow(dead_code)]
//! Color picker tool (ShareX "Color picker").
//!
//! Also provides [`ColorFormat`] / [`format_color`] which the screen color picker uses to copy a
//! picked colour in the user's preferred format, and the persisted "recent colors" list.

use adw::prelude::*;
use gtk::{cairo, glib};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

// ---------------------------------------------------------------------------------------------
// Formats & conversions (pure logic)
// ---------------------------------------------------------------------------------------------

/// Text formats a colour can be copied in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ColorFormat {
    /// `#RRGGBB`
    #[default]
    Hex,
    /// `#RRGGBBAA`
    HexAlpha,
    /// `rgb(r, g, b)`
    Rgb,
    /// `rgba(r, g, b, a)` with `a` in 0..1
    Rgba,
    /// `hsb(h, s%, b%)` (a.k.a. HSV)
    Hsb,
    /// `hsl(h, s%, l%)`
    Hsl,
    /// `cmyk(c%, m%, y%, k%)`
    Cmyk,
    /// `0xRRGGBB` as a decimal integer
    Decimal,
}

impl ColorFormat {
    pub const ALL: [ColorFormat; 8] = [
        ColorFormat::Hex,
        ColorFormat::HexAlpha,
        ColorFormat::Rgb,
        ColorFormat::Rgba,
        ColorFormat::Hsb,
        ColorFormat::Hsl,
        ColorFormat::Cmyk,
        ColorFormat::Decimal,
    ];

    /// Human readable name (for settings dropdowns).
    pub fn label(self) -> &'static str {
        match self {
            ColorFormat::Hex => "HEX",
            ColorFormat::HexAlpha => "HEX + alpha",
            ColorFormat::Rgb => "RGB",
            ColorFormat::Rgba => "RGBA",
            ColorFormat::Hsb => "HSB / HSV",
            ColorFormat::Hsl => "HSL",
            ColorFormat::Cmyk => "CMYK",
            ColorFormat::Decimal => "Decimal",
        }
    }

    /// Whether the format carries the alpha channel.
    pub fn has_alpha(self) -> bool {
        matches!(self, ColorFormat::HexAlpha | ColorFormat::Rgba)
    }
}

/// Format an RGBA colour as text.
pub fn format_color(rgba: [u8; 4], fmt: ColorFormat) -> String {
    let [r, g, b, a] = rgba;
    match fmt {
        ColorFormat::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
        ColorFormat::HexAlpha => format!("#{r:02X}{g:02X}{b:02X}{a:02X}"),
        ColorFormat::Rgb => format!("rgb({r}, {g}, {b})"),
        ColorFormat::Rgba => format!("rgba({r}, {g}, {b}, {})", fmt_alpha(a)),
        ColorFormat::Hsb => {
            let (h, s, v) = rgb_to_hsv([r, g, b]);
            format!("hsb({}, {:.0}%, {:.0}%)", deg(h), s * 100.0, v * 100.0)
        }
        ColorFormat::Hsl => {
            let (h, s, l) = rgb_to_hsl([r, g, b]);
            format!("hsl({}, {:.0}%, {:.0}%)", deg(h), s * 100.0, l * 100.0)
        }
        ColorFormat::Cmyk => {
            let (c, m, y, k) = rgb_to_cmyk([r, g, b]);
            format!(
                "cmyk({:.0}%, {:.0}%, {:.0}%, {:.0}%)",
                c * 100.0,
                m * 100.0,
                y * 100.0,
                k * 100.0
            )
        }
        ColorFormat::Decimal => ((r as u32) << 16 | (g as u32) << 8 | b as u32).to_string(),
    }
}

fn deg(h: f64) -> i32 {
    (h.round() as i32).rem_euclid(360)
}

fn fmt_alpha(a: u8) -> String {
    let s = format!("{:.3}", a as f64 / 255.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

/// Parse text in the given format. Formats without alpha return alpha 255.
pub fn parse_color(text: &str, fmt: ColorFormat) -> Option<[u8; 4]> {
    let text = text.trim();
    match fmt {
        ColorFormat::Hex | ColorFormat::HexAlpha => parse_hex(text),
        ColorFormat::Decimal => {
            let v: u32 = text.parse().ok()?;
            (v <= 0xFF_FFFF).then_some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
        }
        _ => {
            let n = numbers(text);
            let byte = |v: f64| v.round().clamp(0.0, 255.0) as u8;
            let pct = |v: f64| (v / 100.0).clamp(0.0, 1.0);
            match fmt {
                ColorFormat::Rgb | ColorFormat::Rgba if n.len() == 3 || n.len() == 4 => {
                    let a = match n.get(3) {
                        Some(&a) if a <= 1.0 => byte(a * 255.0),
                        Some(&a) => byte(a),
                        None => 255,
                    };
                    Some([byte(n[0]), byte(n[1]), byte(n[2]), a])
                }
                ColorFormat::Hsb if n.len() == 3 => {
                    let [r, g, b] = hsv_to_rgb(n[0], pct(n[1]), pct(n[2]));
                    Some([r, g, b, 255])
                }
                ColorFormat::Hsl if n.len() == 3 => {
                    let [r, g, b] = hsl_to_rgb(n[0], pct(n[1]), pct(n[2]));
                    Some([r, g, b, 255])
                }
                ColorFormat::Cmyk if n.len() == 4 => {
                    let [r, g, b] = cmyk_to_rgb(pct(n[0]), pct(n[1]), pct(n[2]), pct(n[3]));
                    Some([r, g, b, 255])
                }
                _ => None,
            }
        }
    }
}

fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

/// Parse `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional).
pub fn parse_hex(text: &str) -> Option<[u8; 4]> {
    let h = text.trim().trim_start_matches('#');
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let nib = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => Some([nib(0)?, nib(1)?, nib(2)?, 255]),
        4 => Some([nib(0)?, nib(1)?, nib(2)?, nib(3)?]),
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

fn unit(c: [u8; 3]) -> (f64, f64, f64) {
    (
        c[0] as f64 / 255.0,
        c[1] as f64 / 255.0,
        c[2] as f64 / 255.0,
    )
}

fn hue_of(r: f64, g: f64, b: f64, max: f64, d: f64) -> f64 {
    if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    }
}

/// RGB → (hue 0..360, saturation 0..1, value 0..1).
pub fn rgb_to_hsv(c: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = unit(c);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let s = if max == 0.0 { 0.0 } else { d / max };
    (hue_of(r, g, b, max, d), s, max)
}

/// RGB → (hue 0..360, saturation 0..1, lightness 0..1).
pub fn rgb_to_hsl(c: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = unit(c);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d == 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    (hue_of(r, g, b, max, d), s, l)
}

fn from_chroma(h: f64, c: f64, m: f64) -> [u8; 3] {
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to(r), to(g), to(b)]
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [u8; 3] {
    let c = v * s;
    from_chroma(h, c, v - c)
}

pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    from_chroma(h, c, l - c / 2.0)
}

/// RGB → (c, m, y, k) each 0..1.
pub fn rgb_to_cmyk(c: [u8; 3]) -> (f64, f64, f64, f64) {
    let (r, g, b) = unit(c);
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 {
        return (0.0, 0.0, 0.0, 1.0);
    }
    (
        (1.0 - r - k) / (1.0 - k),
        (1.0 - g - k) / (1.0 - k),
        (1.0 - b - k) / (1.0 - k),
        k,
    )
}

pub fn cmyk_to_rgb(c: f64, m: f64, y: f64, k: f64) -> [u8; 3] {
    let to = |v: f64| (255.0 * (1.0 - v) * (1.0 - k)).round().clamp(0.0, 255.0) as u8;
    [to(c), to(m), to(y)]
}

// ---------------------------------------------------------------------------------------------
// Recent colours (persisted)
// ---------------------------------------------------------------------------------------------

const MAX_RECENT: usize = 32;

fn recent_path() -> Option<PathBuf> {
    Some(crate::config::config_file("colors.json"))
}

/// Recently used colours, most recent first.
pub fn load_recent() -> Vec<[u8; 4]> {
    let Some(path) = recent_path() else {
        return Vec::new();
    };
    let Ok(data) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let list: Vec<String> = serde_json::from_str(&data).unwrap_or_default();
    list.iter().filter_map(|s| parse_hex(s)).collect()
}

fn save_recent(list: &[[u8; 4]]) {
    let Some(path) = recent_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let strings: Vec<String> = list
        .iter()
        .map(|c| format_color(*c, ColorFormat::HexAlpha))
        .collect();
    if let Ok(json) = serde_json::to_string_pretty(&strings) {
        let _ = std::fs::write(path, json);
    }
}

/// Put a colour at the front of the recent list (deduplicated) and persist it.
pub fn add_recent(color: [u8; 4]) {
    let mut list = load_recent();
    list.retain(|c| *c != color);
    list.insert(0, color);
    list.truncate(MAX_RECENT);
    save_recent(&list);
}

pub fn clear_recent() {
    save_recent(&[]);
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

fn draw_checker(cr: &cairo::Context, w: f64, h: f64) {
    let s = 8.0;
    cr.set_source_rgb(0.8, 0.8, 0.8);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();
    cr.set_source_rgb(0.6, 0.6, 0.6);
    let mut y = 0.0;
    let mut row = 0;
    while y < h {
        let mut x = if row % 2 == 0 { 0.0 } else { s };
        while x < w {
            cr.rectangle(x, y, s, s);
            x += 2.0 * s;
        }
        y += s;
        row += 1;
    }
    let _ = cr.fill();
}

/// Draw a colour swatch (checkerboard behind for transparency).
fn draw_swatch(cr: &cairo::Context, w: f64, h: f64, c: [u8; 4]) {
    draw_checker(cr, w, h);
    cr.set_source_rgba(
        c[0] as f64 / 255.0,
        c[1] as f64 / 255.0,
        c[2] as f64 / 255.0,
        c[3] as f64 / 255.0,
    );
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();
}

#[derive(Clone, Copy)]
struct Hsva {
    h: f64,
    s: f64,
    v: f64,
    a: u8,
}

impl Hsva {
    fn from_rgba(c: [u8; 4], keep_hue: f64) -> Self {
        let (h, s, v) = rgb_to_hsv([c[0], c[1], c[2]]);
        // Gray has no hue: keep the previous one so the hue slider doesn't jump.
        let h = if s == 0.0 { keep_hue } else { h };
        Hsva { h, s, v, a: c[3] }
    }
    fn rgba(self) -> [u8; 4] {
        let [r, g, b] = hsv_to_rgb(self.h, self.s, self.v);
        [r, g, b, self.a]
    }
}

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    sv_area: gtk::DrawingArea,
    hue_area: gtk::DrawingArea,
    preview: gtk::DrawingArea,
    hue: gtk::Scale,
    alpha: gtk::Scale,
    entries: Vec<(ColorFormat, gtk::Entry)>,
    recent: gtk::FlowBox,
    /// Shown instead of the swatches while there are none.
    recent_empty: gtk::Label,
    recent_clear: gtk::Button,
    color: Cell<Hsva>,
    updating: Cell<bool>,
    recent_cache: RefCell<Vec<[u8; 4]>>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn set_hsva(&self, c: Hsva) {
        self.color.set(c);
        self.refresh();
    }

    fn set_rgba(&self, c: [u8; 4]) {
        self.set_hsva(Hsva::from_rgba(c, self.color.get().h));
    }

    fn refresh(&self) {
        self.updating.set(true);
        let c = self.color.get();
        self.hue.set_value(c.h);
        self.alpha.set_value(c.a as f64);
        let rgba = c.rgba();
        for (fmt, entry) in &self.entries {
            entry.set_text(&format_color(rgba, *fmt));
        }
        self.sv_area.queue_draw();
        self.hue_area.queue_draw();
        self.preview.queue_draw();
        self.updating.set(false);
    }

    fn copy(self: &Rc<Self>, fmt: ColorFormat) {
        let rgba = self.color.get().rgba();
        let text = format_color(rgba, fmt);
        self.toasts.clipboard().set_text(&text);
        self.remember(rgba);
        self.toast(&format!("Copied {text}"));
    }

    fn remember(self: &Rc<Self>, rgba: [u8; 4]) {
        add_recent(rgba);
        self.reload_recent();
    }

    fn reload_recent(self: &Rc<Self>) {
        let list = load_recent();
        self.recent.remove_all();
        for c in &list {
            let c = *c;
            let area = gtk::DrawingArea::builder()
                .content_width(24)
                .content_height(24)
                .build();
            area.set_draw_func(move |_, cr, w, h| draw_swatch(cr, w as f64, h as f64, c));
            let btn = gtk::Button::builder()
                .child(&area)
                .tooltip_text(format_color(c, ColorFormat::HexAlpha))
                .css_classes(["flat"])
                .build();
            let w = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(ui) = w.upgrade() {
                    ui.set_rgba(c);
                }
            });
            self.recent.append(&btn);
        }
        self.recent_empty.set_visible(list.is_empty());
        self.recent_clear.set_sensitive(!list.is_empty());
        *self.recent_cache.borrow_mut() = list;
    }

    fn pick_from_screen(self: &Rc<Self>) {
        let Some(win) = self.win.upgrade() else {
            return;
        };
        let available = crate::tools::host::with(|_| ()).is_some();
        if !available {
            self.toast("Picking from screen is not available");
            return;
        }
        // Hide ourselves so we don't end up in the screenshot.
        win.set_visible(false);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            let w2 = w.clone();
            let cb: Box<dyn FnOnce(Option<[u8; 4]>)> = Box::new(move |c| {
                let Some(ui) = w2.upgrade() else { return };
                if let Some(win) = ui.win.upgrade() {
                    win.set_visible(true);
                    win.present();
                }
                if let Some(c) = c {
                    ui.set_rgba(c);
                    ui.remember(c);
                }
            });
            crate::tools::host::with(move |h| (h.pick_color)(cb));
        });
    }
}

fn update_sv(ui: &Ui, area: &gtk::DrawingArea, x: f64, y: f64) {
    let w = area.width().max(1) as f64;
    let h = area.height().max(1) as f64;
    let mut c = ui.color.get();
    c.s = (x / w).clamp(0.0, 1.0);
    c.v = 1.0 - (y / h).clamp(0.0, 1.0);
    ui.set_hsva(c);
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

/// Open the colour picker window.
pub fn open_color_picker(app: &adw::Application, initial: Option<[u8; 4]>) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Color Picker")
        .default_width(720)
        .default_height(520)
        .content(&view)
        .build();

    let pick_btn = gtk::Button::builder()
        .icon_name("color-select-symbolic")
        .tooltip_text("Pick from screen")
        .build();
    header.pack_start(&pick_btn);

    // Left side: SV square, hue strip, sliders, preview.
    let sv_area = gtk::DrawingArea::builder()
        .content_width(260)
        .content_height(260)
        .hexpand(true)
        .vexpand(true)
        .build();
    sv_area.set_cursor_from_name(Some("crosshair"));
    let hue_area = gtk::DrawingArea::builder().content_height(14).build();
    let hue = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 360.0, 1.0);
    hue.set_draw_value(false);
    let alpha = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 255.0, 1.0);
    alpha.set_draw_value(true);
    alpha.set_value_pos(gtk::PositionType::Right);
    alpha.set_digits(0);
    alpha.set_hexpand(true);
    let preview = gtk::DrawingArea::builder()
        .content_width(64)
        .content_height(40)
        .build();

    let left = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let sv_frame = gtk::Frame::new(None);
    sv_frame.set_child(Some(&sv_area));
    left.append(&sv_frame);
    left.append(&hue_area);
    left.append(&hue);
    let arow = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    arow.append(&gtk::Label::new(Some("Alpha")));
    arow.append(&alpha);
    left.append(&arow);
    let prow = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    prow.append(&gtk::Label::new(Some("Preview")));
    let pframe = gtk::Frame::new(None);
    pframe.set_child(Some(&preview));
    pframe.set_hexpand(true);
    prow.append(&pframe);
    left.append(&prow);
    let pick_big = gtk::Button::with_label("Pick from screen");
    left.append(&pick_big);

    // Right side: format entries + copy buttons, recent colours.
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(6)
        .build();
    let mut entries = Vec::new();
    let mut copy_buttons = Vec::new();
    for (i, fmt) in ColorFormat::ALL.iter().enumerate() {
        let label = gtk::Label::builder().label(fmt.label()).xalign(0.0).build();
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .tooltip_text("Press Enter to apply")
            .build();
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(format!("Copy {}", fmt.label()))
            .build();
        grid.attach(&label, 0, i as i32, 1, 1);
        grid.attach(&entry, 1, i as i32, 1, 1);
        grid.attach(&copy, 2, i as i32, 1, 1);
        entries.push((*fmt, entry));
        copy_buttons.push((*fmt, copy));
    }
    let recent = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(12)
        .min_children_per_line(4)
        .row_spacing(2)
        .column_spacing(2)
        .valign(gtk::Align::Start)
        .build();
    let recent_head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    recent_head.append(
        &gtk::Label::builder()
            .label("Recent colors")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build(),
    );
    let clear_btn = gtk::Button::builder()
        .label("Clear")
        .css_classes(["flat"])
        .build();
    recent_head.append(&clear_btn);
    let right = gtk::Box::new(gtk::Orientation::Vertical, 12);
    right.set_hexpand(true);
    right.append(&grid);
    right.append(&recent_head);
    let recent_empty = gtk::Label::builder()
        .label("Colors you copy or pick from the screen appear here.")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    right.append(&recent_empty);
    let recent_scroll = gtk::ScrolledWindow::builder()
        .child(&recent)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    right.append(&recent_scroll);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&left);
    content.append(&right);
    toasts.set_child(Some(&content));

    let start = initial
        .or_else(|| load_recent().first().copied())
        .unwrap_or([255, 0, 0, 255]);
    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        sv_area: sv_area.clone(),
        hue_area: hue_area.clone(),
        preview: preview.clone(),
        hue: hue.clone(),
        alpha: alpha.clone(),
        entries: entries.clone(),
        recent: recent.clone(),
        recent_empty,
        recent_clear: clear_btn.clone(),
        color: Cell::new(Hsva::from_rgba(start, 0.0)),
        updating: Cell::new(false),
        recent_cache: RefCell::new(Vec::new()),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    // Drawing.
    let w = weak.clone();
    sv_area.set_draw_func(move |_, cr, width, height| {
        let Some(ui) = w.upgrade() else { return };
        let (wf, hf) = (width as f64, height as f64);
        let c = ui.color.get();
        let [r, g, b] = hsv_to_rgb(c.h, 1.0, 1.0);
        cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
        cr.paint().ok();
        let gx = cairo::LinearGradient::new(0.0, 0.0, wf, 0.0);
        gx.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
        gx.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        if cr.set_source(&gx).is_ok() {
            cr.paint().ok();
        }
        let gy = cairo::LinearGradient::new(0.0, 0.0, 0.0, hf);
        gy.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        gy.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
        if cr.set_source(&gy).is_ok() {
            cr.paint().ok();
        }
        let (x, y) = (c.s * wf, (1.0 - c.v) * hf);
        cr.set_line_width(3.0);
        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.arc(x, y, 7.0, 0.0, std::f64::consts::TAU);
        cr.stroke().ok();
        cr.set_line_width(1.5);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.arc(x, y, 7.0, 0.0, std::f64::consts::TAU);
        cr.stroke().ok();
    });
    let w = weak.clone();
    hue_area.set_draw_func(move |_, cr, width, height| {
        let Some(ui) = w.upgrade() else { return };
        let wf = width as f64;
        let grad = cairo::LinearGradient::new(0.0, 0.0, wf, 0.0);
        for i in 0..=6 {
            let [r, g, b] = hsv_to_rgb(i as f64 * 60.0, 1.0, 1.0);
            grad.add_color_stop_rgb(
                i as f64 / 6.0,
                r as f64 / 255.0,
                g as f64 / 255.0,
                b as f64 / 255.0,
            );
        }
        if cr.set_source(&grad).is_ok() {
            cr.paint().ok();
        }
        let x = ui.color.get().h / 360.0 * wf;
        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.set_line_width(3.0);
        cr.move_to(x, 0.0);
        cr.line_to(x, height as f64);
        cr.stroke().ok();
    });
    let w = weak.clone();
    preview.set_draw_func(move |_, cr, width, height| {
        if let Some(ui) = w.upgrade() {
            draw_swatch(cr, width as f64, height as f64, ui.color.get().rgba());
        }
    });

    // SV interaction.
    let drag = gtk::GestureDrag::new();
    let w = weak.clone();
    drag.connect_drag_begin(move |g, x, y| {
        if let (Some(ui), Some(area)) = (w.upgrade(), g.widget())
            && let Ok(area) = area.downcast::<gtk::DrawingArea>()
        {
            update_sv(&ui, &area, x, y);
        }
    });
    let w = weak.clone();
    drag.connect_drag_update(move |g, dx, dy| {
        let (Some(ui), Some((sx, sy))) = (w.upgrade(), g.start_point()) else {
            return;
        };
        if let Some(Ok(area)) = g.widget().map(|a| a.downcast::<gtk::DrawingArea>()) {
            update_sv(&ui, &area, sx + dx, sy + dy);
        }
    });
    sv_area.add_controller(drag);

    let w = weak.clone();
    hue.connect_value_changed(move |s| {
        let Some(ui) = w.upgrade() else { return };
        if ui.updating.get() {
            return;
        }
        let mut c = ui.color.get();
        c.h = s.value();
        ui.set_hsva(c);
    });
    let w = weak.clone();
    alpha.connect_value_changed(move |s| {
        let Some(ui) = w.upgrade() else { return };
        if ui.updating.get() {
            return;
        }
        let mut c = ui.color.get();
        c.a = s.value().round().clamp(0.0, 255.0) as u8;
        ui.set_hsva(c);
    });

    for (fmt, entry) in &entries {
        let fmt = *fmt;
        let w = weak.clone();
        entry.connect_activate(move |e| {
            let Some(ui) = w.upgrade() else { return };
            match parse_color(&e.text(), fmt) {
                Some(mut c) => {
                    if !fmt.has_alpha() {
                        c[3] = ui.color.get().a;
                    }
                    ui.set_rgba(c);
                }
                None => {
                    ui.toast(&format!("Invalid {} value", fmt.label()));
                    ui.refresh();
                }
            }
        });
    }
    for (fmt, btn) in copy_buttons {
        let w = weak.clone();
        btn.connect_clicked(move |_| {
            if let Some(ui) = w.upgrade() {
                ui.copy(fmt);
            }
        });
    }
    for b in [&pick_btn, &pick_big] {
        let w = weak.clone();
        b.connect_clicked(move |_| {
            if let Some(ui) = w.upgrade() {
                ui.pick_from_screen();
            }
        });
    }
    let w = weak.clone();
    clear_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            clear_recent();
            ui.reload_recent();
        }
    });

    ui.reload_recent();
    ui.refresh();
    keep_alive(&win, ui);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let c = [255, 0, 0, 128];
        assert_eq!(format_color(c, ColorFormat::Hex), "#FF0000");
        assert_eq!(format_color(c, ColorFormat::HexAlpha), "#FF000080");
        assert_eq!(format_color(c, ColorFormat::Rgb), "rgb(255, 0, 0)");
        assert_eq!(format_color(c, ColorFormat::Rgba), "rgba(255, 0, 0, 0.502)");
        assert_eq!(
            format_color([1, 2, 3, 255], ColorFormat::Rgba),
            "rgba(1, 2, 3, 1)"
        );
        assert_eq!(format_color(c, ColorFormat::Hsb), "hsb(0, 100%, 100%)");
        assert_eq!(format_color(c, ColorFormat::Hsl), "hsl(0, 100%, 50%)");
        assert_eq!(
            format_color(c, ColorFormat::Cmyk),
            "cmyk(0%, 100%, 100%, 0%)"
        );
        assert_eq!(
            format_color([0, 0, 0, 255], ColorFormat::Cmyk),
            "cmyk(0%, 0%, 0%, 100%)"
        );
        assert_eq!(format_color([1, 2, 3, 255], ColorFormat::Decimal), "66051");
        assert_eq!(
            format_color([0, 128, 255, 255], ColorFormat::Hsb),
            "hsb(210, 100%, 100%)"
        );
    }

    #[test]
    fn roundtrip_conversions() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(51) {
                    let c = [r as u8, g as u8, b as u8];
                    let (h, s, v) = rgb_to_hsv(c);
                    assert_eq!(hsv_to_rgb(h, s, v), c);
                    let (h, s, l) = rgb_to_hsl(c);
                    assert_eq!(hsl_to_rgb(h, s, l), c);
                    let (cc, m, y, k) = rgb_to_cmyk(c);
                    assert_eq!(cmyk_to_rgb(cc, m, y, k), c);
                }
            }
        }
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_hex("#f00"), Some([255, 0, 0, 255]));
        assert_eq!(parse_hex("00ff0080"), Some([0, 255, 0, 128]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
        assert_eq!(
            parse_color("rgb(1, 2, 3)", ColorFormat::Rgb),
            Some([1, 2, 3, 255])
        );
        assert_eq!(
            parse_color("rgba(1,2,3,0.5)", ColorFormat::Rgba),
            Some([1, 2, 3, 128])
        );
        assert_eq!(
            parse_color("hsl(120, 100%, 50%)", ColorFormat::Hsl),
            Some([0, 255, 0, 255])
        );
        assert_eq!(
            parse_color("hsb(240, 100%, 100%)", ColorFormat::Hsb),
            Some([0, 0, 255, 255])
        );
        assert_eq!(
            parse_color("cmyk(0%, 100%, 100%, 0%)", ColorFormat::Cmyk),
            Some([255, 0, 0, 255])
        );
        assert_eq!(
            parse_color("66051", ColorFormat::Decimal),
            Some([1, 2, 3, 255])
        );
        assert_eq!(parse_color("99999999", ColorFormat::Decimal), None);
        for fmt in ColorFormat::ALL {
            let c = [12, 200, 77, if fmt.has_alpha() { 51 } else { 255 }];
            let parsed = parse_color(&format_color(c, fmt), fmt).unwrap();
            // HSB/HSL/CMYK round to whole percent, allow small error.
            for i in 0..4 {
                assert!(
                    (parsed[i] as i32 - c[i] as i32).abs() <= 3,
                    "{fmt:?} {parsed:?}"
                );
            }
        }
    }
}
