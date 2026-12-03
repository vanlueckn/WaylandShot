//! Document model (base image + shapes) and snapshot-based undo/redo.
//!
//! Snapshots are cheap: the base image is shared via `Rc` and only replaced by canvas operations.

use std::rc::Rc;

use image::{Rgba, RgbaImage, imageops};

use super::render;
use super::shapes::{Point, Rect, Shape};

#[derive(Clone)]
pub struct Document {
    pub base: Rc<RgbaImage>,
    pub shapes: Vec<Shape>,
    /// Number the next step marker gets.
    pub next_step: u32,
    /// Revision id, used for "unsaved changes" tracking.
    pub rev: u64,
}

impl Document {
    pub fn new(base: RgbaImage) -> Self {
        Self {
            base: Rc::new(base),
            shapes: Vec::new(),
            next_step: 1,
            rev: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.base.width()
    }
    pub fn height(&self) -> u32 {
        self.base.height()
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.shapes.iter().position(|s| s.id == id)
    }
    pub fn get(&self, id: u64) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.id == id)
    }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Shape> {
        self.shapes.iter_mut().find(|s| s.id == id)
    }

    /// Topmost shape hit at `p`.
    pub fn hit(&self, p: Point, tol: f64) -> Option<u64> {
        self.shapes
            .iter()
            .rev()
            .find(|s| s.hit(p, tol))
            .map(|s| s.id)
    }

    /// Render everything at original resolution.
    pub fn export(&self) -> RgbaImage {
        render::export(&self.base, &self.shapes)
    }

    /// Crop the canvas to `r` (image pixels). Shapes stay editable and are shifted.
    pub fn crop(&mut self, r: Rect) -> bool {
        let Some((x0, y0, x1, y1)) =
            render::clamp_rect(r, self.width() as i32, self.height() as i32)
        else {
            return false;
        };
        let img = imageops::crop_imm(
            &*self.base,
            x0 as u32,
            y0 as u32,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        )
        .to_image();
        self.base = Rc::new(img);
        let d = Point::new(-(x0 as f64), -(y0 as f64));
        for s in &mut self.shapes {
            s.translate(d);
        }
        true
    }

    /// Expand the canvas by `pad` pixels on every side, filled with `color`.
    pub fn pad(&mut self, pad: u32, color: Rgba<u8>) {
        let (w, h) = (self.width() + 2 * pad, self.height() + 2 * pad);
        let mut img = RgbaImage::from_pixel(w, h, color);
        imageops::replace(&mut img, &*self.base, pad as i64, pad as i64);
        self.base = Rc::new(img);
        let d = Point::new(pad as f64, pad as f64);
        for s in &mut self.shapes {
            s.translate(d);
        }
    }

    /// Merge all shapes into the base image, then apply `f` to it.
    pub fn flatten_with(&mut self, f: impl FnOnce(RgbaImage) -> RgbaImage) {
        let flat = self.export();
        self.shapes.clear();
        self.base = Rc::new(f(flat));
    }

    /// Large pixel buffers this snapshot holds, as `(identity, bytes)`. Snapshots share buffers
    /// through `Rc`, so the identity (allocation address) lets the history count each only once.
    pub fn buffers(&self) -> Vec<(usize, usize)> {
        let mut out = vec![(Rc::as_ptr(&self.base) as usize, self.base.as_raw().len())];
        for s in &self.shapes {
            if let Some(img) = &s.image {
                out.push((Rc::as_ptr(img) as usize, img.byte_size()));
            }
        }
        out
    }

    /// Bounding box of the content that differs from the top-left pixel color.
    pub fn auto_crop_rect(&self) -> Option<Rect> {
        let img = self.export();
        auto_crop_bounds(&img, 8)
    }
}

/// Bounds of pixels differing from the corner color by more than `tolerance` per channel.
pub fn auto_crop_bounds(img: &RgbaImage, tolerance: u8) -> Option<Rect> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let bg = img.get_pixel(0, 0).0;
    let differs = |p: &Rgba<u8>| p.0.iter().zip(bg).any(|(a, b)| a.abs_diff(b) > tolerance);
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if differs(p) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 == u32::MAX {
        return None;
    }
    Some(Rect::new(
        x0 as f64,
        y0 as f64,
        (x1 - x0 + 1) as f64,
        (y1 - y0 + 1) as f64,
    ))
}

