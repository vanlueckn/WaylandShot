//! Shape model: geometry, hit-testing, handles, resizing and cairo drawing.
//! All coordinates are image pixels (f64).

use std::f64::consts::PI;
use std::rc::Rc;

use gtk::cairo::{self, Context, Format, ImageSurface};
use gtk::pango;
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::render;

// ───────────────────────────── geometry ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn add(self, o: Point) -> Point {
        Point::new(self.x + o.x, self.y + o.y)
    }
    pub fn sub(self, o: Point) -> Point {
        Point::new(self.x - o.x, self.y - o.y)
    }
    pub fn dist(self, o: Point) -> f64 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    /// Normalized rectangle spanned by two corners.
    pub fn from_points(a: Point, b: Point) -> Self {
        Rect::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn center(&self) -> Point {
        Point::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn tl(&self) -> Point {
        Point::new(self.x, self.y)
    }
    pub fn br(&self) -> Point {
        Point::new(self.right(), self.bottom())
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }
    pub fn inflate(&self, d: f64) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }
    pub fn translate(&self, d: Point) -> Rect {
        Rect::new(self.x + d.x, self.y + d.y, self.w, self.h)
    }
    pub fn bounding(points: &[Point]) -> Rect {
        let Some(first) = points.first() else {
            return Rect::default();
        };
        let mut r = Rect::new(first.x, first.y, 0.0, 0.0);
        for p in points {
            r = r.union(&Rect::new(p.x, p.y, 0.0, 0.0));
        }
        r
    }
    pub fn handle_pos(&self, h: Handle) -> Point {
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        match h {
            Handle::TopLeft => self.tl(),
            Handle::Top => Point::new(cx, self.y),
            Handle::TopRight => Point::new(self.right(), self.y),
            Handle::Right => Point::new(self.right(), cy),
            Handle::BottomRight => self.br(),
            Handle::Bottom => Point::new(cx, self.bottom()),
            Handle::BottomLeft => Point::new(self.x, self.bottom()),
            Handle::Left => Point::new(self.x, cy),
            _ => self.center(),
        }
    }
    /// Move the edges addressed by `h` to `p`; the result is normalized (edges may cross).
    /// With `keep_aspect`, corner handles keep the original aspect ratio.
    pub fn resized(&self, h: Handle, p: Point, keep_aspect: bool) -> Rect {
        let (mut l, mut t, mut r, mut b) = (self.x, self.y, self.right(), self.bottom());
        match h {
            Handle::TopLeft => (l, t) = (p.x, p.y),
            Handle::Top => t = p.y,
            Handle::TopRight => (r, t) = (p.x, p.y),
            Handle::Right => r = p.x,
            Handle::BottomRight => (r, b) = (p.x, p.y),
            Handle::Bottom => b = p.y,
            Handle::BottomLeft => (l, b) = (p.x, p.y),
            Handle::Left => l = p.x,
            _ => {}
        }
        if keep_aspect && h.is_corner() && self.w > 0.0 && self.h > 0.0 {
            let aspect = self.w / self.h;
            let (w, hgt) = ((r - l).abs(), (b - t).abs());
            let (nw, nh) = if w / aspect > hgt {
                (w, w / aspect)
            } else {
                (hgt * aspect, hgt)
            };
            // Anchor at the opposite corner.
            let anchor = self.handle_pos(h.opposite());
            let sx = if p.x >= anchor.x { 1.0 } else { -1.0 };
            let sy = if p.y >= anchor.y { 1.0 } else { -1.0 };
            return Rect::from_points(anchor, Point::new(anchor.x + sx * nw, anchor.y + sy * nh));
        }
        Rect::from_points(Point::new(l, t), Point::new(r, b))
    }
}

pub fn dist_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let d = b.sub(a);
    let len2 = d.x * d.x + d.y * d.y;
    if len2 == 0.0 {
        return p.dist(a);
    }
    let t = (((p.x - a.x) * d.x + (p.y - a.y) * d.y) / len2).clamp(0.0, 1.0);
    p.dist(Point::new(a.x + t * d.x, a.y + t * d.y))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    Start,
    End,
    Tail,
}

impl Handle {
    pub const BOX: [Handle; 8] = [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Right,
        Handle::BottomRight,
        Handle::Bottom,
        Handle::BottomLeft,
        Handle::Left,
    ];
    pub fn is_corner(self) -> bool {
        matches!(
            self,
            Handle::TopLeft | Handle::TopRight | Handle::BottomRight | Handle::BottomLeft
        )
    }
    pub fn opposite(self) -> Handle {
        match self {
            Handle::TopLeft => Handle::BottomRight,
            Handle::Top => Handle::Bottom,
            Handle::TopRight => Handle::BottomLeft,
            Handle::Right => Handle::Left,
            Handle::BottomRight => Handle::TopLeft,
            Handle::Bottom => Handle::Top,
            Handle::BottomLeft => Handle::TopRight,
            Handle::Left => Handle::Right,
            Handle::Start => Handle::End,
            Handle::End => Handle::Start,
            Handle::Tail => Handle::Tail,
        }
    }
    /// CSS cursor name for hovering this handle.
    pub fn cursor(self) -> &'static str {
        match self {
            Handle::TopLeft | Handle::BottomRight => "nwse-resize",
            Handle::TopRight | Handle::BottomLeft => "nesw-resize",
            Handle::Top | Handle::Bottom => "ns-resize",
            Handle::Left | Handle::Right => "ew-resize",
            _ => "crosshair",
        }
    }
}

