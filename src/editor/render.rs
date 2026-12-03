//! Pixel plumbing: `RgbaImage` ↔ cairo ARGB32 (premultiplied, native endian) conversions,
//! pixel effects (blur, pixelate) that operate on raw 4-byte-per-pixel buffers, and the
//! document compositor used for both the on-screen preview and the final export.

use gtk::cairo::{self, Format, ImageSurface};
use image::RgbaImage;

use super::shapes::{Rect, Shape, ShapeKind};

/// Largest width/height a cairo image surface accepts.
pub const MAX_DIM: u32 = 32767;

/// Can a `w`×`h` image be turned into a cairo surface? Cairo limits each side to 32767 px and
/// pixman needs `stride * height` (4 bytes per pixel) to fit in an `i32`.
pub fn fits_surface(w: u32, h: u32) -> bool {
    w >= 1
        && h >= 1
        && w <= MAX_DIM
        && h <= MAX_DIM
        && (w as u64) * (h as u64) * 4 <= i32::MAX as u64
}

/// An owned premultiplied ARGB32 pixel buffer in cairo's native layout.
#[derive(Clone)]
pub struct Bgra {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub data: Vec<u8>,
}

impl Bgra {
    pub fn new(width: i32, height: i32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let stride = Format::ARgb32
            .stride_for_width(width as u32)
            .unwrap_or(width * 4);
        Self {
            width,
            height,
            stride,
            data: vec![0; stride as usize * height as usize],
        }
    }

    pub fn try_into_surface(self) -> Result<ImageSurface, cairo::Error> {
        ImageSurface::create_for_data(
            self.data,
            Format::ARgb32,
            self.width,
            self.height,
            self.stride,
        )
    }

    /// Callers keep images within [`fits_surface`], so this only fails on allocation failure.
    pub fn into_surface(self) -> ImageSurface {
        self.try_into_surface().expect("cairo image surface")
    }

    /// Take the pixels back out of a surface. The surface must not be referenced elsewhere.
    pub fn from_surface(mut surface: ImageSurface) -> Self {
        surface.flush();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let data = match surface.data() {
            Ok(d) => d.to_vec(),
            Err(_) => vec![0; stride.max(0) as usize * height.max(0) as usize],
        };
        Self {
            width,
            height,
            stride,
            data,
        }
    }
}

/// Byte offsets of R, G, B, A inside one native-endian ARGB32 pixel.
#[cfg(target_endian = "little")]
const IDX: [usize; 4] = [2, 1, 0, 3];
#[cfg(target_endian = "big")]
const IDX: [usize; 4] = [1, 2, 3, 0];

#[inline]
fn premul(c: u8, a: u8) -> u8 {
    ((c as u32 * a as u32 + 127) / 255) as u8
}

#[inline]
fn unpremul(c: u8, a: u8) -> u8 {
    if a == 0 {
        0
    } else {
        ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8
    }
}

pub fn rgba_to_bgra(img: &RgbaImage) -> Bgra {
    let mut out = Bgra::new(img.width() as i32, img.height() as i32);
    let stride = out.stride as usize;
    for (y, row) in img.rows().enumerate() {
        let line = &mut out.data[y * stride..];
        for (x, p) in row.enumerate() {
            let [r, g, b, a] = p.0;
            let px = &mut line[x * 4..x * 4 + 4];
            px[IDX[0]] = premul(r, a);
            px[IDX[1]] = premul(g, a);
            px[IDX[2]] = premul(b, a);
            px[IDX[3]] = a;
        }
    }
    out
}

pub fn bgra_to_rgba(b: &Bgra) -> RgbaImage {
    let mut img = RgbaImage::new(b.width as u32, b.height as u32);
    let stride = b.stride as usize;
    for (y, row) in img.rows_mut().enumerate() {
        let line = &b.data[y * stride..];
        for (x, p) in row.enumerate() {
            let px = &line[x * 4..x * 4 + 4];
            let a = px[IDX[3]];
            p.0 = [
                unpremul(px[IDX[0]], a),
                unpremul(px[IDX[1]], a),
                unpremul(px[IDX[2]], a),
                a,
            ];
        }
    }
    img
}

pub fn surface_to_rgba(surface: ImageSurface) -> RgbaImage {
    bgra_to_rgba(&Bgra::from_surface(surface))
}

/// Integer pixel rectangle clamped to a `w`×`h` buffer: (x0, y0, x1, y1), exclusive end.
pub fn clamp_rect(r: Rect, w: i32, h: i32) -> Option<(usize, usize, usize, usize)> {
    let x0 = r.x.floor().max(0.0) as i64;
    let y0 = r.y.floor().max(0.0) as i64;
    let x1 = (r.x + r.w).ceil().min(w as f64) as i64;
    let y1 = (r.y + r.h).ceil().min(h as f64) as i64;
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
    }
}