/// Reports the distinct buffers a snapshot holds as `(identity, bytes)` pairs.
pub type Measure<T> = fn(&T) -> Vec<(usize, usize)>;

pub struct History<T> {
    undo: Vec<T>,
    redo: Vec<T>,
    limit: usize,
    /// Byte budget over the distinct buffers held by all snapshots.
    budget: Option<(usize, Measure<T>)>,
}

impl<T> History<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            budget: None,
        }
    }

    /// Also drop the oldest undo steps while the snapshots hold more than `bytes` in total
    /// (buffers shared between snapshots count once). The newest undo step is always kept.
    pub fn with_budget(mut self, bytes: usize, measure: Measure<T>) -> Self {
        self.budget = Some((bytes, measure));
        self
    }

    /// Record the state *before* a modification. Clears the redo stack.
    pub fn push(&mut self, before: T) {
        self.undo.push(before);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.enforce_budget();
    }

    /// Bytes held by the distinct buffers of all snapshots.
    pub fn held_bytes(&self) -> usize {
        let Some((_, measure)) = self.budget else {
            return 0;
        };
        let mut seen = std::collections::HashSet::new();
        self.undo
            .iter()
            .chain(&self.redo)
            .flat_map(measure)
            .filter(|(id, _)| seen.insert(*id))
            .map(|(_, bytes)| bytes)
            .sum()
    }

    fn enforce_budget(&mut self) {
        let Some((bytes, _)) = self.budget else {
            return;
        };
        while self.undo.len() > 1 && self.held_bytes() > bytes {
            self.undo.remove(0);
        }
    }

    /// Drop the most recent snapshot (an operation that turned out to be a no-op) and return it.
    pub fn discard_last(&mut self) -> Option<T> {
        self.undo.pop()
    }

    pub fn undo(&mut self, current: T) -> Result<T, T> {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(current);
                Ok(prev)
            }
            None => Err(current),
        }
    }

    pub fn redo(&mut self, current: T) -> Result<T, T> {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(current);
                Ok(next)
            }
            None => Err(current),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::shapes::{ShapeKind, Style};

    #[test]
    fn undo_redo_cycle() {
        let mut h = History::new(10);
        let mut state = 0;
        h.push(state);
        state = 1;
        h.push(state);
        state = 2;
        state = h.undo(state).unwrap();
        assert_eq!(state, 1);
        state = h.undo(state).unwrap();
        assert_eq!(state, 0);
        assert!(h.undo(state).is_err());
        state = h.redo(state).unwrap();
        assert_eq!(state, 1);
        // A new edit clears redo.
        h.push(state);
        assert!(!h.can_redo());
        assert!(h.can_undo());
    }

    #[test]
    fn history_limit_and_discard() {
        let mut h = History::new(2);
        h.push(1);
        h.push(2);
        h.push(3);
        assert_eq!(h.discard_last(), Some(3));
        assert_eq!(h.undo(0), Ok(2));
        assert_eq!(h.undo(2), Err(2));
    }

    #[test]
    fn history_byte_budget() {
        // Snapshot = one (buffer id, bytes) pair; snapshots with the same id share the buffer.
        fn measure(v: &(usize, usize)) -> Vec<(usize, usize)> {
            vec![*v]
        }
        let mut h = History::new(100).with_budget(100, measure);
        // Many snapshots sharing one 60-byte buffer stay within budget.
        for _ in 0..5 {
            h.push((1, 60));
        }
        assert_eq!(h.held_bytes(), 60);
        assert_eq!(h.undo.len(), 5);
        // A second distinct 60-byte buffer exceeds the budget: oldest entries go.
        h.push((2, 60));
        assert_eq!(h.undo.len(), 1);
        assert_eq!(h.held_bytes(), 60);
        // A single oversized snapshot is still kept so the last step can be undone.
        h.push((3, 500));
        assert_eq!(h.undo.len(), 1);
        assert!(h.can_undo());
    }

    #[test]
    fn document_buffers_are_shared() {
        let d = doc_with_rect();
        let d2 = d.clone();
        let mut h = History::new(10).with_budget(usize::MAX, Document::buffers);
        h.push(d);
        h.push(d2);
        assert_eq!(h.held_bytes(), 100 * 80 * 4);
    }

    fn doc_with_rect() -> Document {
        let mut d = Document::new(RgbaImage::from_pixel(100, 80, Rgba([255, 255, 255, 255])));
        let mut s = Shape::new(
            1,
            ShapeKind::Rectangle,
            Point::new(20.0, 20.0),
            Style::default_for(ShapeKind::Rectangle),
        );
        s.end = Point::new(40.0, 50.0);
        s.style.shadow = false;
        d.shapes.push(s);
        d
    }

    #[test]
    fn export_size_and_crop() {
        let mut d = doc_with_rect();
        assert_eq!(d.export().dimensions(), (100, 80));
        assert!(d.crop(Rect::new(10.0, 10.0, 50.5, 30.0)));
        assert_eq!(d.export().dimensions(), (51, 30));
        assert_eq!(d.shapes[0].rect(), Rect::new(10.0, 10.0, 20.0, 30.0));
        // Crop outside the canvas is rejected.
        assert!(!d.crop(Rect::new(500.0, 500.0, 10.0, 10.0)));
        // Crop partially outside is clamped.
        assert!(d.crop(Rect::new(-10.0, -10.0, 30.0, 1000.0)));
        assert_eq!(d.export().dimensions(), (20, 30));
    }

    #[test]
    fn export_draws_shapes() {
        let d = doc_with_rect();
        let img = d.export();
        // Border pixel on the rect edge is red-ish, center stays white (no fill).
        let border = img.get_pixel(20, 35).0;
        assert!(border[0] > 150 && border[1] < 100, "{border:?}");
        assert_eq!(img.get_pixel(30, 35).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(80, 70).0, [255, 255, 255, 255]);
    }

    #[test]
    fn pad_and_flatten() {
        let mut d = doc_with_rect();
        d.pad(10, Rgba([0, 0, 0, 255]));
        assert_eq!((d.width(), d.height()), (120, 100));
        assert_eq!(d.shapes[0].rect().tl(), Point::new(30.0, 30.0));
        assert_eq!(d.base.get_pixel(0, 0).0, [0, 0, 0, 255]);
        d.flatten_with(|img| imageops::rotate90(&img));
        assert!(d.shapes.is_empty());
        assert_eq!((d.width(), d.height()), (100, 120));
    }

    #[test]
    fn auto_crop() {
        let mut img = RgbaImage::from_pixel(50, 40, Rgba([255, 255, 255, 255]));
        for x in 10..20 {
            for y in 5..15 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        assert_eq!(
            auto_crop_bounds(&img, 8),
            Some(Rect::new(10.0, 5.0, 10.0, 10.0))
        );
        let blank = RgbaImage::from_pixel(5, 5, Rgba([1, 2, 3, 255]));
        assert_eq!(auto_crop_bounds(&blank, 8), None);
    }

    #[test]
    fn blur_effect_shape_in_export() {
        let mut img = RgbaImage::from_pixel(40, 40, Rgba([0, 0, 0, 255]));
        for y in 0..40 {
            for x in 20..40 {
                img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        let mut d = Document::new(img);
        let mut s = Shape::new(
            1,
            ShapeKind::Blur,
            Point::new(10.0, 10.0),
            Style::default_for(ShapeKind::Blur),
        );
        s.end = Point::new(30.0, 30.0);
        s.style.blur_radius = 6.0;
        d.shapes.push(s);
        let out = d.export();
        let v = out.get_pixel(20, 20).0[0];
        assert!(v > 30 && v < 225, "edge should be blurred, got {v}");
        // Outside the region untouched.
        assert_eq!(out.get_pixel(20, 2).0[0], 255);
        assert_eq!(out.get_pixel(19, 2).0[0], 0);
    }
}