// ───────────────────────────── style ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Color {
    pub const fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }
    pub const fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0)
    }
    pub const TRANSPARENT: Color = Color::rgba(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Color = Color::rgba(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Color = Color::rgba(1.0, 1.0, 1.0, 1.0);
    pub const RED: Color = Color::rgb8(0xe0, 0x1b, 0x24);
    pub const YELLOW: Color = Color::rgb8(0xff, 0xff, 0x00);

    pub fn set(&self, cr: &Context) {
        cr.set_source_rgba(self.r, self.g, self.b, self.a);
    }
    pub fn with_alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }
    pub fn visible(&self) -> bool {
        self.a > 0.0
    }
    pub fn to_gdk(self) -> gtk::gdk::RGBA {
        gtk::gdk::RGBA::new(self.r as f32, self.g as f32, self.b as f32, self.a as f32)
    }
    pub fn from_gdk(c: &gtk::gdk::RGBA) -> Self {
        Self::rgba(
            c.red() as f64,
            c.green() as f64,
            c.blue() as f64,
            c.alpha() as f64,
        )
    }
    pub fn from_rgba8(p: [u8; 4]) -> Self {
        Self::rgba(
            p[0] as f64 / 255.0,
            p[1] as f64 / 255.0,
            p[2] as f64 / 255.0,
            p[3] as f64 / 255.0,
        )
    }
    pub fn to_rgba8(self) -> [u8; 4] {
        let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [c(self.r), c(self.g), c(self.b), c(self.a)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ArrowHead {
    #[default]
    Filled,
    Open,
    FilledBoth,
    None,
}

impl ArrowHead {
    pub const ALL: [ArrowHead; 4] = [
        ArrowHead::Filled,
        ArrowHead::Open,
        ArrowHead::FilledBoth,
        ArrowHead::None,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ArrowHead::Filled => "Filled",
            ArrowHead::Open => "Open",
            ArrowHead::FilledBoth => "Filled, both ends",
            ArrowHead::None => "None",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StepStyle {
    #[default]
    Numbers,
    LettersUpper,
    LettersLower,
    Roman,
}

impl StepStyle {
    pub const ALL: [StepStyle; 4] = [
        StepStyle::Numbers,
        StepStyle::LettersUpper,
        StepStyle::LettersLower,
        StepStyle::Roman,
    ];
    pub fn label(self) -> &'static str {
        match self {
            StepStyle::Numbers => "1, 2, 3",
            StepStyle::LettersUpper => "A, B, C",
            StepStyle::LettersLower => "a, b, c",
            StepStyle::Roman => "I, II, III",
        }
    }
}

pub fn step_label(n: u32, style: StepStyle) -> String {
    let n = n.max(1);
    match style {
        StepStyle::Numbers => n.to_string(),
        StepStyle::LettersUpper | StepStyle::LettersLower => {
            // Spreadsheet-style: A..Z, AA, AB, ...
            let mut n = n;
            let mut s = Vec::new();
            while n > 0 {
                let r = ((n - 1) % 26) as u8;
                s.push(b'A' + r);
                n = (n - 1) / 26;
            }
            s.reverse();
            let s = String::from_utf8(s).unwrap_or_default();
            if style == StepStyle::LettersLower {
                s.to_lowercase()
            } else {
                s
            }
        }
        StepStyle::Roman => {
            const T: [(u32, &str); 13] = [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ];
            let mut n = n.min(3999);
            let mut s = String::new();
            for (v, r) in T {
                while n >= v {
                    s.push_str(r);
                    n -= v;
                }
            }
            s
        }
    }
}

/// Every option a shape may use. Each tool remembers its own copy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub border_color: Color,
    pub fill_color: Color,
    pub border_size: f64,
    pub shadow: bool,
    pub corner_radius: f64,
    pub arrow_head: ArrowHead,
    /// Pango font description without size, e.g. "Sans Bold".
    pub font: String,
    pub font_size: f64,
    pub text_color: Color,
    pub blur_radius: f64,
    pub pixel_size: f64,
    pub step_style: StepStyle,
    pub magnify: f64,
    pub highlight_color: Color,
    pub spotlight_dim: f64,
    pub spotlight_ellipse: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            border_color: Color::RED,
            fill_color: Color::TRANSPARENT,
            border_size: 4.0,
            shadow: true,
            corner_radius: 0.0,
            arrow_head: ArrowHead::Filled,
            font: "Sans Bold".into(),
            font_size: 24.0,
            text_color: Color::WHITE,
            blur_radius: 15.0,
            pixel_size: 10.0,
            step_style: StepStyle::Numbers,
            magnify: 2.0,
            highlight_color: Color::YELLOW,
            spotlight_dim: 0.6,
            spotlight_ellipse: true,
        }
    }
}

impl Style {
    pub fn default_for(kind: ShapeKind) -> Self {
        let mut s = Style::default();
        match kind {
            ShapeKind::TextOutline => {
                s.border_color = Color::BLACK;
                s.border_size = 3.0;
                s.text_color = Color::WHITE;
                s.shadow = false;
            }
            ShapeKind::TextBackground | ShapeKind::SpeechBalloon => {
                s.border_color = Color::WHITE;
                s.border_size = 2.0;
                s.fill_color = Color::rgb8(0x24, 0x24, 0x24);
                s.text_color = Color::WHITE;
                s.corner_radius = 6.0;
                s.font = "Sans".into();
                s.font_size = 20.0;
            }
            ShapeKind::Step => {
                s.border_color = Color::WHITE;
                s.border_size = 2.0;
                s.fill_color = Color::RED;
                s.text_color = Color::WHITE;
                s.font_size = 18.0;
            }
            ShapeKind::Magnify => {
                s.border_color = Color::WHITE;
                s.border_size = 2.0;
            }
            ShapeKind::Image => {
                s.border_size = 0.0;
                s.border_color = Color::WHITE;
            }
            ShapeKind::Sticker | ShapeKind::Cursor => s.shadow = true,
            _ => {}
        }
        s
    }

    pub fn font_desc(&self) -> pango::FontDescription {
        let mut d = pango::FontDescription::from_string(&self.font);
        d.set_absolute_size(self.font_size.max(1.0) * pango::SCALE as f64);
        d
    }
}

// ───────────────────────────── shapes ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Freehand,
    Line,
    Arrow,
    TextOutline,
    TextBackground,
    SpeechBalloon,
    Step,
    Magnify,
    Sticker,
    Cursor,
    SmartEraser,
    Blur,
    Pixelate,
    Highlight,
    Spotlight,
    Image,
}

impl ShapeKind {
    pub fn is_text(self) -> bool {
        matches!(
            self,
            ShapeKind::TextOutline | ShapeKind::TextBackground | ShapeKind::SpeechBalloon
        )
    }
    pub fn is_line(self) -> bool {
        matches!(self, ShapeKind::Line | ShapeKind::Arrow)
    }
    pub fn supports_shadow(self) -> bool {
        !matches!(
            self,
            ShapeKind::SmartEraser
                | ShapeKind::Blur
                | ShapeKind::Pixelate
                | ShapeKind::Highlight
                | ShapeKind::Spotlight
        )
    }
    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Rectangle => "Rectangle",
            ShapeKind::Ellipse => "Ellipse",
            ShapeKind::Freehand => "Freehand",
            ShapeKind::Line => "Line",
            ShapeKind::Arrow => "Arrow",
            ShapeKind::TextOutline => "Text (outline)",
            ShapeKind::TextBackground => "Text (background)",
            ShapeKind::SpeechBalloon => "Speech balloon",
            ShapeKind::Step => "Step",
            ShapeKind::Magnify => "Magnify",
            ShapeKind::Sticker => "Sticker",
            ShapeKind::Cursor => "Cursor",
            ShapeKind::SmartEraser => "Smart eraser",
            ShapeKind::Blur => "Blur",
            ShapeKind::Pixelate => "Pixelate",
            ShapeKind::Highlight => "Highlight",
            ShapeKind::Spotlight => "Spotlight",
            ShapeKind::Image => "Image",
        }
    }
}

/// An image placed on the canvas, kept as a ready-to-paint cairo surface.
pub struct InsertedImage {
    surface: ImageSurface,
}

