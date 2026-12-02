//! Scrolling capture: capture a region repeatedly while the content scrolls (automatically via
//! `ydotool`/`wlrctl` when available, otherwise the user scrolls), then stitch the frames.

use image::RgbaImage;

/// Per-row fingerprints (sampled), used to find vertical overlaps quickly.
fn row_hashes(img: &RgbaImage) -> Vec<u64> {
    let w = img.width();
    // Ignore a margin on both sides (scrollbars) and sample every few pixels.
    let x0 = w / 20;
    let x1 = w - w / 20 - 16.min(w / 10);
    (0..img.height())
        .map(|y| {
            let mut h: u64 = 1469598103934665603;
            let mut x = x0;
            while x < x1.max(x0 + 1) {
                let p = img.get_pixel(x.min(w - 1), y).0;
                for c in &p[..3] {
                    h = (h ^ *c as u64).wrapping_mul(1099511628211);
                }
                x += 2;
            }
            h
        })
        .collect()
}

/// Find how many pixels `next` is scrolled relative to `prev` (0 = no movement / no match).
pub fn find_scroll_offset(prev: &RgbaImage, next: &RgbaImage) -> u32 {
    if prev.dimensions() != next.dimensions() {
        return 0;
    }
    let (a, b) = (row_hashes(prev), row_hashes(next));
    let h = a.len();
    if a == b {
        return 0;
    }
    let min_overlap = (h / 8).max(8);
    let mut best = (0usize, 0.0f64);
    for dy in 1..h.saturating_sub(min_overlap) {
        let overlap = h - dy;
        // Compare prev[dy..] with next[..overlap], skipping uniform rows that match anything.
        let mut matches = 0usize;
        let mut informative = 0usize;
        for i in 0..overlap {
            if i > 0 && b[i] == b[i - 1] {
                continue;
            }
            informative += 1;
            if a[dy + i] == b[i] {
                matches += 1;
            }
        }
        if informative < 4 {
            continue;
        }
        let score = matches as f64 / informative as f64;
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
            let v = ((y * 37) ^ (y / 3 * 11) ^ (x / 8)) as u8;
            image::Rgba([v, (y % 251) as u8, (y / 251) as u8, 255])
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
}
