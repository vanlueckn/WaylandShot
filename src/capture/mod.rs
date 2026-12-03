//! Screen capture on Wayland.
//!
//! * Pixels come from a backend: `grim` (wlr-screencopy: Hyprland, Sway, river, niri, …),
//!   the XDG Screenshot portal (KDE, GNOME, everything else), `spectacle` or `gnome-screenshot`.
//! * Window / monitor geometry comes from the compositor IPC (Hyprland, Sway) or GDK.
//!
//! All rectangles are in *layout logical coordinates* (the compositor's global coordinate
//! space). A [`Screenshot`] knows how to map them to its pixels.

pub mod backend;
pub mod compositor;

use anyhow::{Result, bail};
use image::RgbaImage;

pub use compositor::{Compositor, WindowInfo};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    /// Rectangle spanning two points (any order).
    pub fn from_points(a: (f64, f64), b: (f64, f64)) -> Self {
        let x0 = a.0.min(b.0).floor() as i32;
        let y0 = a.1.min(b.1).floor() as i32;
        let x1 = a.0.max(b.0).ceil() as i32;
        let y1 = a.1.max(b.1).ceil() as i32;
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && y >= self.y as f64
            && x < (self.x + self.w) as f64
            && y < (self.y + self.h) as f64
    }
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    /// `grim -g` geometry string.
    pub fn geometry(&self) -> String {
        format!("{},{} {}x{}", self.x, self.y, self.w, self.h)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub description: String,
    pub rect: Rect,
    pub scale: f64,
}

/// A captured image of (part of) the layout.
#[derive(Clone)]
pub struct Screenshot {
    pub image: RgbaImage,
    /// Layout area the image covers.
    pub area: Rect,
}

impl Screenshot {
    /// Pixels per logical unit.
    pub fn scale(&self) -> f64 {
        if self.area.w <= 0 {
            1.0
        } else {
            self.image.width() as f64 / self.area.w as f64
        }
    }

    /// Crop a layout rectangle out of the screenshot.
    pub fn crop(&self, r: &Rect) -> Option<RgbaImage> {
        let r = r.intersect(&self.area)?;
        let s = self.scale();
        let x = ((r.x - self.area.x) as f64 * s).round() as u32;
        let y = ((r.y - self.area.y) as f64 * s).round() as u32;
        let w = ((r.w as f64 * s).round() as u32)
            .min(self.image.width().saturating_sub(x))
            .max(1);
        let h = ((r.h as f64 * s).round() as u32)
            .min(self.image.height().saturating_sub(y))
            .max(1);
        Some(image::imageops::crop_imm(&self.image, x, y, w, h).to_image())
    }

    /// Pixel colour at a layout point.
    pub fn pixel(&self, x: f64, y: f64) -> Option<[u8; 4]> {
        let s = self.scale();
        let px = ((x - self.area.x as f64) * s).floor();
        let py = ((y - self.area.y as f64) * s).floor();
        if px < 0.0
            || py < 0.0
            || px >= self.image.width() as f64
            || py >= self.image.height() as f64
        {
            return None;
        }
        Some(self.image.get_pixel(px as u32, py as u32).0)
    }
}

/// Outputs (monitors) in layout coordinates. Uses compositor IPC when available, GDK otherwise
/// (GDK is not thread-safe: call from the GTK main thread).
pub fn outputs() -> Vec<OutputInfo> {
    outputs_or(&gdk_outputs())
}

/// Outputs from compositor IPC, falling back to `gdk` (a [`gdk_outputs`] snapshot taken on the
/// main thread). Safe on worker threads.
pub fn outputs_or(gdk: &[OutputInfo]) -> Vec<OutputInfo> {
    let comp = Compositor::detect();
    if let Ok(o) = comp.outputs()
        && !o.is_empty()
    {
        return o;
    }
    gdk.to_vec()
}

/// Monitors as GDK sees them. Main thread only; pass the result to the `capture_*` functions,
/// which run on worker threads.
pub fn gdk_outputs() -> Vec<OutputInfo> {
    use gtk::prelude::*;
    let Some(display) = gtk::gdk::Display::default() else {
        return Vec::new();
    };
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gtk::gdk::Monitor>())
        .map(|m| {
            let g = m.geometry();
            OutputInfo {
                name: m.connector().map(|s| s.to_string()).unwrap_or_default(),
                description: m.description().map(|s| s.to_string()).unwrap_or_default(),
                rect: Rect::new(g.x(), g.y(), g.width(), g.height()),
                scale: m.scale(),
            }
        })
        .collect()
}