impl InsertedImage {
    /// `None` if the image is empty or too large for a cairo surface.
    pub fn new(rgba: RgbaImage) -> Option<Rc<Self>> {
        if !render::fits_surface(rgba.width(), rgba.height()) {
            return None;
        }
        let surface = render::rgba_to_bgra(&rgba).try_into_surface().ok()?;
        Some(Rc::new(Self { surface }))
    }

    pub fn surface(&self) -> &ImageSurface {
        &self.surface
    }

    /// Approximate memory held by the pixels.
    pub fn byte_size(&self) -> usize {
        self.surface.stride().max(0) as usize * self.surface.height().max(0) as usize
    }
}

/// Default sizes used when a shape is created with a click instead of a drag.
pub const STICKER_SIZE: f64 = 64.0;
pub const CURSOR_HEIGHT: f64 = 28.0;
pub const MAGNIFY_SIZE: f64 = 160.0;

#[derive(Clone)]
pub struct Shape {
    pub id: u64,
    pub kind: ShapeKind,
    pub start: Point,
    pub end: Point,
    /// Freehand points.
    pub points: Vec<Point>,
    /// Speech balloon tail tip.
    pub tail: Point,
    pub text: String,
    /// Step number.
    pub number: u32,
    /// Smart eraser fill color.
    pub sample: Color,
    pub image: Option<Rc<InsertedImage>>,
    /// Text boxes created with a click grow with their text.
    pub auto_size: bool,
    pub style: Style,
}