/// Pixelate (mosaic) a region of a 4-byte-per-pixel buffer. Blocks are aligned to the region's
/// origin; every channel is averaged independently, so this works for RGBA and premultiplied BGRA.
pub fn pixelate(data: &mut [u8], w: i32, h: i32, stride: i32, region: Rect, size: u32) {
    let Some((x0, y0, x1, y1)) = clamp_rect(region, w, h) else {
        return;
    };
    let size = size.max(2) as usize;
    let stride = stride as usize;
    let mut by = y0;
    while by < y1 {
        let ey = (by + size).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + size).min(x1);
            let mut sum = [0u64; 4];
            for y in by..ey {
                for x in bx..ex {
                    let o = y * stride + x * 4;
                    for c in 0..4 {
                        sum[c] += data[o + c] as u64;
                    }
                }
            }
            let n = ((ey - by) * (ex - bx)) as u64;
            let avg = sum.map(|s| ((s + n / 2) / n) as u8);
            for y in by..ey {
                for x in bx..ex {
                    let o = y * stride + x * 4;
                    data[o..o + 4].copy_from_slice(&avg);
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// One horizontal or vertical box-blur pass over `[x0,x1)×[y0,y1)` with edge clamping.
fn box_pass(
    data: &mut [u8],
    stride: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    r: usize,
    horizontal: bool,
    tmp: &mut Vec<[u32; 4]>,
) {
    let (outer, inner) = if horizontal {
        ((y0, y1), (x0, x1))
    } else {
        ((x0, x1), (y0, y1))
    };
    let len = inner.1 - inner.0;
    let window = (2 * r + 1) as u32;
    for o in outer.0..outer.1 {
        let off = |i: usize| -> usize {
            if horizontal {
                o * stride + (inner.0 + i) * 4
            } else {
                (inner.0 + i) * stride + o * 4
            }
        };
        tmp.clear();
        for i in 0..len {
            let p = off(i);
            tmp.push([
                data[p] as u32,
                data[p + 1] as u32,
                data[p + 2] as u32,
                data[p + 3] as u32,
            ]);
        }
        let at = |i: isize| -> [u32; 4] { tmp[i.clamp(0, len as isize - 1) as usize] };
        let mut acc = [0u32; 4];
        for i in -(r as isize)..=(r as isize) {
            let v = at(i);
            for c in 0..4 {
                acc[c] += v[c];
            }
        }
        for i in 0..len {
            let p = off(i);
            for c in 0..4 {
                data[p + c] = ((acc[c] + window / 2) / window) as u8;
            }
            let add = at(i as isize + r as isize + 1);
            let sub = at(i as isize - r as isize);
            for c in 0..4 {
                acc[c] = acc[c] + add[c] - sub[c];
            }
        }
    }
}

/// Approximate gaussian blur (3 box passes in each direction) restricted to a region.
pub fn blur(data: &mut [u8], w: i32, h: i32, stride: i32, region: Rect, radius: u32) {
    let Some(rect) = clamp_rect(region, w, h) else {
        return;
    };
    if radius == 0 {
        return;
    }
    // Three box passes of radius r ≈ gaussian with sigma ≈ r.
    let r = ((radius as f64) / 1.7).ceil().max(1.0) as usize;
    let mut tmp = Vec::new();
    for _ in 0..3 {
        box_pass(data, stride as usize, rect, r, true, &mut tmp);
        box_pass(data, stride as usize, rect, r, false, &mut tmp);
    }
}

/// Composite a list of shapes onto a surface. Vector shapes are drawn with cairo; pixel effects
/// (blur/pixelate) read and write the already-rendered pixels underneath them.
pub fn render_shapes(surface: &mut ImageSurface, shapes: &[Shape]) {
    let (w, h) = (surface.width(), surface.height());
    for shape in shapes {
        match shape.kind {
            ShapeKind::Blur | ShapeKind::Pixelate => {
                surface.flush();
                let stride = surface.stride();
                if let Ok(mut data) = surface.data() {
                    let r = shape.bounds();
                    if shape.kind == ShapeKind::Blur {
                        blur(
                            &mut data,
                            w,
                            h,
                            stride,
                            r,
                            shape.style.blur_radius.round() as u32,
                        );
                    } else {
                        pixelate(
                            &mut data,
                            w,
                            h,
                            stride,
                            r,
                            shape.style.pixel_size.round() as u32,
                        );
                    }
                }
                surface.mark_dirty();
            }
            _ => {
                if let Ok(cr) = cairo::Context::new(&*surface) {
                    shape.draw(&cr, surface, w as f64, h as f64);
                }
            }
        }
    }
}

/// Render `base` plus `shapes` into a fresh surface.
pub fn render(base: &Bgra, shapes: &[Shape]) -> ImageSurface {
    let mut surface = base.clone().into_surface();
    render_shapes(&mut surface, shapes);
    surface.flush();
    surface
}

/// Final export at original resolution.
pub fn export(base: &RgbaImage, shapes: &[Shape]) -> RgbaImage {
    let surface = render(&rgba_to_bgra(base), shapes);
    surface_to_rgba(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn roundtrip_opaque_and_transparent() {
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([10, 20, 30, 255]));
        img.put_pixel(2, 0, Rgba([0, 0, 0, 0]));
        img.put_pixel(0, 1, Rgba([200, 100, 50, 128]));
        let b = rgba_to_bgra(&img);
        // Red opaque → B=0, G=0, R=255 in memory on little endian.
        assert_eq!(b.data[IDX[0]], 255);
        assert_eq!(b.data[IDX[2]], 0);
        let back = bgra_to_rgba(&b);
        assert_eq!(back.get_pixel(0, 0), &Rgba([255, 0, 0, 255]));
        assert_eq!(back.get_pixel(1, 0), &Rgba([10, 20, 30, 255]));
        assert_eq!(back.get_pixel(2, 0), &Rgba([0, 0, 0, 0]));
        let p = back.get_pixel(0, 1).0;
        assert_eq!(p[3], 128);
        for (a, b) in p.iter().zip([200u8, 100, 50]) {
            assert!((*a as i32 - b as i32).abs() <= 2, "{p:?}");
        }
    }

    #[test]
    fn surface_roundtrip() {
        let mut img = RgbaImage::new(5, 4);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = Rgba([(x * 40) as u8, (y * 60) as u8, 7, 255]);
        }
        let s = rgba_to_bgra(&img).into_surface();
        assert_eq!(surface_to_rgba(s), img);
    }

    #[test]
    fn pixelate_averages_blocks() {
        let mut img = RgbaImage::new(4, 2);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x % 2 == 0 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([200, 100, 50, 255])
            };
        }
        let (w, h) = (img.width() as i32, img.height() as i32);
        pixelate(&mut img, w, h, w * 4, Rect::new(0.0, 0.0, 2.0, 2.0), 2);
        assert_eq!(img.get_pixel(0, 0), &Rgba([100, 50, 25, 255]));
        assert_eq!(img.get_pixel(1, 1), &Rgba([100, 50, 25, 255]));
        // Outside the region stays untouched.
        assert_eq!(img.get_pixel(2, 0), &Rgba([0, 0, 0, 255]));
        assert_eq!(img.get_pixel(3, 0), &Rgba([200, 100, 50, 255]));
    }

    #[test]
    fn blur_smooths_and_respects_region() {
        let mut img = RgbaImage::from_pixel(20, 1, Rgba([0, 0, 0, 255]));
        img.put_pixel(5, 0, Rgba([255, 255, 255, 255]));
        img.put_pixel(15, 0, Rgba([255, 255, 255, 255]));
        let (w, h) = (img.width() as i32, img.height() as i32);
        blur(&mut img, w, h, w * 4, Rect::new(0.0, 0.0, 10.0, 1.0), 4);
        let peak = img.get_pixel(5, 0).0[0];
        assert!(peak < 255 && peak > 0, "peak {peak}");
        assert!(img.get_pixel(4, 0).0[0] > 0);
        // Alpha of opaque pixels remains opaque.
        assert_eq!(img.get_pixel(3, 0).0[3], 255);
        // Region end is exclusive: pixel 15 untouched.
        assert_eq!(img.get_pixel(15, 0).0[0], 255);
        assert_eq!(img.get_pixel(14, 0).0[0], 0);
    }

    #[test]
    fn blur_uniform_is_identity() {
        let mut img = RgbaImage::from_pixel(8, 8, Rgba([90, 80, 70, 255]));
        let orig = img.clone();
        blur(&mut img, 8, 8, 32, Rect::new(-5.0, -5.0, 50.0, 50.0), 6);
        assert_eq!(img, orig);
    }

    #[test]
    fn surface_limits() {
        assert!(fits_surface(1, 1));
        assert!(fits_surface(32767, 1000));
        assert!(!fits_surface(0, 10));
        assert!(!fits_surface(32768, 1));
        // Both sides within the cairo limit but stride * height overflows i32.
        assert!(!fits_surface(30000, 30000));
    }

    #[test]
    fn clamp_rect_outside() {
        assert_eq!(clamp_rect(Rect::new(-10.0, -10.0, 5.0, 5.0), 10, 10), None);
        assert_eq!(
            clamp_rect(Rect::new(-2.0, 3.5, 20.0, 2.0), 10, 10),
            Some((0, 3, 10, 6))
        );
    }
}