/// Bounding box of all outputs.
pub fn layout_bounds(outputs: &[OutputInfo]) -> Rect {
    outputs
        .iter()
        .map(|o| o.rect)
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default()
}

/// Capture the whole layout (all monitors). `gdk`: see [`gdk_outputs`].
pub fn capture_full(cursor: bool, gdk: &[OutputInfo]) -> Result<Screenshot> {
    let outs = outputs_or(gdk);
    let bounds = layout_bounds(&outs);
    let image = backend::Backend::current().capture(backend::Target::All, cursor)?;
    // Some backends (portal on GNOME with mixed DPI) return a single scaled image of the
    // whole layout; the area is always the layout bounds.
    let area = if bounds.is_empty() {
        Rect::new(0, 0, image.width() as i32, image.height() as i32)
    } else {
        bounds
    };
    Ok(Screenshot { image, area })
}

/// Capture a layout rectangle.
pub fn capture_rect(r: Rect, cursor: bool, gdk: &[OutputInfo]) -> Result<Screenshot> {
    if r.is_empty() {
        bail!("Empty capture region");
    }
    let backend = backend::Backend::current();
    if backend.supports_region() {
        let image = backend.capture(backend::Target::Region(r), cursor)?;
        return Ok(Screenshot { image, area: r });
    }
    let full = capture_full(cursor, gdk)?;
    let image = full
        .crop(&r)
        .ok_or_else(|| anyhow::anyhow!("Region is outside of the screen"))?;
    Ok(Screenshot { image, area: r })
}

/// Capture a single output by name.
pub fn capture_output(out: &OutputInfo, cursor: bool, gdk: &[OutputInfo]) -> Result<Screenshot> {
    let backend = backend::Backend::current();
    if backend.supports_region() && !out.name.is_empty() {
        let image = backend.capture(backend::Target::Output(out.name.clone()), cursor)?;
        return Ok(Screenshot {
            image,
            area: out.rect,
        });
    }
    capture_rect(out.rect, cursor, gdk)
}

/// Monitor under the cursor (or focused monitor).
pub fn active_output() -> Option<OutputInfo> {
    let outs = outputs();
    let comp = Compositor::detect();
    if let Some(name) = comp.focused_output()
        && let Some(o) = outs.iter().find(|o| o.name == name)
    {
        return Some(o.clone());
    }
    if let Some((x, y)) = comp.cursor_position()
        && let Some(o) = outs.iter().find(|o| o.rect.contains(x, y))
    {
        return Some(o.clone());
    }
    outs.into_iter().next()
}

/// Capture the active window. Returns the screenshot and window info (for %t / %pn).
pub fn capture_active_window(
    cursor: bool,
    gdk: &[OutputInfo],
) -> Result<(Screenshot, Option<WindowInfo>)> {
    let comp = Compositor::detect();
    if let Some(w) = comp.active_window() {
        let shot = capture_rect(w.rect, cursor, gdk)?;
        return Ok((shot, Some(w)));
    }
    if comp == Compositor::Niri {
        let (image, info) = compositor::niri_capture_focused_window(cursor)?;
        let area = Rect::new(0, 0, image.width() as i32, image.height() as i32);
        return Ok((Screenshot { image, area }, Some(info)));
    }
    // KDE/GNOME: no window geometry available to clients; use the desktop tool.
    let backend = backend::Backend::current();
    if let Ok(image) = backend.capture(backend::Target::ActiveWindow, cursor) {
        let area = Rect::new(0, 0, image.width() as i32, image.height() as i32);
        return Ok((Screenshot { image, area }, None));
    }
    let hint = match comp {
        Compositor::Gnome => ": use the window mode of GNOME's screenshot UI, or region capture",
        Compositor::Kde => ": install spectacle, or use region capture",
        _ => "",
    };
    bail!(
        "Active window capture is not supported on this desktop ({}){hint}",
        comp.name()
    )
}