impl Shape {
    pub fn new(id: u64, kind: ShapeKind, p: Point, style: Style) -> Self {
        Self {
            id,
            kind,
            start: p,
            end: p,
            points: vec![p],
            tail: p,
            text: String::new(),
            number: 1,
            sample: Color::WHITE,
            image: None,
            auto_size: false,
            style,
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::from_points(self.start, self.end)
    }

    pub fn step_radius(&self) -> f64 {
        (self.style.font_size * 0.85).max(8.0)
    }

    /// Logical bounds used for selection, handles and effect regions.
    pub fn bounds(&self) -> Rect {
        match self.kind {
            ShapeKind::Freehand => Rect::bounding(&self.points),
            ShapeKind::Step => {
                let r = self.step_radius();
                Rect::new(self.start.x - r, self.start.y - r, 2.0 * r, 2.0 * r)
            }
            _ => self.rect(),
        }
    }

    /// Bounds of everything that may be painted (incl. borders, tails, arrow heads).
    pub fn paint_bounds(&self) -> Rect {
        let mut r = self.bounds();
        if self.kind == ShapeKind::SpeechBalloon {
            r = r.union(&Rect::new(self.tail.x, self.tail.y, 0.0, 0.0));
        }
        r.inflate(self.style.border_size * 4.0 + 8.0)
    }

    pub fn handles(&self) -> Vec<(Handle, Point)> {
        match self.kind {
            ShapeKind::Line | ShapeKind::Arrow => {
                vec![(Handle::Start, self.start), (Handle::End, self.end)]
            }
            ShapeKind::Step => vec![],
            _ => {
                let r = self.bounds();
                let mut v: Vec<_> = Handle::BOX.iter().map(|&h| (h, r.handle_pos(h))).collect();
                if self.kind == ShapeKind::SpeechBalloon {
                    v.push((Handle::Tail, self.tail));
                }
                v
            }
        }
    }

    /// Does `p` hit this shape? `tol` is the pick tolerance in image pixels.
    pub fn hit(&self, p: Point, tol: f64) -> bool {
        let half = self.style.border_size / 2.0 + tol;
        match self.kind {
            ShapeKind::Line | ShapeKind::Arrow => dist_to_segment(p, self.start, self.end) <= half,
            ShapeKind::Freehand => {
                if self.points.len() == 1 {
                    return p.dist(self.points[0]) <= half;
                }
                self.points
                    .windows(2)
                    .any(|w| dist_to_segment(p, w[0], w[1]) <= half)
            }
            ShapeKind::Step => p.dist(self.start) <= self.step_radius() + tol,
            ShapeKind::Ellipse => {
                let r = self.rect().inflate(half);
                if r.w <= 0.0 || r.h <= 0.0 {
                    return false;
                }
                let c = r.center();
                let dx = (p.x - c.x) / (r.w / 2.0);
                let dy = (p.y - c.y) / (r.h / 2.0);
                dx * dx + dy * dy <= 1.0
            }
            ShapeKind::SpeechBalloon => {
                self.rect().inflate(half).contains(p)
                    || dist_to_segment(p, self.rect().center(), self.tail) <= half + 4.0
            }
            _ => self.rect().inflate(half).contains(p),
        }
    }

    /// Stricter hit test used while a drawing tool is active, so new shapes can still be drawn
    /// inside unfilled boxes and effect regions: those only react near their outline.
    pub fn hit_strict(&self, p: Point, tol: f64) -> bool {
        let outline_only = match self.kind {
            ShapeKind::Rectangle | ShapeKind::Ellipse => !self.style.fill_color.visible(),
            ShapeKind::Blur
            | ShapeKind::Pixelate
            | ShapeKind::Highlight
            | ShapeKind::Spotlight
            | ShapeKind::Magnify
            | ShapeKind::SmartEraser => true,
            _ => false,
        };
        if !outline_only {
            return self.hit(p, tol);
        }
        let half = self.style.border_size / 2.0 + tol;
        if self.kind == ShapeKind::Ellipse {
            let r = self.rect();
            let inner = r.inflate(-half);
            let inside_inner = inner.w > 0.0 && inner.h > 0.0 && {
                let c = inner.center();
                let dx = (p.x - c.x) / (inner.w / 2.0);
                let dy = (p.y - c.y) / (inner.h / 2.0);
                dx * dx + dy * dy < 1.0
            };
            return self.hit(p, tol) && !inside_inner;
        }
        let r = self.rect();
        r.inflate(half).contains(p) && !r.inflate(-half).contains(p)
    }

    pub fn translate(&mut self, d: Point) {
        self.start = self.start.add(d);
        self.end = self.end.add(d);
        self.tail = self.tail.add(d);
        for p in &mut self.points {
            *p = p.add(d);
        }
    }

    /// Apply a handle drag to a copy of the original shape.
    pub fn resize(&mut self, orig: &Shape, h: Handle, p: Point, keep_aspect: bool) {
        match h {
            Handle::Start => self.start = p,
            Handle::End => self.end = p,
            Handle::Tail => self.tail = p,
            _ => {
                let ob = orig.bounds();
                let keep =
                    keep_aspect || matches!(self.kind, ShapeKind::Sticker | ShapeKind::Cursor);
                let nb = ob.resized(h, p, keep);
                match self.kind {
                    ShapeKind::Freehand => {
                        let sx = if ob.w > 0.0 { nb.w / ob.w } else { 1.0 };
                        let sy = if ob.h > 0.0 { nb.h / ob.h } else { 1.0 };
                        self.points = orig
                            .points
                            .iter()
                            .map(|q| Point::new(nb.x + (q.x - ob.x) * sx, nb.y + (q.y - ob.y) * sy))
                            .collect();
                    }
                    ShapeKind::Step => {}
                    _ => {
                        self.start = nb.tl();
                        self.end = nb.br();
                        self.auto_size = false;
                    }
                }
            }
        }
    }

    /// Update the shape while it is being drawn with the mouse.
    pub fn update_create(&mut self, p: Point, constrain: bool) {
        match self.kind {
            ShapeKind::Freehand => {
                if self.points.last().is_none_or(|l| l.dist(p) >= 0.75) {
                    self.points.push(p);
                }
            }
            ShapeKind::Step => self.start = p,
            ShapeKind::Line | ShapeKind::Arrow => {
                self.end = if constrain {
                    snap_angle(self.start, p)
                } else {
                    p
                };
            }
            _ => {
                let mut e = p;
                if constrain || matches!(self.kind, ShapeKind::Sticker | ShapeKind::Cursor) {
                    let d = (p.x - self.start.x).abs().max((p.y - self.start.y).abs());
                    let (dw, dh) = if self.kind == ShapeKind::Cursor {
                        (d * CURSOR_ASPECT, d)
                    } else {
                        (d, d)
                    };
                    e = Point::new(
                        self.start.x + dw.copysign(p.x - self.start.x),
                        self.start.y + dh.copysign(p.y - self.start.y),
                    );
                }
                self.end = e;
                if self.kind == ShapeKind::SpeechBalloon {
                    self.tail = default_tail(self.rect());
                }
            }
        }
    }

    /// True if the mouse barely moved while creating the shape.
    pub fn is_degenerate(&self) -> bool {
        match self.kind {
            ShapeKind::Freehand => false,
            ShapeKind::Step => false,
            ShapeKind::Line | ShapeKind::Arrow => self.start.dist(self.end) < 3.0,
            _ => {
                let r = self.rect();
                r.w < 3.0 || r.h < 3.0
            }
        }
    }

    /// Give a click-created shape its default size. Returns false if the shape should be discarded.
    pub fn apply_click_defaults(&mut self) -> bool {
        let p = self.start;
        match self.kind {
            ShapeKind::Step | ShapeKind::Freehand => true,
            ShapeKind::Sticker => {
                let h = STICKER_SIZE / 2.0;
                self.start = Point::new(p.x - h, p.y - h);
                self.end = Point::new(p.x + h, p.y + h);
                true
            }
            ShapeKind::Cursor => {
                self.end = Point::new(p.x + CURSOR_HEIGHT * CURSOR_ASPECT, p.y + CURSOR_HEIGHT);
                true
            }
            ShapeKind::Magnify => {
                let h = MAGNIFY_SIZE / 2.0;
                self.start = Point::new(p.x - h, p.y - h);
                self.end = Point::new(p.x + h, p.y + h);
                true
            }
            k if k.is_text() => {
                self.auto_size = true;
                self.fit_text();
                true
            }
            _ => false,
        }
    }

    /// Padding between the text box border and its text.
    pub fn text_padding(&self) -> f64 {
        match self.kind {
            ShapeKind::TextOutline => self.style.border_size.max(2.0),
            _ => 8.0 + self.style.border_size,
        }
    }

    pub fn text_layout(&self, cr: &Context, wrap_width: Option<f64>) -> pango::Layout {
        let layout = pangocairo::functions::create_layout(cr);
        layout.set_font_description(Some(&self.style.font_desc()));
        layout.set_alignment(pango::Alignment::Center);
        layout.set_wrap(pango::WrapMode::WordChar);
        if let Some(w) = wrap_width {
            layout.set_width((w.max(1.0) * pango::SCALE as f64) as i32);
        }
        layout.set_text(&self.text);
        layout
    }

    /// Resize an auto-sized text box to fit its text.
    pub fn fit_text(&mut self) {
        if !self.kind.is_text() || !self.auto_size {
            return;
        }
        let Ok(surface) = ImageSurface::create(Format::ARgb32, 1, 1) else {
            return;
        };
        let Ok(cr) = Context::new(&surface) else {
            return;
        };
        let saved = std::mem::take(&mut self.text);
        self.text = if saved.is_empty() {
            "Text".into()
        } else {
            saved.clone()
        };
        let layout = self.text_layout(&cr, None);
        self.text = saved;
        let (w, h) = layout.pixel_size();
        let pad = self.text_padding();
        self.end = Point::new(
            self.start.x + w as f64 + 2.0 * pad,
            self.start.y + h as f64 + 2.0 * pad,
        );
        if self.kind == ShapeKind::SpeechBalloon {
            self.tail = default_tail(self.rect());
        }
    }

    pub fn step_text(&self) -> String {
        step_label(self.number, self.style.step_style)
    }

    // ─────────────── drawing ───────────────

    /// Draw onto `cr`, whose target is `src` (`canvas_w`×`canvas_h`). `src` is read by the
    /// magnifier; it is never drawn onto itself.
    pub fn draw(&self, cr: &Context, src: &ImageSurface, canvas_w: f64, canvas_h: f64) {
        if self.style.shadow && self.kind.supports_shadow() {
            self.draw_shadow(cr, src, canvas_w, canvas_h);
        }
        self.paint(cr, src, canvas_w, canvas_h);
    }

    fn draw_shadow(&self, cr: &Context, src: &ImageSurface, cw: f64, ch: f64) {
        const BLUR: u32 = 4;
        let off = (self.style.border_size * 0.5).clamp(2.0, 4.0);
        let canvas = Rect::new(-off - 20.0, -off - 20.0, cw + 40.0, ch + 40.0);
        let Some(b) = self
            .paint_bounds()
            .inflate(BLUR as f64 * 2.0)
            .intersect(&canvas)
        else {
            return;
        };
        let (bx, by) = (b.x.floor(), b.y.floor());
        let (bw, bh) = (
            (b.right().ceil() - bx) as i32,
            (b.bottom().ceil() - by) as i32,
        );
        let Ok(mut tmp) = ImageSurface::create(Format::ARgb32, bw.max(1), bh.max(1)) else {
            return;
        };
        {
            let Ok(tcr) = Context::new(&tmp) else { return };
            tcr.translate(-bx, -by);
            self.paint(&tcr, src, cw, ch);
        }
        tmp.flush();
        let stride = tmp.stride();
        if let Ok(mut data) = tmp.data() {
            render::blur(
                &mut data,
                bw,
                bh,
                stride,
                Rect::new(0.0, 0.0, bw as f64, bh as f64),
                BLUR,
            );
        }
        tmp.mark_dirty();
        let _ = cr.save();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
        let _ = cr.mask_surface(&tmp, bx + off, by + off);
        let _ = cr.restore();
    }

    fn fill_stroke(&self, cr: &Context, fill: bool) {
        let s = &self.style;
        if fill && s.fill_color.visible() {
            s.fill_color.set(cr);
            let _ = cr.fill_preserve();
        }
        if s.border_size > 0.0 && s.border_color.visible() {
            s.border_color.set(cr);
            cr.set_line_width(s.border_size);
            let _ = cr.stroke_preserve();
        }
        cr.new_path();
    }

    fn paint(&self, cr: &Context, src: &ImageSurface, cw: f64, ch: f64) {
        let s = &self.style;
        let r = self.rect();
        let _ = cr.save();
        cr.set_line_join(cairo::LineJoin::Round);
        cr.set_line_cap(cairo::LineCap::Round);
        match self.kind {
            ShapeKind::Rectangle => {
                rounded_rect(cr, r, s.corner_radius);
                self.fill_stroke(cr, true);
            }
            ShapeKind::Ellipse => {
                ellipse(cr, r);
                self.fill_stroke(cr, true);
            }
            ShapeKind::Freehand => {
                if s.border_color.visible() && s.border_size > 0.0 {
                    s.border_color.set(cr);
                    cr.set_line_width(s.border_size);
                    if self.points.len() == 1 {
                        let p = self.points[0];
                        cr.arc(p.x, p.y, s.border_size / 2.0, 0.0, 2.0 * PI);
                        let _ = cr.fill();
                    } else {
                        smooth_polyline(cr, &self.points);
                        let _ = cr.stroke();
                    }
                }
            }
            ShapeKind::Line => {
                cr.move_to(self.start.x, self.start.y);
                cr.line_to(self.end.x, self.end.y);
                self.fill_stroke(cr, false);
            }
            ShapeKind::Arrow => self.paint_arrow(cr),
            ShapeKind::TextOutline => {
                if !self.text.is_empty() {
                    let pad = self.text_padding();
                    let layout = self.text_layout(cr, Some(r.w - 2.0 * pad));
                    let (_, th) = layout.pixel_size();
                    cr.move_to(r.x + pad, r.y + (r.h - th as f64) / 2.0);
                    pangocairo::functions::layout_path(cr, &layout);
                    if s.border_size > 0.0 && s.border_color.visible() {
                        s.border_color.set(cr);
                        cr.set_line_width(s.border_size * 2.0);
                        let _ = cr.stroke_preserve();
                    }
                    s.text_color.set(cr);
                    let _ = cr.fill();
                }
            }
            ShapeKind::TextBackground | ShapeKind::SpeechBalloon => {
                if self.kind == ShapeKind::SpeechBalloon {
                    let tail = tail_polygon(r, self.tail);
                    // Outline of box and tail first, then fill both to hide the inner seam.
                    rounded_rect(cr, r, s.corner_radius);
                    self.fill_stroke(cr, false);
                    poly(cr, &tail);
                    self.fill_stroke(cr, false);
                    if s.fill_color.visible() {
                        // Fill as one group so translucent fills don't double up where they overlap.
                        cr.push_group();
                        s.fill_color.with_alpha(1.0).set(cr);
                        rounded_rect(cr, r, s.corner_radius);
                        let _ = cr.fill();
                        poly(cr, &tail);
                        let _ = cr.fill();
                        let _ = cr.pop_group_to_source();
                        let _ = cr.paint_with_alpha(s.fill_color.a);
                    }
                } else {
                    rounded_rect(cr, r, s.corner_radius);
                    self.fill_stroke(cr, true);
                }
                self.paint_text_centered(cr, r);
            }
            ShapeKind::Step => {
                let rad = self.step_radius();
                cr.arc(self.start.x, self.start.y, rad, 0.0, 2.0 * PI);
                self.fill_stroke(cr, true);
                let layout = pangocairo::functions::create_layout(cr);
                layout.set_font_description(Some(&s.font_desc()));
                layout.set_text(&self.step_text());
                let (_, logical) = layout.pixel_extents();
                cr.move_to(
                    self.start.x - logical.width() as f64 / 2.0 - logical.x() as f64,
                    self.start.y - logical.height() as f64 / 2.0 - logical.y() as f64,
                );
                s.text_color.set(cr);
                pangocairo::functions::show_layout(cr, &layout);
            }
            ShapeKind::Magnify => {
                self.paint_magnify(cr, src, r);
                rounded_rect(cr, r, s.corner_radius);
                self.fill_stroke(cr, false);
            }
            ShapeKind::Sticker => {
                if r.w > 0.0 && r.h > 0.0 && !self.text.is_empty() {
                    let layout = pangocairo::functions::create_layout(cr);
                    let mut fd = pango::FontDescription::from_string("Sans");
                    fd.set_absolute_size(100.0 * pango::SCALE as f64);
                    layout.set_font_description(Some(&fd));
                    layout.set_text(&self.text);
                    let (ink, _) = layout.pixel_extents();
                    if ink.width() > 0 && ink.height() > 0 {
                        let sc = (r.w / ink.width() as f64).min(r.h / ink.height() as f64);
                        let c = r.center();
                        cr.translate(c.x, c.y);
                        cr.scale(sc, sc);
                        cr.move_to(
                            -(ink.x() as f64) - ink.width() as f64 / 2.0,
                            -(ink.y() as f64) - ink.height() as f64 / 2.0,
                        );
                        Color::BLACK.set(cr);
                        pangocairo::functions::show_layout(cr, &layout);
                    }
                }
            }
            ShapeKind::Cursor => {
                // Classic arrow pointer, designed on a 12×20 grid.
                const PTS: [(f64, f64); 7] = [
                    (0.0, 0.0),
                    (0.0, 17.0),
                    (4.2, 13.2),
                    (7.0, 19.5),
                    (9.6, 18.4),
                    (6.9, 12.2),
                    (12.4, 12.2),
                ];
                let start = Point::new(
                    if self.end.x < self.start.x {
                        self.end.x
                    } else {
                        self.start.x
                    },
                    if self.end.y < self.start.y {
                        self.end.y
                    } else {
                        self.start.y
                    },
                );
                let sc = r.h / 20.0;
                cr.translate(start.x, start.y);
                cr.scale(sc, sc);
                cr.move_to(PTS[0].0, PTS[0].1);
                for (x, y) in &PTS[1..] {
                    cr.line_to(*x, *y);
                }
                cr.close_path();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                let _ = cr.fill_preserve();
                cr.set_source_rgb(0.0, 0.0, 0.0);
                cr.set_line_width(1.2);
                let _ = cr.stroke();
            }
            ShapeKind::SmartEraser => {
                cr.rectangle(r.x, r.y, r.w, r.h);
                self.sample.set(cr);
                let _ = cr.fill();
            }
            ShapeKind::Highlight => {
                cr.set_operator(cairo::Operator::Multiply);
                cr.rectangle(r.x, r.y, r.w, r.h);
                s.highlight_color.set(cr);
                let _ = cr.fill();
            }
            ShapeKind::Spotlight => {
                cr.set_fill_rule(cairo::FillRule::EvenOdd);
                cr.rectangle(0.0, 0.0, cw, ch);
                if s.spotlight_ellipse {
                    ellipse(cr, r);
                } else {
                    rounded_rect(cr, r, s.corner_radius);
                }
                cr.set_source_rgba(0.0, 0.0, 0.0, s.spotlight_dim.clamp(0.0, 1.0));
                let _ = cr.fill();
            }
            ShapeKind::Image => {
                if let Some(img) = &self.image
                    && r.w > 0.0
                    && r.h > 0.0
                {
                    let surf = img.surface();
                    let _ = cr.save();
                    rounded_rect(cr, r, s.corner_radius);
                    cr.clip();
                    cr.translate(r.x, r.y);
                    cr.scale(r.w / surf.width() as f64, r.h / surf.height() as f64);
                    let _ = cr.set_source_surface(surf, 0.0, 0.0);
                    cr.source().set_filter(cairo::Filter::Good);
                    let _ = cr.paint();
                    let _ = cr.restore();
                }
                rounded_rect(cr, r, s.corner_radius);
                self.fill_stroke(cr, false);
            }
            ShapeKind::Blur | ShapeKind::Pixelate => {}
        }
        let _ = cr.restore();
    }

    fn paint_text_centered(&self, cr: &Context, r: Rect) {
        if self.text.is_empty() {
            return;
        }
        let pad = self.text_padding();
        let layout = self.text_layout(cr, Some(r.w - 2.0 * pad));
        let (_, th) = layout.pixel_size();
        let _ = cr.save();
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.clip();
        cr.move_to(r.x + pad, r.y + (r.h - th as f64) / 2.0);
        self.style.text_color.set(cr);
        pangocairo::functions::show_layout(cr, &layout);
        let _ = cr.restore();
    }

    fn paint_arrow(&self, cr: &Context) {
        let s = &self.style;
        if s.border_size <= 0.0 || !s.border_color.visible() {
            return;
        }
        let (a, b) = (self.start, self.end);
        let len = a.dist(b);
        if len < 0.5 {
            return;
        }
        let head = (s.border_size * 3.0 + 8.0).min(len * 0.6);
        let width = head * 0.75;
        let dir = Point::new((b.x - a.x) / len, (b.y - a.y) / len);
        let normal = Point::new(-dir.y, dir.x);
        s.border_color.set(cr);
        cr.set_line_width(s.border_size);
        let filled = matches!(s.arrow_head, ArrowHead::Filled | ArrowHead::FilledBoth);
        let both = s.arrow_head == ArrowHead::FilledBoth;
        // Shorten the shaft so its round cap doesn't poke through a filled head.
        let inset = if filled { head * 0.8 } else { 0.0 };
        let sa = if both {
            a.add(Point::new(dir.x * inset, dir.y * inset))
        } else {
            a
        };
        let sb = b.sub(Point::new(dir.x * inset, dir.y * inset));
        cr.move_to(sa.x, sa.y);
        cr.line_to(sb.x, sb.y);
        let _ = cr.stroke();
        let draw_head = |tip: Point, d: Point| {
            let base = Point::new(tip.x - d.x * head, tip.y - d.y * head);
            let l = Point::new(
                base.x + normal.x * width / 2.0 * 1.2,
                base.y + normal.y * width / 2.0 * 1.2,
            );
            let r = Point::new(
                base.x - normal.x * width / 2.0 * 1.2,
                base.y - normal.y * width / 2.0 * 1.2,
            );
            if filled {
                cr.move_to(tip.x, tip.y);
                cr.line_to(l.x, l.y);
                cr.line_to(r.x, r.y);
                cr.close_path();
                let _ = cr.fill_preserve();
                cr.set_line_width((s.border_size * 0.5).max(1.0));
                let _ = cr.stroke();
                cr.set_line_width(s.border_size);
            } else {
                cr.move_to(l.x, l.y);
                cr.line_to(tip.x, tip.y);
                cr.line_to(r.x, r.y);
                let _ = cr.stroke();
            }
        };
        match s.arrow_head {
            ArrowHead::None => {}
            ArrowHead::Filled | ArrowHead::Open => draw_head(b, dir),
            ArrowHead::FilledBoth => {
                draw_head(b, dir);
                draw_head(a, Point::new(-dir.x, -dir.y));
            }
        }
    }

    fn paint_magnify(&self, cr: &Context, src: &ImageSurface, r: Rect) {
        let strength = self.style.magnify.max(1.0);
        if r.w < 1.0 || r.h < 1.0 {
            return;
        }
        let c = r.center();
        let (sw, sh) = (r.w / strength, r.h / strength);
        let (sx, sy) = (c.x - sw / 2.0, c.y - sh / 2.0);
        let (fx, fy) = (sx.floor(), sy.floor());
        let (tw, th) = ((sw.ceil() + 2.0) as i32, (sh.ceil() + 2.0) as i32);
        let Ok(tmp) = ImageSurface::create(Format::ARgb32, tw.max(1), th.max(1)) else {
            return;
        };
        {
            let Ok(tcr) = Context::new(&tmp) else { return };
            let _ = tcr.set_source_surface(src, -fx, -fy);
            tcr.source().set_extend(cairo::Extend::Pad);
            let _ = tcr.paint();
        }
        let _ = cr.save();
        rounded_rect(cr, r, self.style.corner_radius);
        cr.clip();
        cr.translate(r.x, r.y);
        cr.scale(strength, strength);
        let _ = cr.set_source_surface(&tmp, fx - sx, fy - sy);
        cr.source().set_filter(if strength >= 3.0 {
            cairo::Filter::Nearest
        } else {
            cairo::Filter::Good
        });
        cr.source().set_extend(cairo::Extend::Pad);
        let _ = cr.paint();
        let _ = cr.restore();
    }
}

const CURSOR_ASPECT: f64 = 12.4 / 20.0;

fn snap_angle(a: Point, p: Point) -> Point {
    let d = p.sub(a);
    let len = d.x.hypot(d.y);
    let step = PI / 4.0;
    let ang = (d.y.atan2(d.x) / step).round() * step;
    Point::new(a.x + len * ang.cos(), a.y + len * ang.sin())
}

pub fn default_tail(r: Rect) -> Point {
    Point::new(r.x + r.w * 0.3, r.bottom() + (r.h * 0.6).clamp(24.0, 80.0))
}

/// Triangle connecting the balloon body to its tail tip.
fn tail_polygon(r: Rect, tip: Point) -> [Point; 3] {
    let c = r.center();
    let d = tip.sub(c);
    let len = d.x.hypot(d.y).max(1.0);
    let n = Point::new(-d.y / len, d.x / len);
    let half = (r.w.min(r.h) * 0.18).clamp(4.0, 30.0);
    [
        Point::new(c.x + n.x * half, c.y + n.y * half),
        tip,
        Point::new(c.x - n.x * half, c.y - n.y * half),
    ]
}

fn poly(cr: &Context, pts: &[Point]) {
    if let Some(f) = pts.first() {
        cr.move_to(f.x, f.y);
        for p in &pts[1..] {
            cr.line_to(p.x, p.y);
        }
        cr.close_path();
    }
}

pub fn rounded_rect(cr: &Context, r: Rect, radius: f64) {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    if rad <= 0.0 {
        cr.rectangle(r.x, r.y, r.w, r.h);
        return;
    }
    cr.new_sub_path();
    cr.arc(r.right() - rad, r.y + rad, rad, -PI / 2.0, 0.0);
    cr.arc(r.right() - rad, r.bottom() - rad, rad, 0.0, PI / 2.0);
    cr.arc(r.x + rad, r.bottom() - rad, rad, PI / 2.0, PI);
    cr.arc(r.x + rad, r.y + rad, rad, PI, 1.5 * PI);
    cr.close_path();
}

pub fn ellipse(cr: &Context, r: Rect) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    let _ = cr.save();
    let c = r.center();
    cr.translate(c.x, c.y);
    cr.scale(r.w / 2.0, r.h / 2.0);
    cr.new_sub_path();
    cr.arc(0.0, 0.0, 1.0, 0.0, 2.0 * PI);
    cr.close_path();
    let _ = cr.restore();
}

