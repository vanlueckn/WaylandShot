//! Scrolling capture: capture a region repeatedly while the content scrolls (automatically via
//! `ydotool`/`wlrctl` when available, otherwise the user scrolls), then stitch the frames.

use image::RgbaImage;

/// Per-row signatures: luminance sampled at up to 128 columns, ignoring a margin on both sides
/// (scrollbars).
fn row_signatures(img: &RgbaImage) -> Vec<Vec<u8>> {
    let w = img.width();
    let x0 = w / 20;
    let x1 = (w - w / 20 - 16.min(w / 10)).max(x0 + 1);
    let n = (x1 - x0).min(128);
    (0..img.height())
        .map(|y| {
            (0..n)
                .map(|i| {
                    let x = (x0 + i * (x1 - x0) / n).min(w - 1);
                    let p = img.get_pixel(x, y).0;
                    ((p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10) as u8
                })
                .collect()
        })
        .collect()
}

/// Rows match when they differ only slightly (compositor effects such as the screenshot flash
/// of GNOME tint whole frames a little).
fn rows_match(a: &[u8], b: &[u8]) -> bool {
    // A uniform brightness shift between the rows is ignored.
    let n = a.len().max(1) as i32;
    let shift = a
        .iter()
        .zip(b)
        .map(|(x, y)| *x as i32 - *y as i32)
        .sum::<i32>()
        / n;
    let total: i32 = a
        .iter()
        .zip(b)
        .map(|(x, y)| (*x as i32 - *y as i32 - shift).abs())
        .sum();
    total <= 4 * n
}

/// Find how many pixels `next` is scrolled relative to `prev` (0 = no movement / no match).
pub fn find_scroll_offset(prev: &RgbaImage, next: &RgbaImage) -> u32 {
    if prev.dimensions() != next.dimensions() {
        return 0;
    }
    let (a, b) = (row_signatures(prev), row_signatures(next));
    let h = a.len();
    if a.iter().zip(&b).all(|(x, y)| rows_match(x, y)) {
        return 0;
    }
    // Rows that look like their predecessor (blank lines) match anything; skip them.
    let informative: Vec<usize> = (0..h)
        .filter(|&i| i == 0 || !rows_match(&b[i], &b[i - 1]))
        .collect();
    let min_overlap = (h / 8).max(8);
    let mut best = (0usize, 0.0f64);
    for dy in 1..h.saturating_sub(min_overlap) {
        let overlap = h - dy;
        let rows = informative.iter().take_while(|&&i| i < overlap);
        let (mut matches, mut count) = (0usize, 0usize);
        for &i in rows {
            count += 1;
            if rows_match(&a[dy + i], &b[i]) {
                matches += 1;
            }
        }
        if count < 4 {
            continue;
        }
        let score = matches as f64 / count as f64;
        if score > best.1 + 1e-9 {
            best = (dy, score);
        }
    }
    if best.1 >= 0.9 { best.0 as u32 } else { 0 }
}

/// Stitch frames vertically using detected offsets. Frames without movement are skipped.
pub fn stitch(frames: &[RgbaImage]) -> Option<RgbaImage> {
    let first = frames.first()?;
    let w = first.width();
    let h = first.height();
    let mut offsets = Vec::new();
    let mut prev = first;
    for f in &frames[1..] {
        let dy = find_scroll_offset(prev, f);
        if dy > 0 {
            offsets.push((f, dy));
            prev = f;
        }
    }
    let total: u32 = h + offsets.iter().map(|(_, d)| d).sum::<u32>();
    let mut out = RgbaImage::new(w, total);
    image::imageops::replace(&mut out, first, 0, 0);
    let mut y = h;
    for (f, dy) in offsets {
        // Append only the new bottom part of the frame.
        let part = image::imageops::crop_imm(f, 0, h - dy, w, dy).to_image();
        image::imageops::replace(&mut out, &part, 0, y as i64);
        y += dy;
    }
    Some(out)
}

/// Try to scroll down programmatically. Returns false if no tool is available.
pub fn auto_scroll() -> bool {
    use crate::capture::backend::has_program;
    if has_program("ydotool") {
        // Mouse wheel down by 3 notches (REL_WHEEL = 8).
        return std::process::Command::new("ydotool")
            .args(["mousemove", "-w", "--", "0", "-3"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }
    if has_program("wlrctl") {
        return std::process::Command::new("wlrctl")
            .args(["pointer", "scroll", "120", "0"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(total: u32, w: u32) -> RgbaImage {
        RgbaImage::from_fn(w, total, |x, y| {
            // Pseudo-random per 4×1 block: every row is distinct, like real content.
            let mut h = (x / 4).wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B);
            h ^= h >> 15;
            h = h.wrapping_mul(0xC2B2_AE35);
            h ^= h >> 13;
            image::Rgba([h as u8, (h >> 8) as u8, (h >> 16) as u8, 255])
        })
    }

    #[test]
    fn stitches_scrolled_frames() {
        let full = page(600, 120);
        let frame = |y: u32| image::imageops::crop_imm(&full, 0, y, 120, 200).to_image();
        let frames = vec![
            frame(0),
            frame(0),
            frame(90),
            frame(180),
            frame(330),
            frame(400),
        ];
        assert_eq!(find_scroll_offset(&frames[0], &frames[2]), 90);
        let out = stitch(&frames).unwrap();
        assert_eq!(out.height(), 600);
        assert_eq!(out, full);
    }

    #[test]
    fn tolerates_a_slight_tint() {
        let full = page(600, 120);
        let frame = |y: u32| image::imageops::crop_imm(&full, 0, y, 120, 200).to_image();
        let mut tinted = frame(70);
        for p in tinted.pixels_mut() {
            for c in &mut p.0[..3] {
                *c = (*c as u32 * 96 / 100 + 10).min(255) as u8;
            }
        }
        assert_eq!(find_scroll_offset(&frame(0), &tinted), 70);
    }
}
