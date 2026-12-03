//! Conversions between `image::RgbaImage`, cairo surfaces and GDK textures, plus encoding.

use crate::config::ImageFormat;
use anyhow::Result;
use gtk::{cairo, gdk, glib};
use image::RgbaImage;
use std::io::Cursor;

/// Byte offsets of (R, G, B, A) inside one native-endian cairo ARGB32 pixel.
#[cfg(target_endian = "little")]
const IDX: [usize; 4] = [2, 1, 0, 3];
#[cfg(target_endian = "big")]
const IDX: [usize; 4] = [1, 2, 3, 0];

/// Largest side length cairo image surfaces support.
pub const MAX_SURFACE_SIDE: u32 = 32767;

/// RGBA (straight alpha) → cairo ARGB32 (premultiplied, native-endian).
///
/// Panics when cairo cannot create the surface (sides above [`MAX_SURFACE_SIDE`] or out of
/// memory); prefer [`try_to_surface`] for images of unknown size.
pub fn to_surface(img: &RgbaImage) -> cairo::ImageSurface {
    try_to_surface(img).expect("surface")
}

/// RGBA (straight alpha) → cairo ARGB32, or `None` when cairo cannot create a surface of
/// this size.
pub fn try_to_surface(img: &RgbaImage) -> Option<cairo::ImageSurface> {
    let (w, h) = img.dimensions();
    if w > MAX_SURFACE_SIDE || h > MAX_SURFACE_SIDE {
        return None;
    }
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        for (y, row) in img.rows().enumerate() {
            let line = &mut data[y * stride..y * stride + w as usize * 4];
            for (x, p) in row.enumerate() {
                let [r, g, b, a] = p.0;
                let pm = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
                let px = &mut line[x * 4..x * 4 + 4];
                px[IDX[0]] = pm(r);
                px[IDX[1]] = pm(g);
                px[IDX[2]] = pm(b);
                px[IDX[3]] = a;
            }
        }
    }
    Some(surface)
}

/// cairo ARGB32 → RGBA.
#[cfg(test)]
pub fn from_surface(surface: &mut cairo::ImageSurface) -> RgbaImage {
    surface.flush();
    let (w, h) = (surface.width() as u32, surface.height() as u32);
    let stride = surface.stride() as usize;
    let data = surface.data().expect("surface data");
    let mut img = RgbaImage::new(w, h);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let o = y * stride + x * 4;
            let px = &data[o..o + 4];
            let (r, g, b, a) = (px[IDX[0]], px[IDX[1]], px[IDX[2]], px[IDX[3]]);
            let un = |c: u8| {
                if a == 0 {
                    0
                } else {
                    ((c as u16 * 255 + a as u16 / 2) / a as u16).min(255) as u8
                }
            };
            img.put_pixel(x as u32, y as u32, image::Rgba([un(r), un(g), un(b), a]));
        }
    }
    img
}

pub fn to_texture(img: &RgbaImage) -> gdk::Texture {
    let (w, h) = img.dimensions();
    let bytes = glib::Bytes::from(img.as_raw().as_slice());
    gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        w as usize * 4,
    )
    .upcast()
}

pub fn from_texture(tex: &gdk::Texture) -> RgbaImage {
    let mut dl = gdk::TextureDownloader::new(tex);
    dl.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = dl.download_bytes();
    let (w, h) = (tex.width() as u32, tex.height() as u32);
    let mut img = RgbaImage::new(w, h);
    for y in 0..h as usize {
        let row = &bytes[y * stride..y * stride + w as usize * 4];
        img.as_mut()[y * w as usize * 4..(y + 1) * w as usize * 4].copy_from_slice(row);
    }
    img
}

use gtk::prelude::{Cast, TextureExt};

pub fn encode(img: &RgbaImage, format: ImageFormat, jpeg_quality: u8) -> Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    match format {
        ImageFormat::Png => img.write_to(&mut buf, image::ImageFormat::Png)?,
        ImageFormat::Jpeg => {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut buf,
                jpeg_quality.clamp(1, 100),
            );
            rgb.write_with_encoder(enc)?;
        }
        ImageFormat::Webp => img.write_to(&mut buf, image::ImageFormat::WebP)?,
        ImageFormat::Bmp => image::DynamicImage::ImageRgba8(img.clone())
            .to_rgb8()
            .write_to(&mut buf, image::ImageFormat::Bmp)?,
        ImageFormat::Gif => img.write_to(&mut buf, image::ImageFormat::Gif)?,
        ImageFormat::Tiff => img.write_to(&mut buf, image::ImageFormat::Tiff)?,
    }
    Ok(buf.into_inner())
}

/// Scale to fit inside (max_w, max_h); 0 means unconstrained.
pub fn thumbnail(img: &RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let sx = if max_w == 0 {
        f64::INFINITY
    } else {
        max_w as f64 / w as f64
    };
    let sy = if max_h == 0 {
        f64::INFINITY
    } else {
        max_h as f64 / h as f64
    };
    let s = sx.min(sy).min(1.0);
    if !s.is_finite() || s >= 1.0 {
        return img.clone();
    }
    let nw = ((w as f64 * s).round() as u32).max(1);
    let nh = ((h as f64 * s).round() as u32).max(1);
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Lanczos3)
}

pub fn hex(c: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_roundtrip() {
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 128, 255, 255]));
        img.put_pixel(2, 1, image::Rgba([10, 20, 30, 0]));
        let mut s = to_surface(&img);
        let back = from_surface(&mut s);
        assert_eq!(back.get_pixel(0, 0), img.get_pixel(0, 0));
        assert_eq!(back.get_pixel(1, 0), img.get_pixel(1, 0));
        assert_eq!(back.get_pixel(2, 1).0[3], 0);
    }

    #[test]
    fn try_surface_rejects_oversized() {
        assert!(try_to_surface(&RgbaImage::new(MAX_SURFACE_SIDE + 1, 1)).is_none());
        assert!(try_to_surface(&RgbaImage::new(4, 4)).is_some());
    }

    #[test]
    fn surface_matches_native_argb() {
        let mut img = RgbaImage::new(1, 1);
        img.put_pixel(0, 0, image::Rgba([0x11, 0x22, 0x33, 0xff]));
        let mut s = try_to_surface(&img).unwrap();
        s.flush();
        let data = s.data().unwrap();
        let v = u32::from_ne_bytes(data[0..4].try_into().unwrap());
        assert_eq!(v, 0xff11_2233);
    }

    #[test]
    fn thumb_size() {
        let img = RgbaImage::new(400, 200);
        assert_eq!(thumbnail(&img, 200, 0).dimensions(), (200, 100));
        assert_eq!(thumbnail(&img, 0, 0).dimensions(), (400, 200));
    }
}