/// Polyline smoothed with quadratic curves through segment midpoints.
fn smooth_polyline(cr: &Context, pts: &[Point]) {
    if pts.len() < 3 {
        cr.move_to(pts[0].x, pts[0].y);
        for p in &pts[1..] {
            cr.line_to(p.x, p.y);
        }
        return;
    }
    cr.move_to(pts[0].x, pts[0].y);
    let mut cur = pts[0];
    for w in pts[1..].windows(2) {
        let (c, n) = (w[0], w[1]);
        let mid = Point::new((c.x + n.x) / 2.0, (c.y + n.y) / 2.0);
        // Quadratic (cur → c → mid) expressed as cubic.
        let c1 = Point::new(
            cur.x + 2.0 / 3.0 * (c.x - cur.x),
            cur.y + 2.0 / 3.0 * (c.y - cur.y),
        );
        let c2 = Point::new(
            mid.x + 2.0 / 3.0 * (c.x - mid.x),
            mid.y + 2.0 / 3.0 * (c.y - mid.y),
        );
        cr.curve_to(c1.x, c1.y, c2.x, c2.y, mid.x, mid.y);
        cur = mid;
    }
    let last = pts[pts.len() - 1];
    cr.line_to(last.x, last.y);
}

/// One shape of every kind laid out on a `w`×`h` canvas (demo and render tests).
pub fn demo_shapes(w: f64, h: f64) -> Vec<Shape> {
    let (sx, sy) = (w / 1000.0, h / 700.0);
    let p = |x: f64, y: f64| Point::new(x * sx, y * sy);
    let mk = |kind: ShapeKind, a: Point, b: Point| {
        let mut s = Shape::new(0, kind, a, Style::default_for(kind));
        s.end = b;
        s
    };
    let mut v = Vec::new();
    v.push(mk(ShapeKind::Rectangle, p(40.0, 40.0), p(220.0, 160.0)));
    let mut r = mk(ShapeKind::Rectangle, p(260.0, 40.0), p(440.0, 160.0));
    r.style.corner_radius = 16.0;
    r.style.fill_color = Color::rgba(0.2, 0.5, 0.9, 0.35);
    r.style.border_color = Color::rgb8(0x35, 0x84, 0xe4);
    v.push(r);
    v.push(mk(ShapeKind::Ellipse, p(480.0, 40.0), p(660.0, 160.0)));
    let mut f = mk(ShapeKind::Freehand, p(700.0, 100.0), p(700.0, 100.0));
    f.points = (0..60)
        .map(|i| {
            let t = i as f64 / 59.0;
            p(700.0 + t * 250.0, 100.0 + (t * 12.0).sin() * 40.0)
        })
        .collect();
    v.push(f);
    v.push(mk(ShapeKind::Line, p(40.0, 220.0), p(220.0, 300.0)));
    v.push(mk(ShapeKind::Arrow, p(260.0, 300.0), p(440.0, 210.0)));
    let mut a2 = mk(ShapeKind::Arrow, p(480.0, 300.0), p(660.0, 210.0));
    a2.style.arrow_head = ArrowHead::Open;
    v.push(a2);
    let mut t = mk(ShapeKind::TextOutline, p(700.0, 200.0), p(700.0, 200.0));
    t.text = "Outline text".into();
    t.auto_size = true;
    t.fit_text();
    v.push(t);
    let mut tb = mk(ShapeKind::TextBackground, p(40.0, 350.0), p(40.0, 350.0));
    tb.text = "Text with background".into();
    tb.auto_size = true;
    tb.fit_text();
    v.push(tb);
    let mut b = mk(ShapeKind::SpeechBalloon, p(330.0, 340.0), p(330.0, 340.0));
    b.text = "Speech balloon!".into();
    b.auto_size = true;
    b.fit_text();
    v.push(b);
    for i in 0..3 {
        v.push(mk(
            ShapeKind::Step,
            p(600.0 + i as f64 * 60.0, 360.0),
            p(0.0, 0.0),
        ));
    }
    let mut st = mk(ShapeKind::Sticker, p(820.0, 330.0), p(884.0, 394.0));
    st.text = "👍".into();
    v.push(st);
    v.push(mk(
        ShapeKind::Cursor,
        p(920.0, 340.0),
        p(920.0 + 17.4, 368.0),
    ));
    v.push(mk(ShapeKind::Blur, p(40.0, 450.0), p(220.0, 560.0)));
    v.push(mk(ShapeKind::Pixelate, p(260.0, 450.0), p(440.0, 560.0)));
    v.push(mk(ShapeKind::Highlight, p(480.0, 450.0), p(660.0, 500.0)));
    v.push(mk(ShapeKind::Magnify, p(700.0, 440.0), p(860.0, 600.0)));
    let mut e = mk(ShapeKind::SmartEraser, p(480.0, 520.0), p(660.0, 560.0));
    e.sample = Color::rgb8(0x40, 0x40, 0x40);
    v.push(e);
    v.push(mk(ShapeKind::Spotlight, p(30.0, 30.0), p(970.0, 670.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(kind: ShapeKind, a: Point, b: Point) -> Shape {
        let mut s = Shape::new(1, kind, a, Style::default_for(kind));
        s.end = b;
        s
    }

    #[test]
    fn rect_normalizes_and_contains() {
        let r = Rect::from_points(Point::new(10.0, 20.0), Point::new(0.0, 5.0));
        assert_eq!(r, Rect::new(0.0, 5.0, 10.0, 15.0));
        assert!(r.contains(Point::new(5.0, 10.0)));
        assert!(!r.contains(Point::new(11.0, 10.0)));
        assert_eq!(
            r.intersect(&Rect::new(5.0, 0.0, 100.0, 10.0)),
            Some(Rect::new(5.0, 5.0, 5.0, 5.0))
        );
        assert_eq!(r.intersect(&Rect::new(50.0, 0.0, 1.0, 1.0)), None);
    }

    #[test]
    fn resize_handles() {
        let r = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert_eq!(
            r.resized(Handle::BottomRight, Point::new(60.0, 40.0), false),
            Rect::new(10.0, 10.0, 50.0, 30.0)
        );
        assert_eq!(
            r.resized(Handle::Left, Point::new(0.0, 999.0), false),
            Rect::new(0.0, 10.0, 110.0, 50.0)
        );
        // Crossing over flips the rect but keeps it normalized.
        assert_eq!(
            r.resized(Handle::Right, Point::new(0.0, 0.0), false),
            Rect::new(0.0, 10.0, 10.0, 50.0)
        );
        // Aspect ratio 2:1 is preserved, anchored at top-left.
        let a = r.resized(Handle::BottomRight, Point::new(210.0, 30.0), true);
        assert_eq!(a, Rect::new(10.0, 10.0, 200.0, 100.0));
    }

    #[test]
    fn hit_testing() {
        let line = shape(
            ShapeKind::Line,
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
        );
        assert!(line.hit(Point::new(50.0, 3.0), 2.0));
        assert!(!line.hit(Point::new(50.0, 10.0), 2.0));
        assert!(!line.hit(Point::new(110.0, 0.0), 2.0));

        let el = shape(
            ShapeKind::Ellipse,
            Point::new(0.0, 0.0),
            Point::new(100.0, 50.0),
        );
        assert!(el.hit(Point::new(50.0, 25.0), 0.0));
        assert!(!el.hit(Point::new(2.0, 2.0), 0.0));

        let rect = shape(
            ShapeKind::Rectangle,
            Point::new(10.0, 10.0),
            Point::new(20.0, 20.0),
        );
        assert!(rect.hit(Point::new(15.0, 15.0), 0.0));
        assert!(!rect.hit(Point::new(30.0, 15.0), 0.0));

        let mut free = shape(
            ShapeKind::Freehand,
            Point::new(0.0, 0.0),
            Point::new(0.0, 0.0),
        );
        free.points = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            Point::new(20.0, 0.0),
        ];
        assert!(free.hit(Point::new(15.0, 5.0), 1.0));
        assert!(!free.hit(Point::new(10.0, 0.0), 1.0));

        let mut step = shape(
            ShapeKind::Step,
            Point::new(50.0, 50.0),
            Point::new(50.0, 50.0),
        );
        step.style.font_size = 20.0;
        assert!(step.hit(Point::new(60.0, 50.0), 0.0));
        assert!(!step.hit(Point::new(80.0, 50.0), 0.0));
    }

    #[test]
    fn freehand_resize_scales_points() {
        let mut f = shape(
            ShapeKind::Freehand,
            Point::new(0.0, 0.0),
            Point::new(0.0, 0.0),
        );
        f.points = vec![Point::new(0.0, 0.0), Point::new(10.0, 10.0)];
        let orig = f.clone();
        f.resize(&orig, Handle::BottomRight, Point::new(20.0, 40.0), false);
        assert_eq!(f.points, vec![Point::new(0.0, 0.0), Point::new(20.0, 40.0)]);
        assert_eq!(f.bounds(), Rect::new(0.0, 0.0, 20.0, 40.0));
    }

    #[test]
    fn translate_moves_everything() {
        let mut b = shape(
            ShapeKind::SpeechBalloon,
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
        );
        b.tail = Point::new(5.0, 30.0);
        b.translate(Point::new(3.0, -2.0));
        assert_eq!(b.rect(), Rect::new(3.0, -2.0, 10.0, 10.0));
        assert_eq!(b.tail, Point::new(8.0, 28.0));
    }

    #[test]
    fn creation_constraints() {
        let mut r = shape(
            ShapeKind::Rectangle,
            Point::new(0.0, 0.0),
            Point::new(0.0, 0.0),
        );
        r.update_create(Point::new(30.0, -10.0), true);
        assert_eq!(r.rect(), Rect::new(0.0, -30.0, 30.0, 30.0));
        let mut l = shape(ShapeKind::Line, Point::new(0.0, 0.0), Point::new(0.0, 0.0));
        l.update_create(Point::new(100.0, 4.0), true);
        assert!((l.end.y).abs() < 1e-9);
        assert!(l.end.x > 99.0);
        assert!(
            shape(
                ShapeKind::Rectangle,
                Point::new(0.0, 0.0),
                Point::new(1.0, 50.0)
            )
            .is_degenerate()
        );
        let mut click = shape(ShapeKind::Blur, Point::new(5.0, 5.0), Point::new(5.0, 5.0));
        assert!(!click.apply_click_defaults());
        let mut st = shape(
            ShapeKind::Sticker,
            Point::new(100.0, 100.0),
            Point::new(100.0, 100.0),
        );
        assert!(st.apply_click_defaults());
        assert_eq!(st.rect().center(), Point::new(100.0, 100.0));
        assert_eq!(st.rect().w, STICKER_SIZE);
    }

    #[test]
    fn step_labels() {
        assert_eq!(step_label(3, StepStyle::Numbers), "3");
        assert_eq!(step_label(1, StepStyle::LettersUpper), "A");
        assert_eq!(step_label(26, StepStyle::LettersUpper), "Z");
        assert_eq!(step_label(27, StepStyle::LettersUpper), "AA");
        assert_eq!(step_label(28, StepStyle::LettersLower), "ab");
        assert_eq!(step_label(4, StepStyle::Roman), "IV");
        assert_eq!(step_label(1994, StepStyle::Roman), "MCMXCIV");
    }

    /// Renders every shape kind; set `WS_EDITOR_DEMO_OUT=/path.png` to inspect the result.
    #[test]
    fn render_demo_document() {
        let (w, h) = (1000u32, 700u32);
        let mut base = RgbaImage::new(w, h);
        for (x, y, px) in base.enumerate_pixels_mut() {
            let c = if (x / 25 + y / 25) % 2 == 0 { 230 } else { 150 };
            *px = image::Rgba([c, (x * 255 / w) as u8, (y * 255 / h) as u8, 255]);
        }
        let shapes = demo_shapes(w as f64, h as f64);
        let out = render::export(&base, &shapes);
        assert_eq!(out.dimensions(), (w, h));
        assert_ne!(out, base);
        if let Ok(path) = std::env::var("WS_EDITOR_DEMO_OUT") {
            out.save(path).unwrap();
        }
    }

    #[test]
    fn color_conversion() {
        let c = Color::from_rgba8([255, 128, 0, 64]);
        assert_eq!(c.to_rgba8(), [255, 128, 0, 64]);
    }
}
