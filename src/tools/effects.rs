//! Image effects / watermark preset applied by the "Add image effects" after-capture task
//! (ShareX "Image effects"), plus the effects editor window.
//!
//! The pure image code (`apply` and the helpers) has no GTK dependency except cairo/pango
//! for text rendering, which works off the main thread without a display.

#![allow(dead_code)]

use gtk::cairo;
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

pub type Color = [u8; 4];

/// A named, ordered list of effects.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EffectsPreset {
    pub name: String,
    pub effects: Vec<EffectItem>,
}

impl EffectsPreset {
    pub fn is_empty(&self) -> bool {
        !self.effects.iter().any(|e| e.enabled)
    }

    /// Clamp every effect's parameters (see [`Effect::sanitized`]).
    pub fn sanitize(&mut self) {
        for item in &mut self.effects {
            item.effect = item.effect.sanitized();
        }
    }
}

/// One effect in a preset plus its enabled flag. Serialized flat:
/// `{"enabled":true,"type":"Blur","radius":3.0}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EffectItem {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(flatten)]
    pub effect: Effect,
}

fn yes() -> bool {
    true
}

impl EffectItem {
    pub fn new(effect: Effect) -> Self {
        Self {
            enabled: true,
            effect,
        }
    }
}

/// 3×3 anchor used to position watermarks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    #[default]
    BottomRight,
}

impl Anchor {
    pub const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::Top,
        Anchor::TopRight,
        Anchor::Left,
        Anchor::Center,
        Anchor::Right,
        Anchor::BottomLeft,
        Anchor::Bottom,
        Anchor::BottomRight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Anchor::TopLeft => "TopLeft",
            Anchor::Top => "Top",
            Anchor::TopRight => "TopRight",
            Anchor::Left => "Left",
            Anchor::Center => "Center",
            Anchor::Right => "Right",
            Anchor::BottomLeft => "BottomLeft",
            Anchor::Bottom => "Bottom",
            Anchor::BottomRight => "BottomRight",
        }
    }

    /// Top-left position of an `inner` box placed in an `outer` box, offset inwards by
    /// (`ox`, `oy`) from the anchored edges (centre axes are offset in +x/+y).
    pub fn place(self, outer: (u32, u32), inner: (u32, u32), ox: i32, oy: i32) -> (i64, i64) {
        let (ow, oh) = (outer.0 as i64, outer.1 as i64);
        let (iw, ih) = (inner.0 as i64, inner.1 as i64);
        let (ox, oy) = (ox as i64, oy as i64);
        let col = Anchor::ALL.iter().position(|a| *a == self).unwrap() % 3;
        let row = Anchor::ALL.iter().position(|a| *a == self).unwrap() / 3;
        let x = match col {
            0 => ox,
            1 => (ow - iw) / 2 + ox,
            _ => ow - iw - ox,
        };
        let y = match row {
            0 => oy,
            1 => (oh - ih) / 2 + oy,
            _ => oh - ih - oy,
        };
        (x, y)
    }
}

/// All available effects with their parameters. Colours are RGBA.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
#[derive(Default)]
pub enum Effect {
    Border {
        color: Color,
        size: u32,
        inside: bool,
        dashed: bool,
    },
    Shadow {
        opacity: f32,
        size: u32,
        offset_x: i32,
        offset_y: i32,
        color: Color,
    },
    RoundedCorners {
        radius: u32,
    },
    TornEdge {
        depth: u32,
        range: u32,
        top: bool,
        right: bool,
        bottom: bool,
        left: bool,
    },
    Reflection {
        percentage: u32,
        opacity_start: f32,
        opacity_end: f32,
        offset: u32,
    },
    /// Scale by percent.
    Scale {
        percent: f32,
    },
    /// Resize to width/height (0 = automatic). With `keep_aspect` the image fits inside;
    /// with `only_shrink` smaller images are left alone (use for "max width/height").
    Resize {
        width: u32,
        height: u32,
        keep_aspect: bool,
        only_shrink: bool,
    },
    /// Add padding around the image.
    Canvas {
        left: u32,
        top: u32,
        right: u32,
        bottom: u32,
        color: Color,
    },
    Crop {
        left: u32,
        top: u32,
        right: u32,
        bottom: u32,
    },
    Rotate {
        degrees: f32,
        expand: bool,
        background: Color,
    },
    Flip {
        horizontal: bool,
        vertical: bool,
    },
    #[default]
    Grayscale,
    Sepia,
    Invert,
    /// -100..100
    Brightness {
        amount: f32,
    },
    /// -100..100
    Contrast {
        amount: f32,
    },
    /// -100..100 (-100 = grayscale)
    Saturation {
        amount: f32,
    },
    Hue {
        degrees: f32,
    },
    Gamma {
        gamma: f32,
    },
    Colorize {
        color: Color,
        strength: f32,
    },
    Blur {
        radius: f32,
    },
    Pixelate {
        size: u32,
    },
    Sharpen {
        sigma: f32,
        threshold: u32,
    },
    /// Outline around the opaque shape of the image (grows the canvas).
    Outline {
        color: Color,
        size: u32,
    },
    /// Text with %y %mo %d %h %mi %s date placeholders.
    WatermarkText {
        text: String,
        font: String,
        font_size: f32,
        color: Color,
        background: Color,
        padding: u32,
        corner_radius: u32,
        position: Anchor,
        offset_x: i32,
        offset_y: i32,
    },
    WatermarkImage {
        path: String,
        opacity: f32,
        scale_percent: f32,
        position: Anchor,
        offset_x: i32,
        offset_y: i32,
    },
    /// Fill transparent areas with a solid colour or a linear gradient.
    Background {
        color: Color,
        gradient: bool,
        color2: Color,
        angle: f32,
    },
    /// ShareX "Image beautifier": padding with gradient background, rounded image, shadow.
    Beautify {
        padding: u32,
        color: Color,
        gradient: bool,
        color2: Color,
        angle: f32,
        corner_radius: u32,
        shadow_size: u32,
        shadow_opacity: f32,
    },
}

impl Effect {
    /// One instance of every effect with sensible defaults (for the "Add" menu).
    pub fn all_defaults() -> Vec<Effect> {
        use Effect::*;
        vec![
            Border {
                color: [0, 0, 0, 255],
                size: 2,
                inside: false,
                dashed: false,
            },
            Shadow {
                opacity: 0.6,
                size: 12,
                offset_x: 4,
                offset_y: 4,
                color: [0, 0, 0, 255],
            },
            RoundedCorners { radius: 16 },
            TornEdge {
                depth: 12,
                range: 16,
                top: false,
                right: false,
                bottom: true,
                left: false,
            },
            Reflection {
                percentage: 25,
                opacity_start: 0.4,
                opacity_end: 0.0,
                offset: 2,
            },
            Scale { percent: 50.0 },
            Resize {
                width: 1280,
                height: 0,
                keep_aspect: true,
                only_shrink: true,
            },
            Canvas {
                left: 20,
                top: 20,
                right: 20,
                bottom: 20,
                color: [255, 255, 255, 255],
            },
            Crop {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            Rotate {
                degrees: 90.0,
                expand: true,
                background: [0, 0, 0, 0],
            },
            Flip {
                horizontal: true,
                vertical: false,
            },
            Grayscale,
            Sepia,
            Invert,
            Brightness { amount: 20.0 },
            Contrast { amount: 20.0 },
            Saturation { amount: 30.0 },
            Hue { degrees: 90.0 },
            Gamma { gamma: 1.5 },
            Colorize {
                color: [255, 0, 0, 255],
                strength: 0.3,
            },
            Blur { radius: 4.0 },
            Pixelate { size: 10 },
            Sharpen {
                sigma: 1.5,
                threshold: 2,
            },
            Outline {
                color: [255, 0, 0, 255],
                size: 3,
            },
            WatermarkText {
                text: "%y-%mo-%d %h:%mi".into(),
                font: "Sans Bold".into(),
                font_size: 16.0,
                color: [255, 255, 255, 255],
                background: [0, 0, 0, 140],
                padding: 6,
                corner_radius: 4,
                position: Anchor::BottomRight,
                offset_x: 8,
                offset_y: 8,
            },
            WatermarkImage {
                path: String::new(),
                opacity: 0.8,
                scale_percent: 100.0,
                position: Anchor::BottomRight,
                offset_x: 8,
                offset_y: 8,
            },
            Background {
                color: [255, 255, 255, 255],
                gradient: false,
                color2: [200, 200, 200, 255],
                angle: 90.0,
            },
            Beautify {
                padding: 48,
                color: [99, 102, 241, 255],
                gradient: true,
                color2: [236, 72, 153, 255],
                angle: 135.0,
                corner_radius: 12,
                shadow_size: 20,
                shadow_opacity: 0.5,
            },
        ]
    }

    pub fn name(&self) -> &'static str {
        use Effect::*;
        match self {
            Border { .. } => "Border",
            Shadow { .. } => "Shadow",
            RoundedCorners { .. } => "Rounded corners",
            TornEdge { .. } => "Torn edge",
            Reflection { .. } => "Reflection",
            Scale { .. } => "Scale",
            Resize { .. } => "Resize",
            Canvas { .. } => "Canvas padding",
            Crop { .. } => "Crop",
            Rotate { .. } => "Rotate",
            Flip { .. } => "Flip",
            Grayscale => "Grayscale",
            Sepia => "Sepia",
            Invert => "Invert",
            Brightness { .. } => "Brightness",
            Contrast { .. } => "Contrast",
            Saturation { .. } => "Saturation",
            Hue { .. } => "Hue",
            Gamma { .. } => "Gamma",
            Colorize { .. } => "Colorize",
            Blur { .. } => "Blur",
            Pixelate { .. } => "Pixelate",
            Sharpen { .. } => "Sharpen",
            Outline { .. } => "Outline",
            WatermarkText { .. } => "Watermark text",
            WatermarkImage { .. } => "Watermark image",
            Background { .. } => "Background",
            Beautify { .. } => "Beautify",
        }
    }
}

// ───────────────────────────── limits ─────────────────────────────

/// Largest image (in pixels) a single effect may produce: 2^28 px ≈ 1 GiB of RGBA.
pub const MAX_PIXELS: u64 = 1 << 28;

/// Accepted (min, max) for a numeric effect field. `float` tells f32 fields apart from
/// integer fields with the same name (`radius` is a float for Blur, an integer for
/// RoundedCorners). Shared by the editor's spin buttons and [`Effect::sanitized`].
pub fn field_range(key: &str, float: bool) -> (f64, f64) {
    match key {
        "opacity" | "opacity_start" | "opacity_end" | "shadow_opacity" | "strength" => (0.0, 1.0),
        "degrees" | "angle" => (-360.0, 360.0),
        "amount" => (-100.0, 100.0),
        "gamma" => (0.1, 5.0),
        "percent" | "scale_percent" => (1.0, 1000.0),
        "percentage" => (0.0, 100.0),
        "font_size" => (4.0, 400.0),
        "sigma" => (0.1, 20.0),
        "radius" if float => (0.0, 100.0),
        "radius" | "corner_radius" => (0.0, 2000.0),
        "offset" => (0.0, 5000.0),
        k if k.starts_with("offset") => (-5000.0, 5000.0),
        // border / shadow / pixelate / outline thickness
        "size" | "shadow_size" => (0.0, 500.0),
        "depth" | "range" => (0.0, 1000.0),
        "threshold" => (0.0, 255.0),
        "padding" => (0.0, 2000.0),
        "width" | "height" => (0.0, 32767.0),
        _ => (0.0, 10000.0),
    }
}

/// An effect would produce an image above [`MAX_PIXELS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooLarge {
    pub effect: &'static str,
    pub width: u64,
    pub height: u64,
}

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} would produce a {} × {} px image (limit {} megapixels)",
            self.effect,
            self.width,
            self.height,
            MAX_PIXELS / 1_000_000
        )
    }
}

impl std::error::Error for TooLarge {}

/// Fails when a `width`×`height` image would exceed [`MAX_PIXELS`].
pub fn check_pixel_budget(what: &'static str, width: u64, height: u64) -> Result<(), TooLarge> {
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(TooLarge {
            effect: what,
            width,
            height,
        });
    }
    Ok(())
}

impl Effect {
    /// Copy with every numeric parameter clamped to [`field_range`] (non-finite floats are
    /// replaced by the lower bound). Hand-edited presets can contain anything.
    pub fn sanitized(&self) -> Effect {
        let Ok(serde_json::Value::Object(mut map)) = serde_json::to_value(self) else {
            return self.clone();
        };
        for (key, v) in map.iter_mut().filter(|(k, _)| *k != "type") {
            match v {
                serde_json::Value::Number(n) => {
                    let (lo, hi) = field_range(key, n.is_f64());
                    *v = if n.is_f64() {
                        let f = n.as_f64().unwrap_or(lo);
                        serde_json::json!(if f.is_finite() { f.clamp(lo, hi) } else { lo })
                    } else if let Some(i) = n.as_i64() {
                        serde_json::json!(i.clamp(lo as i64, hi as i64))
                    } else {
                        // u64 above i64::MAX
                        serde_json::json!(hi as i64)
                    };
                }
                // serde_json writes NaN / infinite floats as null
                serde_json::Value::Null => *v = serde_json::json!(field_range(key, true).0),
                _ => {}
            }
        }
        serde_json::from_value(serde_json::Value::Object(map)).unwrap_or_else(|_| self.clone())
    }

    /// Size of the image this effect produces from a `w`×`h` input (u64, so absurd
    /// parameters cannot overflow), including its largest intermediate buffer.
    pub fn output_size(&self, (w, h): (u32, u32)) -> (u64, u64) {
        use Effect::*;
        let (w, h) = (w as u64, h as u64);
        match self {
            Border {
                size,
                inside: false,
                ..
            }
            | Outline { size, .. } => (w + 2 * *size as u64, h + 2 * *size as u64),
            Shadow {
                size,
                offset_x,
                offset_y,
                ..
            } => {
                let pad = 2 * *size as i64;
                let span = |len: u64, off: i32| {
                    let (len, off) = (len as i64, off as i64);
                    (len.max(off + len + pad) - 0.min(off - pad)) as u64
                };
                (span(w, *offset_x), span(h, *offset_y))
            }
            Reflection {
                percentage, offset, ..
            } => (
                w,
                h + *offset as u64 + h * (*percentage).min(100) as u64 / 100,
            ),
            Scale { percent } => {
                let f = (*percent as f64 / 100.0).max(0.001);
                (
                    ((w as f64 * f).round() as u64).max(1),
                    ((h as f64 * f).round() as u64).max(1),
                )
            }
            Resize {
                width,
                height,
                keep_aspect,
                only_shrink,
            } => {
                let (nw, nh) = resize_dims(
                    (w as u32, h as u32),
                    *width,
                    *height,
                    *keep_aspect,
                    *only_shrink,
                );
                (nw as u64, nh as u64)
            }
            Canvas {
                left,
                top,
                right,
                bottom,
                ..
            } => (
                w + *left as u64 + *right as u64,
                h + *top as u64 + *bottom as u64,
            ),
            Rotate {
                degrees,
                expand: true,
                ..
            } => {
                // same cases and math as `rotate`
                let d = degrees.rem_euclid(360.0);
                let near = |a: f32| (d - a).abs() < 1e-3;
                if near(90.0) || near(270.0) {
                    return (h, w);
                }
                if near(0.0) || near(180.0) {
                    return (w, h);
                }
                let (s, c) = d.to_radians().sin_cos();
                let (fw, fh) = (w as f32, h as f32);
                (
                    (fw * c.abs() + fh * s.abs()).ceil() as u64,
                    (fw * s.abs() + fh * c.abs()).ceil() as u64,
                )
            }
            Beautify {
                padding,
                shadow_size,
                ..
            } => {
                let grow = 2 * (*padding as u64).max(2 * *shadow_size as u64);
                (w + grow, h + grow)
            }
            _ => (w, h),
        }
    }
}

// ───────────────────────────── applying ─────────────────────────────

/// Apply every enabled effect of `preset` in order. Parameters are clamped; when an effect
/// would exceed [`MAX_PIXELS`] the input is returned unchanged (see [`try_apply`]).
pub fn apply(img: &RgbaImage, preset: &EffectsPreset) -> RgbaImage {
    match try_apply(img, preset) {
        Ok(out) => out,
        Err(e) => {
            log::warn!("image effects skipped: {e}");
            img.clone()
        }
    }
}

/// Apply every enabled effect of `preset`, failing instead of allocating huge images.
pub fn try_apply(img: &RgbaImage, preset: &EffectsPreset) -> Result<RgbaImage, TooLarge> {
    try_apply_cancellable(img, preset, &|| false).map(|o| o.unwrap_or_else(|| img.clone()))
}

/// Like [`try_apply`], but checks `cancelled` between effects and returns `Ok(None)` once
/// it reports true (drops stale preview renders early).
pub fn try_apply_cancellable(
    img: &RgbaImage,
    preset: &EffectsPreset,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<RgbaImage>, TooLarge> {
    let mut out = img.clone();
    for item in preset.effects.iter().filter(|e| e.enabled) {
        if cancelled() {
            return Ok(None);
        }
        out = try_apply_effect(&out, &item.effect)?;
        if out.width() == 0 || out.height() == 0 {
            out = RgbaImage::new(1, 1);
        }
    }
    Ok(Some(out))
}

/// Apply a single effect with clamped parameters, refusing outputs above [`MAX_PIXELS`].
pub fn try_apply_effect(img: &RgbaImage, effect: &Effect) -> Result<RgbaImage, TooLarge> {
    let effect = effect.sanitized();
    let (width, height) = effect.output_size(img.dimensions());
    check_pixel_budget(effect.name(), width, height)?;
    Ok(apply_effect_raw(img, &effect))
}

/// Apply a single effect (parameters clamped, no size limit).
pub fn apply_effect(img: &RgbaImage, effect: &Effect) -> RgbaImage {
    apply_effect_raw(img, &effect.sanitized())
}

fn apply_effect_raw(img: &RgbaImage, effect: &Effect) -> RgbaImage {
    use Effect::*;
    let (w, h) = img.dimensions();
    match effect {
        Border {
            color,
            size,
            inside,
            dashed,
        } => border(img, *color, *size, *inside, *dashed),
        Shadow {
            opacity,
            size,
            offset_x,
            offset_y,
            color,
        } => shadow(img, *color, *opacity, *size, *offset_x, *offset_y),
        RoundedCorners { radius } => {
            let mut o = img.clone();
            round_corners(&mut o, *radius as f32);
            o
        }
        TornEdge {
            depth,
            range,
            top,
            right,
            bottom,
            left,
        } => torn_edge(img, *depth, *range, [*top, *right, *bottom, *left]),
        Reflection {
            percentage,
            opacity_start,
            opacity_end,
            offset,
        } => reflection(img, *percentage, *opacity_start, *opacity_end, *offset),
        Scale { percent } => {
            let f = (percent / 100.0).max(0.001);
            let nw = ((w as f32 * f).round() as u32).max(1);
            let nh = ((h as f32 * f).round() as u32).max(1);
            resize(img, nw, nh)
        }
        Resize {
            width,
            height,
            keep_aspect,
            only_shrink,
        } => {
            let (nw, nh) = resize_dims((w, h), *width, *height, *keep_aspect, *only_shrink);
            if (nw, nh) == (w, h) {
                img.clone()
            } else {
                resize(img, nw, nh)
            }
        }
        Canvas {
            left,
            top,
            right,
            bottom,
            color,
        } => {
            let mut o = RgbaImage::from_pixel(
                w.saturating_add(*left).saturating_add(*right),
                h.saturating_add(*top).saturating_add(*bottom),
                Rgba(*color),
            );
            blend_over(&mut o, img, *left as i64, *top as i64, 1.0);
            o
        }
        Crop {
            left,
            top,
            right,
            bottom,
        } => {
            let x = (*left).min(w.saturating_sub(1));
            let y = (*top).min(h.saturating_sub(1));
            let cw = w.saturating_sub(left.saturating_add(*right)).max(1);
            let ch = h.saturating_sub(top.saturating_add(*bottom)).max(1);
            image::imageops::crop_imm(img, x, y, cw.min(w - x), ch.min(h - y)).to_image()
        }
        Rotate {
            degrees,
            expand,
            background,
        } => rotate(img, *degrees, *expand, *background),
        Flip {
            horizontal,
            vertical,
        } => {
            let mut o = img.clone();
            if *horizontal {
                image::imageops::flip_horizontal_in_place(&mut o);
            }
            if *vertical {
                image::imageops::flip_vertical_in_place(&mut o);
            }
            o
        }
        Grayscale => map_rgb(img, |r, g, b| {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            (l, l, l)
        }),
        Sepia => map_rgb(img, |r, g, b| {
            (
                0.393 * r + 0.769 * g + 0.189 * b,
                0.349 * r + 0.686 * g + 0.168 * b,
                0.272 * r + 0.534 * g + 0.131 * b,
            )
        }),
        Invert => map_rgb(img, |r, g, b| (255.0 - r, 255.0 - g, 255.0 - b)),
        Brightness { amount } => {
            let d = amount / 100.0 * 255.0;
            map_rgb(img, |r, g, b| (r + d, g + d, b + d))
        }
        Contrast { amount } => {
            let f = ((100.0 + amount) / 100.0).max(0.0);
            let f = f * f;
            map_rgb(img, |r, g, b| {
                let c = |v: f32| (v - 128.0) * f + 128.0;
                (c(r), c(g), c(b))
            })
        }
        Saturation { amount } => {
            let s = (1.0 + amount / 100.0).max(0.0);
            map_rgb(img, |r, g, b| {
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                (l + (r - l) * s, l + (g - l) * s, l + (b - l) * s)
            })
        }
        Hue { degrees } => image::imageops::huerotate(img, *degrees as i32),
        Gamma { gamma } => {
            let inv = 1.0 / gamma.max(0.01);
            let lut: Vec<f32> = (0..256)
                .map(|v| 255.0 * (v as f32 / 255.0).powf(inv))
                .collect();
            map_rgb(img, |r, g, b| {
                (lut[r as usize], lut[g as usize], lut[b as usize])
            })
        }
        Colorize { color, strength } => {
            let s = strength.clamp(0.0, 1.0);
            let [cr, cg, cb, _] = color.map(|c| c as f32);
            map_rgb(img, |r, g, b| {
                let l = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
                let t = (cr * l, cg * l, cb * l);
                (r + (t.0 - r) * s, g + (t.1 - g) * s, b + (t.2 - b) * s)
            })
        }
        Blur { radius } => blur(img, *radius),
        Pixelate { size } => pixelate(img, *size),
        Sharpen { sigma, threshold } => {
            image::imageops::unsharpen(img, sigma.max(0.1), *threshold as i32)
        }
        Outline { color, size } => outline(img, *color, *size),
        WatermarkText {
            text,
            font,
            font_size,
            color,
            background,
            padding,
            corner_radius,
            position,
            offset_x,
            offset_y,
        } => {
            let text = expand_date_placeholders(text, &jiff::ZonedDateTime::now());
            let label = render_text(
                &text,
                font,
                *font_size,
                *color,
                *background,
                *padding,
                *corner_radius,
            );
            let mut o = img.clone();
            if let Some(label) = label {
                let (x, y) = position.place((w, h), label.dimensions(), *offset_x, *offset_y);
                blend_over(&mut o, &label, x, y, 1.0);
            }
            o
        }
        WatermarkImage {
            path,
            opacity,
            scale_percent,
            position,
            offset_x,
            offset_y,
        } => {
            let mut o = img.clone();
            if let Ok(wm) = image::open(path) {
                let mut wm = wm.to_rgba8();
                if (*scale_percent - 100.0).abs() > 0.01 {
                    let f = scale_percent / 100.0;
                    let nw = ((wm.width() as f32 * f) as u32).max(1);
                    let nh = ((wm.height() as f32 * f) as u32).max(1);
                    if nw as u64 * nh as u64 > MAX_PIXELS {
                        return o;
                    }
                    wm = resize(&wm, nw, nh);
                }
                let (x, y) = position.place((w, h), wm.dimensions(), *offset_x, *offset_y);
                blend_over(&mut o, &wm, x, y, opacity.clamp(0.0, 1.0));
            }
            o
        }
        Background {
            color,
            gradient,
            color2,
            angle,
        } => {
            let mut o = fill(w, h, *color, gradient.then_some(*color2), *angle);
            blend_over(&mut o, img, 0, 0, 1.0);
            o
        }
        Beautify {
            padding,
            color,
            gradient,
            color2,
            angle,
            corner_radius,
            shadow_size,
            shadow_opacity,
        } => {
            let p = *padding;
            let mut o = fill(
                w.saturating_add(p.saturating_mul(2)),
                h.saturating_add(p.saturating_mul(2)),
                *color,
                gradient.then_some(*color2),
                *angle,
            );
            let mut inner = img.clone();
            round_corners(&mut inner, *corner_radius as f32);
            if *shadow_size > 0 && *shadow_opacity > 0.0 {
                let sh = shadow_layer(&inner, [0, 0, 0, 255], *shadow_opacity, *shadow_size);
                let s = *shadow_size as i64 * 2;
                blend_over(
                    &mut o,
                    &sh,
                    p as i64 - s,
                    p as i64 - s + *shadow_size as i64 / 3,
                    1.0,
                );
            }
            blend_over(&mut o, &inner, p as i64, p as i64, 1.0);
            o
        }
    }
}

/// Replace ShareX-style date placeholders: %y year, %mo month, %d day, %h hour,
/// %mi minute, %s second.
pub fn expand_date_placeholders(text: &str, now: &jiff::ZonedDateTime) -> String {
    text.replace("%mo", &now.strftime("%m").to_string())
        .replace("%mi", &now.strftime("%M").to_string())
        .replace("%y", &now.strftime("%Y").to_string())
        .replace("%d", &now.strftime("%d").to_string())
        .replace("%h", &now.strftime("%H").to_string())
        .replace("%s", &now.strftime("%S").to_string())
}

/// Target size for a Resize effect (0 = automatic).
pub fn resize_dims(
    src: (u32, u32),
    width: u32,
    height: u32,
    keep_aspect: bool,
    only_shrink: bool,
) -> (u32, u32) {
    let (w, h) = (src.0.max(1) as f64, src.1.max(1) as f64);
    let (tw, th) = (width as f64, height as f64);
    let (nw, nh) = match (width, height) {
        (0, 0) => (w, h),
        (_, 0) => (tw, h * tw / w),
        (0, _) => (w * th / h, th),
        _ if keep_aspect => {
            let f = (tw / w).min(th / h);
            (w * f, h * f)
        }
        _ => (tw, th),
    };
    if only_shrink && (nw > w || nh > h) {
        return src;
    }
    ((nw.round() as u32).max(1), (nh.round() as u32).max(1))
}

pub fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let filter = if w < img.width() || h < img.height() {
        image::imageops::FilterType::Lanczos3
    } else {
        image::imageops::FilterType::CatmullRom
    };
    image::imageops::resize(img, w.max(1), h.max(1), filter)
}

fn map_rgb(img: &RgbaImage, f: impl Fn(f32, f32, f32) -> (f32, f32, f32)) -> RgbaImage {
    let mut o = img.clone();
    for p in o.pixels_mut() {
        let (r, g, b) = f(p[0] as f32, p[1] as f32, p[2] as f32);
        p[0] = r.round().clamp(0.0, 255.0) as u8;
        p[1] = g.round().clamp(0.0, 255.0) as u8;
        p[2] = b.round().clamp(0.0, 255.0) as u8;
    }
    o
}

/// Alpha-composite `src` over `dst` at (x, y) with an extra opacity factor.
pub fn blend_over(dst: &mut RgbaImage, src: &RgbaImage, x: i64, y: i64, opacity: f32) {
    let (dw, dh) = (dst.width() as i64, dst.height() as i64);
    for sy in 0..src.height() as i64 {
        let ty = y + sy;
        if ty < 0 || ty >= dh {
            continue;
        }
        for sx in 0..src.width() as i64 {
            let tx = x + sx;
            if tx < 0 || tx >= dw {
                continue;
            }
            let s = src.get_pixel(sx as u32, sy as u32);
            let sa = s[3] as f32 / 255.0 * opacity;
            if sa <= 0.0 {
                continue;
            }
            let d = dst.get_pixel_mut(tx as u32, ty as u32);
            let da = d[3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            for c in 0..3 {
                let v = (s[c] as f32 * sa + d[c] as f32 * da * (1.0 - sa)) / oa;
                d[c] = v.round().clamp(0.0, 255.0) as u8;
            }
            d[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Solid or linear-gradient fill. `angle` in degrees (0 = left→right, 90 = top→bottom).
pub fn fill(w: u32, h: u32, color: Color, color2: Option<Color>, angle: f32) -> RgbaImage {
    let Some(c2) = color2 else {
        return RgbaImage::from_pixel(w, h, Rgba(color));
    };
    let (s, c) = angle.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let half = (cx * c.abs() + cy * s.abs()).max(0.5);
    RgbaImage::from_fn(w, h, |x, y| {
        let p = (x as f32 + 0.5 - cx) * c + (y as f32 + 0.5 - cy) * s;
        let t = ((p / half + 1.0) / 2.0).clamp(0.0, 1.0);
        Rgba(std::array::from_fn(|i| {
            (color[i] as f32 + (c2[i] as f32 - color[i] as f32) * t).round() as u8
        }))
    })
}

fn border(img: &RgbaImage, color: Color, size: u32, inside: bool, dashed: bool) -> RgbaImage {
    if size == 0 {
        return img.clone();
    }
    let mut o = if inside {
        img.clone()
    } else {
        let grow = size.saturating_mul(2);
        let mut o = RgbaImage::new(
            img.width().saturating_add(grow),
            img.height().saturating_add(grow),
        );
        blend_over(&mut o, img, size as i64, size as i64, 1.0);
        o
    };
    let (w, h) = o.dimensions();
    let dash = (size * 3).max(4);
    let mut paint = |x: u32, y: u32, pos: u32| {
        if !dashed || (pos / dash).is_multiple_of(2) {
            let p = o.get_pixel_mut(x, y);
            let sa = color[3] as f32 / 255.0;
            let da = p[3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            if oa > 0.0 {
                for c in 0..3 {
                    p[c] =
                        ((color[c] as f32 * sa + p[c] as f32 * da * (1.0 - sa)) / oa).round() as u8;
                }
            }
            p[3] = (oa * 255.0).round() as u8;
        }
    };
    let s = size.min(w / 2 + 1).min(h / 2 + 1);
    for y in 0..h {
        for x in 0..w {
            let top = y < s;
            let bottom = y >= h.saturating_sub(s);
            let left = x < s;
            let right = x >= w.saturating_sub(s);
            if top || bottom {
                paint(x, y, x);
            } else if left || right {
                paint(x, y, y);
            }
        }
    }
    o
}

/// Anti-aliased rounded-corner alpha mask applied in place.
pub fn round_corners(img: &mut RgbaImage, radius: f32) {
    let (w, h) = img.dimensions();
    let r = radius.min(w as f32 / 2.0).min(h as f32 / 2.0);
    if r < 0.5 {
        return;
    }
    let ri = r.ceil() as u32;
    for y in 0..h {
        let cy = if y < ri {
            r
        } else if y >= h - ri {
            h as f32 - r
        } else {
            continue;
        };
        for x in (0..ri.min(w)).chain(w.saturating_sub(ri).max(ri.min(w))..w) {
            let cx = if x < ri { r } else { w as f32 - r };
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if (x < ri) != (dx < 0.0) || (y < ri) != (dy < 0.0) {
                continue;
            }
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (r - d + 0.5).clamp(0.0, 1.0);
            let p = img.get_pixel_mut(x, y);
            p[3] = (p[3] as f32 * cov).round() as u8;
        }
    }
}

/// Separable 3-pass box blur on a single f32 channel buffer.
fn box_blur_channel(buf: &mut [f32], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0f32; buf.len()];
    for _ in 0..3 {
        // horizontal
        for y in 0..h {
            let row = &buf[y * w..(y + 1) * w];
            let out = &mut tmp[y * w..(y + 1) * w];
            let mut acc = 0f32;
            let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize];
            for i in -(radius as isize)..=radius as isize {
                acc += at(i);
            }
            let n = (2 * radius + 1) as f32;
            for x in 0..w as isize {
                out[x as usize] = acc / n;
                acc += at(x + radius as isize + 1) - at(x - radius as isize);
            }
        }
        // vertical
        for x in 0..w {
            let at = |i: isize| tmp[i.clamp(0, h as isize - 1) as usize * w + x];
            let mut acc = 0f32;
            for i in -(radius as isize)..=radius as isize {
                acc += at(i);
            }
            let n = (2 * radius + 1) as f32;
            for y in 0..h as isize {
                buf[y as usize * w + x] = acc / n;
                acc += at(y + radius as isize + 1) - at(y - radius as isize);
            }
        }
    }
}

/// Gaussian-like blur (premultiplied, so transparent edges don't darken).
pub fn blur(img: &RgbaImage, radius: f32) -> RgbaImage {
    let r = (radius / 2.0).round() as usize;
    if r == 0 {
        return img.clone();
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut ch: Vec<Vec<f32>> = (0..4).map(|_| vec![0f32; w * h]).collect();
    for (i, p) in img.pixels().enumerate() {
        let a = p[3] as f32 / 255.0;
        ch[0][i] = p[0] as f32 * a;
        ch[1][i] = p[1] as f32 * a;
        ch[2][i] = p[2] as f32 * a;
        ch[3][i] = p[3] as f32;
    }
    for c in ch.iter_mut() {
        box_blur_channel(c, w, h, r);
    }
    let mut o = RgbaImage::new(img.width(), img.height());
    for (i, p) in o.pixels_mut().enumerate() {
        let a = ch[3][i];
        let af = a / 255.0;
        if af > 0.0 {
            for c in 0..3 {
                p[c] = (ch[c][i] / af).round().clamp(0.0, 255.0) as u8;
            }
        }
        p[3] = a.round().clamp(0.0, 255.0) as u8;
    }
    o
}

/// Soft shadow of `img`'s alpha shape, `2*size` padded on every side.
fn shadow_layer(img: &RgbaImage, color: Color, opacity: f32, size: u32) -> RgbaImage {
    let pad = size.saturating_mul(2);
    let (w, h) = (
        img.width().saturating_add(pad.saturating_mul(2)),
        img.height().saturating_add(pad.saturating_mul(2)),
    );
    let mut a = vec![0f32; w as usize * h as usize];
    for (x, y, p) in img.enumerate_pixels() {
        a[(y + pad) as usize * w as usize + (x + pad) as usize] = p[3] as f32;
    }
    box_blur_channel(&mut a, w as usize, h as usize, (size as usize / 2).max(1));
    let alpha = color[3] as f32 / 255.0 * opacity.clamp(0.0, 1.0);
    RgbaImage::from_fn(w, h, |x, y| {
        let v = a[y as usize * w as usize + x as usize] * alpha;
        Rgba([
            color[0],
            color[1],
            color[2],
            v.round().clamp(0.0, 255.0) as u8,
        ])
    })
}

fn shadow(img: &RgbaImage, color: Color, opacity: f32, size: u32, ox: i32, oy: i32) -> RgbaImage {
    let sh = shadow_layer(img, color, opacity, size);
    let pad = size as i64 * 2;
    let (w, h) = (img.width() as i64, img.height() as i64);
    // bounds of image [0,w) and shadow [ox-pad, ox+w+pad)
    let min_x = 0.min(ox as i64 - pad);
    let min_y = 0.min(oy as i64 - pad);
    let max_x = w.max(ox as i64 + w + pad);
    let max_y = h.max(oy as i64 + h + pad);
    let mut o = RgbaImage::new((max_x - min_x) as u32, (max_y - min_y) as u32);
    blend_over(
        &mut o,
        &sh,
        ox as i64 - pad - min_x,
        oy as i64 - pad - min_y,
        1.0,
    );
    blend_over(&mut o, img, -min_x, -min_y, 1.0);
    o
}

fn torn_edge(img: &RgbaImage, depth: u32, range: u32, sides: [bool; 4]) -> RgbaImage {
    use rand::{Rng, SeedableRng};
    let (w, h) = img.dimensions();
    let mut o = img.clone();
    if depth == 0 {
        return o;
    }
    let mut rng = rand::rngs::StdRng::seed_from_u64(0x5eed_u64 ^ (w as u64) << 20 ^ h as u64);
    let range = range.max(2);
    // jagged profile: depth at sample points every `range` px, linearly interpolated
    let mut profile = |len: u32| -> Vec<f32> {
        let n = len / range + 2;
        let pts: Vec<f32> = (0..n).map(|_| rng.gen_range(0..=depth) as f32).collect();
        (0..len)
            .map(|i| {
                let k = (i / range) as usize;
                let t = (i % range) as f32 / range as f32;
                pts[k] + (pts[k + 1] - pts[k]) * t
            })
            .collect()
    };
    let [top, right, bottom, left] = sides;
    let clear = |o: &mut RgbaImage, x: u32, y: u32| o.get_pixel_mut(x, y)[3] = 0;
    if top {
        let p = profile(w);
        for x in 0..w {
            for y in 0..(p[x as usize] as u32).min(h) {
                clear(&mut o, x, y);
            }
        }
    }
    if bottom {
        let p = profile(w);
        for x in 0..w {
            for y in h.saturating_sub(p[x as usize] as u32)..h {
                clear(&mut o, x, y);
            }
        }
    }
    if left {
        let p = profile(h);
        for y in 0..h {
            for x in 0..(p[y as usize] as u32).min(w) {
                clear(&mut o, x, y);
            }
        }
    }
    if right {
        let p = profile(h);
        for y in 0..h {
            for x in w.saturating_sub(p[y as usize] as u32)..w {
                clear(&mut o, x, y);
            }
        }
    }
    o
}

fn reflection(img: &RgbaImage, percentage: u32, start: f32, end: f32, offset: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let rh = ((h as u64 * percentage.min(100) as u64) / 100) as u32;
    if rh == 0 {
        return img.clone();
    }
    let mut o = RgbaImage::new(w, h.saturating_add(offset).saturating_add(rh));
    blend_over(&mut o, img, 0, 0, 1.0);
    for y in 0..rh {
        let t = y as f32 / rh as f32;
        let a = (start + (end - start) * t).clamp(0.0, 1.0);
        for x in 0..w {
            let mut p = *img.get_pixel(x, h - 1 - y);
            p[3] = (p[3] as f32 * a).round() as u8;
            o.put_pixel(x, h + offset + y, p);
        }
    }
    o
}

fn rotate(img: &RgbaImage, degrees: f32, expand: bool, bg: Color) -> RgbaImage {
    let d = degrees.rem_euclid(360.0);
    if expand {
        if (d - 90.0).abs() < 1e-3 {
            return image::imageops::rotate90(img);
        } else if (d - 180.0).abs() < 1e-3 {
            return image::imageops::rotate180(img);
        } else if (d - 270.0).abs() < 1e-3 {
            return image::imageops::rotate270(img);
        }
    }
    if d.abs() < 1e-3 {
        return img.clone();
    }
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (s, c) = d.to_radians().sin_cos();
    let (nw, nh) = if expand {
        (
            (w * c.abs() + h * s.abs()).ceil(),
            (w * s.abs() + h * c.abs()).ceil(),
        )
    } else {
        (w, h)
    };
    let (cx, cy, ncx, ncy) = (w / 2.0, h / 2.0, nw / 2.0, nh / 2.0);
    let mut o = RgbaImage::from_pixel(nw as u32, nh as u32, Rgba(bg));
    let sample = |x: f32, y: f32| -> Option<[f32; 4]> {
        // bilinear, premultiplied
        let x0 = x.floor();
        let y0 = y.floor();
        let (fx, fy) = (x - x0, y - y0);
        let mut acc = [0f32; 4];
        let mut any = false;
        for (dx, dy, wt) in [
            (0, 0, (1.0 - fx) * (1.0 - fy)),
            (1, 0, fx * (1.0 - fy)),
            (0, 1, (1.0 - fx) * fy),
            (1, 1, fx * fy),
        ] {
            let px = x0 as i64 + dx;
            let py = y0 as i64 + dy;
            if px < 0 || py < 0 || px >= w as i64 || py >= h as i64 {
                continue;
            }
            any = true;
            let p = img.get_pixel(px as u32, py as u32);
            let a = p[3] as f32 / 255.0;
            for c in 0..3 {
                acc[c] += p[c] as f32 * a * wt;
            }
            acc[3] += a * wt;
        }
        any.then_some(acc)
    };
    for (x, y, p) in o.enumerate_pixels_mut() {
        let dx = x as f32 + 0.5 - ncx;
        let dy = y as f32 + 0.5 - ncy;
        // inverse rotation
        let sx = dx * c + dy * s + cx - 0.5;
        let sy = -dx * s + dy * c + cy - 0.5;
        if let Some(acc) = sample(sx, sy) {
            let sa = acc[3];
            let da = bg[3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            if oa > 0.0 {
                for c in 0..3 {
                    p[c] = ((acc[c] + bg[c] as f32 * da * (1.0 - sa)) / oa)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            p[3] = (oa * 255.0).round() as u8;
        }
    }
    o
}

fn pixelate(img: &RgbaImage, size: u32) -> RgbaImage {
    if size <= 1 {
        return img.clone();
    }
    let (w, h) = img.dimensions();
    let mut o = img.clone();
    for by in (0..h).step_by(size as usize) {
        for bx in (0..w).step_by(size as usize) {
            let (ex, ey) = ((bx + size).min(w), (by + size).min(h));
            let mut acc = [0u64; 4];
            let mut n = 0u64;
            for y in by..ey {
                for x in bx..ex {
                    let p = img.get_pixel(x, y);
                    let a = p[3] as u64;
                    for c in 0..3 {
                        acc[c] += p[c] as u64 * a;
                    }
                    acc[3] += a;
                    n += 1;
                }
            }
            let a = acc[3];
            let px = match (
                acc[0].checked_div(a),
                acc[1].checked_div(a),
                acc[2].checked_div(a),
            ) {
                (Some(r), Some(g), Some(b)) => Rgba([r as u8, g as u8, b as u8, (a / n) as u8]),
                _ => Rgba([0, 0, 0, 0]),
            };
            for y in by..ey {
                for x in bx..ex {
                    o.put_pixel(x, y, px);
                }
            }
        }
    }
    o
}

/// Max over the window `[i - r, i + r]` for every `i` (values outside count as 0), in
/// O(len) independent of `r` (van Herk / Gil-Werman).
fn running_max(line: &[u8], r: usize, out: &mut [u8]) {
    let n = line.len();
    let k = 2 * r + 1;
    let len = (n + 2 * r).div_ceil(k) * k;
    let mut fwd = vec![0u8; len];
    fwd[r..r + n].copy_from_slice(line);
    let mut bwd = fwd.clone();
    for i in 1..len {
        if i % k != 0 {
            fwd[i] = fwd[i].max(fwd[i - 1]);
        }
    }
    for i in (0..len - 1).rev() {
        if (i + 1) % k != 0 {
            bwd[i] = bwd[i].max(bwd[i + 1]);
        }
    }
    for (i, o) in out.iter_mut().enumerate().take(n) {
        *o = bwd[i].max(fwd[i + 2 * r]);
    }
}

/// Square dilation with radius `r`: running max along rows, then columns.
fn dilate(a: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let mut tmp = vec![0u8; a.len()];
    for (src, dst) in a.chunks_exact(w).zip(tmp.chunks_exact_mut(w)) {
        running_max(src, r, dst);
    }
    let mut out = vec![0u8; a.len()];
    let (mut col, mut res) = (vec![0u8; h], vec![0u8; h]);
    for x in 0..w {
        for (y, c) in col.iter_mut().enumerate() {
            *c = tmp[y * w + x];
        }
        running_max(&col, r, &mut res);
        for (y, v) in res.iter().enumerate() {
            out[y * w + x] = *v;
        }
    }
    out
}

fn outline(img: &RgbaImage, color: Color, size: u32) -> RgbaImage {
    if size == 0 {
        return img.clone();
    }
    let grow = size.saturating_mul(2);
    let (w, h) = (
        img.width().saturating_add(grow),
        img.height().saturating_add(grow),
    );
    let mut a = vec![0u8; w as usize * h as usize];
    for (x, y, p) in img.enumerate_pixels() {
        a[(y + size) as usize * w as usize + (x + size) as usize] = p[3];
    }
    let d = dilate(&a, w as usize, h as usize, size as usize);
    let mut o = RgbaImage::from_fn(w, h, |x, y| {
        let v = d[y as usize * w as usize + x as usize] as u32 * color[3] as u32 / 255;
        Rgba([color[0], color[1], color[2], v as u8])
    });
    blend_over(&mut o, img, size as i64, size as i64, 1.0);
    o
}

// ───────────────────────────── cairo / pango helpers ─────────────────────────────

/// Largest side length cairo image surfaces support.
pub const MAX_SURFACE_SIDE: u32 = 32767;

/// Convert to a premultiplied ARGB32 cairo surface. Panics when cairo cannot create it
/// (sides above [`MAX_SURFACE_SIDE`]); prefer [`try_to_surface`] / [`to_surface_fitted`].
pub fn to_surface(img: &RgbaImage) -> cairo::ImageSurface {
    try_to_surface(img).expect("cairo surface")
}

/// Convert to a premultiplied ARGB32 cairo surface, `None` when cairo cannot create one of
/// this size.
pub fn try_to_surface(img: &RgbaImage) -> Option<cairo::ImageSurface> {
    let (w, h) = img.dimensions();
    if w > MAX_SURFACE_SIDE || h > MAX_SURFACE_SIDE {
        return None;
    }
    let mut s = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = s.stride() as usize;
    {
        let mut data = s.data().ok()?;
        for (x, y, p) in img.enumerate_pixels() {
            let a = p[3] as u32;
            let pm = |c: u8| (c as u32 * a + 127) / 255;
            let v = (a << 24) | (pm(p[0]) << 16) | (pm(p[1]) << 8) | pm(p[2]);
            let i = y as usize * stride + x as usize * 4;
            data[i..i + 4].copy_from_slice(&v.to_ne_bytes());
        }
    }
    Some(s)
}

/// Surface for displaying `img`, downscaled when a side exceeds [`MAX_SURFACE_SIDE`].
/// Returns the surface and its scale relative to the image (1.0 when not downscaled).
pub fn to_surface_fitted(img: &RgbaImage) -> Option<(cairo::ImageSurface, f64)> {
    match fit_for_surface(img) {
        None => try_to_surface(img).map(|s| (s, 1.0)),
        Some(small) => {
            try_to_surface(&small).map(|s| (s, small.width() as f64 / img.width() as f64))
        }
    }
}

/// Downscaled copy of `img` when a side exceeds [`MAX_SURFACE_SIDE`], `None` when it fits.
/// Thread-safe, so callers can do the slow part off the main thread.
pub fn fit_for_surface(img: &RgbaImage) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if longest <= MAX_SURFACE_SIDE {
        return None;
    }
    let f = MAX_SURFACE_SIDE as f64 / longest as f64;
    let (nw, nh) = (
        ((w as f64 * f) as u32).clamp(1, MAX_SURFACE_SIDE),
        ((h as f64 * f) as u32).clamp(1, MAX_SURFACE_SIDE),
    );
    Some(image::imageops::resize(
        img,
        nw,
        nh,
        image::imageops::FilterType::Triangle,
    ))
}

/// Convert a premultiplied ARGB32 cairo surface back to straight RGBA.
pub fn from_surface(s: &mut cairo::ImageSurface) -> RgbaImage {
    s.flush();
    let (w, h, stride) = (s.width() as u32, s.height() as u32, s.stride() as usize);
    let data = s.data().expect("surface data");
    RgbaImage::from_fn(w, h, |x, y| {
        let i = y as usize * stride + x as usize * 4;
        let v = u32::from_ne_bytes(data[i..i + 4].try_into().unwrap());
        let a = v >> 24;
        let un = |c: u32| {
            (c * 255 + a / 2)
                .checked_div(a)
                .map_or(0, |v| v.min(255) as u8)
        };
        Rgba([
            un((v >> 16) & 255),
            un((v >> 8) & 255),
            un(v & 255),
            a as u8,
        ])
    })
}

/// GDK texture for displaying an image.
pub fn to_texture(img: &RgbaImage) -> gtk::gdk::Texture {
    let bytes = gtk::glib::Bytes::from(img.as_raw().as_slice());
    gtk::gdk::MemoryTexture::new(
        img.width() as i32,
        img.height() as i32,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        img.width() as usize * 4,
    )
    .into()
}

/// Render a text label (with optional rounded background) to an image.
/// Works without a display (pango + cairo image surfaces).
pub fn render_text(
    text: &str,
    font: &str,
    size: f32,
    color: Color,
    background: Color,
    padding: u32,
    radius: u32,
) -> Option<RgbaImage> {
    if text.is_empty() {
        return None;
    }
    let fontmap = pangocairo::FontMap::new();
    let ctx = gtk::pango::prelude::FontMapExt::create_context(&fontmap);
    let layout = gtk::pango::Layout::new(&ctx);
    let mut desc =
        gtk::pango::FontDescription::from_string(if font.is_empty() { "Sans" } else { font });
    desc.set_absolute_size(size.max(1.0) as f64 * gtk::pango::SCALE as f64);
    layout.set_font_description(Some(&desc));
    layout.set_text(text);
    let (_, logical) = layout.pixel_extents();
    let (tw, th) = (
        logical.width().max(1) as u32,
        logical.height().max(1) as u32,
    );
    let (w, h) = (tw + 2 * padding, th + 2 * padding);
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let c = |v: u8| v as f64 / 255.0;
        if background[3] > 0 {
            cr.set_source_rgba(
                c(background[0]),
                c(background[1]),
                c(background[2]),
                c(background[3]),
            );
            rounded_rect(&cr, 0.0, 0.0, w as f64, h as f64, radius as f64);
            let _ = cr.fill();
        }
        cr.set_source_rgba(c(color[0]), c(color[1]), c(color[2]), c(color[3]));
        cr.move_to(
            padding as f64 - logical.x() as f64,
            padding as f64 - logical.y() as f64,
        );
        pangocairo::functions::update_layout(&cr, &layout);
        pangocairo::functions::show_layout(&cr, &layout);
    }
    Some(from_surface(&mut surface))
}

pub fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

// ───────────────────────────── presets ─────────────────────────────

pub fn presets_path() -> std::path::PathBuf {
    crate::config::config_file("effects.json")
}

pub fn load_presets() -> Vec<EffectsPreset> {
    let mut presets: Vec<EffectsPreset> = std::fs::read_to_string(presets_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    for p in &mut presets {
        p.sanitize();
    }
    presets
}

pub fn save_presets(presets: &[EffectsPreset]) -> anyhow::Result<()> {
    let p = presets_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(p, serde_json::to_string_pretty(presets)?)?;
    Ok(())
}

#[allow(unused_imports)]
pub use ui::open_effects_window;

mod ui {
    use super::*;
    use adw::prelude::*;
    use gtk::{gdk, glib};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Ui {
        img: Arc<RgbaImage>,
        preset: RefCell<EffectsPreset>,
        selected: Cell<Option<usize>>,
        /// Bumped for every preview request; running renders stop once it moves on.
        generation: Arc<AtomicU64>,
        pending: RefCell<Option<glib::SourceId>>,
        list: gtk::ListBox,
        props: gtk::Box,
        picture: gtk::Picture,
        status: gtk::Label,
        presets: RefCell<Vec<EffectsPreset>>,
        preset_model: gtk::StringList,
        preset_drop: gtk::DropDown,
        name_entry: gtk::Entry,
        apply_btn: gtk::Button,
        window: glib::WeakRef<adw::ApplicationWindow>,
    }

    /// Open the effects editor. `on_done` receives the processed image and the edited preset,
    /// or `None` when cancelled / closed.
    pub fn open_effects_window(
        app: &impl IsA<gtk::Application>,
        img: RgbaImage,
        preset: EffectsPreset,
        on_done: impl Fn(Option<(RgbaImage, EffectsPreset)>) + 'static,
    ) {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Image effects")
            .default_width(1200)
            .default_height(760)
            .build();

        let preset_model = gtk::StringList::new(&[]);
        let preset_drop = gtk::DropDown::builder()
            .model(&preset_model)
            .tooltip_text("Load preset")
            .build();
        let name_entry = gtk::Entry::builder()
            .placeholder_text("Preset name")
            .width_chars(14)
            .build();
        name_entry.set_text(&preset.name);
        let apply_btn = gtk::Button::builder()
            .label("Apply")
            .css_classes(["suggested-action"])
            .build();

        let ui = Rc::new(Ui {
            img: Arc::new(img),
            preset: RefCell::new(preset),
            selected: Cell::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            pending: RefCell::new(None),
            list: gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::Single)
                .css_classes(["navigation-sidebar"])
                .build(),
            props: gtk::Box::new(gtk::Orientation::Vertical, 8),
            picture: gtk::Picture::builder()
                .can_shrink(true)
                .hexpand(true)
                .vexpand(true)
                .build(),
            status: gtk::Label::builder()
                .css_classes(["dim-label", "caption"])
                .xalign(0.0)
                .build(),
            presets: RefCell::new(load_presets()),
            preset_model,
            preset_drop,
            name_entry,
            apply_btn: apply_btn.clone(),
            window: window.downgrade(),
        });

        let done = Rc::new(Cell::new(false));
        let on_done: Rc<dyn Fn(Option<(RgbaImage, EffectsPreset)>)> = Rc::new(on_done);

        // header
        let header = adw::HeaderBar::new();
        // Cancel and Apply close the dialog; a separate close button would be a third way out.
        header.set_show_end_title_buttons(false);
        let cancel = gtk::Button::with_label("Cancel");
        header.pack_start(&cancel);
        header.pack_end(&apply_btn);
        let save_btn = gtk::Button::builder()
            .icon_name("document-save-symbolic")
            .tooltip_text("Save preset")
            .build();
        let del_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete preset")
            .build();
        let preset_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        preset_box.add_css_class("linked");
        preset_box.append(&ui.preset_drop);
        preset_box.append(&ui.name_entry);
        preset_box.append(&save_btn);
        preset_box.append(&del_btn);
        header.set_title_widget(Some(&preset_box));

        // left: effect list + buttons
        let add_btn = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add effect")
            .build();
        let add_list = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .build();
        for e in Effect::all_defaults() {
            add_list.append(&gtk::Label::builder().label(e.name()).xalign(0.0).build());
        }
        let add_scroll = gtk::ScrolledWindow::builder()
            .child(&add_list)
            .min_content_height(420)
            .propagate_natural_width(true)
            .build();
        let add_pop = gtk::Popover::builder().child(&add_scroll).build();
        add_btn.set_popover(Some(&add_pop));
        let rm_btn = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text("Remove")
            .build();
        let up_btn = gtk::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Move up")
            .build();
        let down_btn = gtk::Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("Move down")
            .build();
        let dup_btn = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Duplicate")
            .build();
        let btns = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for b in [
            add_btn.upcast_ref::<gtk::Widget>(),
            rm_btn.upcast_ref(),
            up_btn.upcast_ref(),
            down_btn.upcast_ref(),
            dup_btn.upcast_ref(),
        ] {
            btns.append(b);
        }
        let left = gtk::Box::new(gtk::Orientation::Vertical, 6);
        left.set_margin_start(6);
        left.set_margin_top(6);
        left.set_margin_bottom(6);
        left.append(
            &gtk::ScrolledWindow::builder()
                .child(&ui.list)
                .vexpand(true)
                .min_content_width(200)
                .build(),
        );
        left.append(&btns);

        // centre: preview
        let center = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let frame = gtk::Frame::builder()
            .child(&ui.picture)
            .hexpand(true)
            .vexpand(true)
            .build();
        center.append(&frame);
        center.append(&ui.status);
        center.set_margin_top(6);
        center.set_margin_bottom(6);

        // right: properties
        ui.props.set_margin_start(10);
        ui.props.set_margin_end(10);
        ui.props.set_margin_top(10);
        let right = gtk::ScrolledWindow::builder()
            .child(&ui.props)
            .min_content_width(290)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(false)
            .build();
        // min-content-width alone does not stop the preview from squeezing this column.
        right.set_size_request(290, -1);
        left.set_hexpand(false);

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        body.append(&left);
        body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        body.append(&center);
        body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        body.append(&right);

        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&body));
        window.set_content(Some(&tv));

        // signals
        add_list.connect_row_activated(glib::clone!(
            #[weak]
            ui,
            #[weak]
            add_pop,
            move |_, row| {
                let e = Effect::all_defaults().swap_remove(row.index() as usize);
                let idx = {
                    let mut p = ui.preset.borrow_mut();
                    let at = ui
                        .selected
                        .get()
                        .map(|i| i + 1)
                        .unwrap_or(p.effects.len())
                        .min(p.effects.len());
                    p.effects.insert(at, EffectItem::new(e));
                    at
                };
                add_pop.popdown();
                ui.selected.set(Some(idx));
                rebuild_list(&ui);
                schedule_preview(&ui);
            }
        ));
        rm_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| {
                if let Some(i) = ui.selected.get() {
                    let n = {
                        let mut p = ui.preset.borrow_mut();
                        if i < p.effects.len() {
                            p.effects.remove(i);
                        }
                        p.effects.len()
                    };
                    ui.selected
                        .set(if n == 0 { None } else { Some(i.min(n - 1)) });
                    rebuild_list(&ui);
                    schedule_preview(&ui);
                }
            }
        ));
        let mover = |delta: isize| {
            move |ui: &Rc<Ui>| {
                if let Some(i) = ui.selected.get() {
                    let j = i as isize + delta;
                    let mut p = ui.preset.borrow_mut();
                    if j < 0 || j as usize >= p.effects.len() {
                        return;
                    }
                    p.effects.swap(i, j as usize);
                    drop(p);
                    ui.selected.set(Some(j as usize));
                    rebuild_list(ui);
                    schedule_preview(ui);
                }
            }
        };
        let up = mover(-1);
        up_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| up(&ui)
        ));
        let down = mover(1);
        down_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| down(&ui)
        ));
        dup_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| {
                if let Some(i) = ui.selected.get() {
                    let mut p = ui.preset.borrow_mut();
                    let e = p.effects[i].clone();
                    p.effects.insert(i + 1, e);
                    drop(p);
                    ui.selected.set(Some(i + 1));
                    rebuild_list(&ui);
                    schedule_preview(&ui);
                }
            }
        ));
        ui.list.connect_row_selected(glib::clone!(
            #[weak]
            ui,
            move |_, row| {
                let idx = row.map(|r| r.index() as usize);
                if idx != ui.selected.get() || ui.props.first_child().is_none() {
                    ui.selected.set(idx);
                    rebuild_props(&ui);
                }
            }
        ));

        // presets
        refresh_preset_model(&ui);
        ui.preset_drop.connect_selected_notify(glib::clone!(
            #[weak]
            ui,
            move |d| {
                let i = d.selected() as usize;
                let p = ui.presets.borrow().get(i).cloned();
                if let Some(p) = p {
                    if *ui.preset.borrow() == p {
                        return;
                    }
                    ui.name_entry.set_text(&p.name);
                    *ui.preset.borrow_mut() = p;
                    ui.selected.set(None);
                    rebuild_list(&ui);
                    schedule_preview(&ui);
                }
            }
        ));
        save_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| {
                let name = ui.name_entry.text().trim().to_string();
                if name.is_empty() {
                    ui.status.set_text("Enter a preset name first");
                    return;
                }
                ui.preset.borrow_mut().name = name.clone();
                let cur = ui.preset.borrow().clone();
                {
                    let mut ps = ui.presets.borrow_mut();
                    match ps.iter_mut().find(|p| p.name == name) {
                        Some(p) => *p = cur,
                        None => ps.push(cur),
                    }
                }
                match save_presets(&ui.presets.borrow()) {
                    Ok(()) => ui.status.set_text(&format!("Preset “{name}” saved")),
                    Err(e) => ui.status.set_text(&format!("Saving presets failed: {e}")),
                }
                refresh_preset_model(&ui);
            }
        ));
        del_btn.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| {
                let name = ui.name_entry.text().to_string();
                ui.presets.borrow_mut().retain(|p| p.name != name);
                let _ = save_presets(&ui.presets.borrow());
                refresh_preset_model(&ui);
                ui.status.set_text(&format!("Preset “{name}” deleted"));
            }
        ));

        // finish: cancel right away, apply on a worker thread (full-size images are slow)
        let finish = {
            let ui = Rc::downgrade(&ui);
            let done = done.clone();
            let on_done = on_done.clone();
            move |ok: bool| {
                if done.get() {
                    return;
                }
                let Some(ui) = ui.upgrade() else { return };
                if !ok {
                    done.set(true);
                    on_done(None);
                    if let Some(w) = ui.window.upgrade() {
                        w.close();
                    }
                    return;
                }
                if !ui.apply_btn.is_sensitive() {
                    return; // already applying
                }
                let mut p = ui.preset.borrow().clone();
                let name = ui.name_entry.text().trim().to_string();
                if !name.is_empty() {
                    p.name = name;
                }
                ui.apply_btn.set_sensitive(false);
                ui.status.set_text("Applying…");
                let (tx, rx) = async_channel::bounded(1);
                let img = ui.img.clone();
                std::thread::spawn(move || {
                    let res = try_apply(&img, &p).map(|out| (out, p));
                    let _ = tx.send_blocking(res);
                });
                let w = Rc::downgrade(&ui);
                let done = done.clone();
                let on_done = on_done.clone();
                glib::spawn_future_local(async move {
                    let Ok(res) = rx.recv().await else { return };
                    // closed / cancelled meanwhile
                    if done.get() {
                        return;
                    }
                    let ui = w.upgrade();
                    match res {
                        Ok(out) => {
                            done.set(true);
                            on_done(Some(out));
                            if let Some(win) = ui.and_then(|ui| ui.window.upgrade()) {
                                win.close();
                            }
                        }
                        Err(e) => {
                            if let Some(ui) = ui {
                                ui.apply_btn.set_sensitive(true);
                                ui.status.set_text(&e.to_string());
                            }
                        }
                    }
                });
            }
        };
        let f1 = finish.clone();
        apply_btn.connect_clicked(move |_| f1(true));
        let f2 = finish.clone();
        cancel.connect_clicked(move |_| f2(false));
        let f3 = finish.clone();
        window.connect_close_request(move |_| {
            f3(false);
            glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                finish(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);

        if !ui.preset.borrow().effects.is_empty() {
            ui.selected.set(Some(0));
        }
        rebuild_list(&ui);
        schedule_preview(&ui);
        // keep the state alive as long as the window exists (the state only holds a weak
        // reference to the window, so this is not a cycle)
        window.connect_destroy(move |_| {
            ui.generation.fetch_add(1, Ordering::Relaxed);
            let _ = &ui;
        });
        window.present();
    }

    fn refresh_preset_model(ui: &Rc<Ui>) {
        let names: Vec<String> = ui.presets.borrow().iter().map(|p| p.name.clone()).collect();
        let cur = ui.name_entry.text().to_string();
        let n = ui.preset_model.n_items();
        let strs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        ui.preset_model.splice(0, n, &strs);
        ui.preset_drop.set_sensitive(!names.is_empty());
        if let Some(i) = names.iter().position(|n| *n == cur) {
            ui.preset_drop.set_selected(i as u32);
        } else {
            ui.preset_drop.set_selected(gtk::INVALID_LIST_POSITION);
        }
    }

    fn rebuild_list(ui: &Rc<Ui>) {
        ui.list.remove_all();
        let effects = ui.preset.borrow().effects.clone();
        for (i, item) in effects.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let check = gtk::CheckButton::builder()
                .active(item.enabled)
                .tooltip_text("Enabled")
                .build();
            check.connect_toggled(glib::clone!(
                #[weak]
                ui,
                move |c| {
                    if let Some(e) = ui.preset.borrow_mut().effects.get_mut(i) {
                        e.enabled = c.is_active();
                    }
                    schedule_preview(&ui);
                }
            ));
            row.append(&check);
            row.append(
                &gtk::Label::builder()
                    .label(item.effect.name())
                    .xalign(0.0)
                    .hexpand(true)
                    .build(),
            );
            ui.list.append(&row);
        }
        if effects.is_empty() {
            ui.list.set_placeholder(Some(
                &gtk::Label::builder()
                    .label("No effects yet.\nAdd one with +.")
                    .css_classes(["dim-label"])
                    .justify(gtk::Justification::Center)
                    .margin_top(20)
                    .build(),
            ));
        }
        match ui
            .selected
            .get()
            .and_then(|i| ui.list.row_at_index(i as i32))
        {
            Some(r) => ui.list.select_row(Some(&r)),
            None => {
                ui.selected.set(None);
                rebuild_props(ui);
            }
        }
        rebuild_props(ui);
    }

    fn pretty(key: &str) -> String {
        let s = key.replace('_', " ");
        let mut c = s.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    }

    /// (min, max, step, digits) for a numeric field; the range matches what
    /// [`Effect::sanitized`] accepts.
    fn hint(key: &str, float: bool) -> (f64, f64, f64, u32) {
        let (min, max) = field_range(key, float);
        let (step, digits) = match key {
            "opacity" | "opacity_start" | "opacity_end" | "shadow_opacity" | "strength" => {
                (0.05, 2)
            }
            "gamma" => (0.05, 2),
            "sigma" => (0.1, 1),
            "radius" if float => (0.5, 1),
            _ => (1.0, 0),
        };
        (min, max, step, digits)
    }

    fn rebuild_props(ui: &Rc<Ui>) {
        while let Some(c) = ui.props.first_child() {
            ui.props.remove(&c);
        }
        let Some(idx) = ui.selected.get() else {
            ui.props.append(
                &gtk::Label::builder()
                    .label("Select an effect to edit its properties.")
                    .css_classes(["dim-label"])
                    .xalign(0.0)
                    .wrap(true)
                    .build(),
            );
            return;
        };
        let Some(item) = ui.preset.borrow().effects.get(idx).cloned() else {
            return;
        };
        ui.props.append(
            &gtk::Label::builder()
                .label(item.effect.name())
                .css_classes(["title-3"])
                .xalign(0.0)
                .build(),
        );
        let serde_json::Value::Object(map) = serde_json::to_value(&item.effect).unwrap_or_default()
        else {
            return;
        };
        if map.len() <= 1 {
            ui.props.append(
                &gtk::Label::builder()
                    .label("This effect has no settings.")
                    .css_classes(["dim-label"])
                    .xalign(0.0)
                    .build(),
            );
        }
        let map = Rc::new(RefCell::new(map));
        // commit the edited JSON back into the preset
        let commit = Rc::new(glib::clone!(
            #[weak]
            ui,
            #[strong]
            map,
            move || {
                let v = serde_json::Value::Object(map.borrow().clone());
                if let Ok(e) = serde_json::from_value::<Effect>(v) {
                    if let Some(it) = ui.preset.borrow_mut().effects.get_mut(idx) {
                        it.effect = e;
                    }
                    schedule_preview(&ui);
                }
            }
        ));
        let grid = gtk::Grid::builder()
            .row_spacing(6)
            .column_spacing(10)
            .build();
        let keys: Vec<String> = map
            .borrow()
            .keys()
            .filter(|k| *k != "type")
            .cloned()
            .collect();
        for (row, key) in keys.iter().enumerate() {
            let val = map.borrow()[key].clone();
            let label = gtk::Label::builder().label(pretty(key)).xalign(0.0).build();
            let set = {
                let map = map.clone();
                let commit = commit.clone();
                let key = key.clone();
                move |v: serde_json::Value| {
                    map.borrow_mut().insert(key.clone(), v);
                    commit();
                }
            };
            let widget: gtk::Widget = match &val {
                serde_json::Value::Bool(b) => {
                    let s = gtk::Switch::builder()
                        .active(*b)
                        .halign(gtk::Align::Start)
                        .build();
                    s.connect_active_notify(move |s| set(s.is_active().into()));
                    s.upcast()
                }
                serde_json::Value::Number(n) => {
                    let float = n.is_f64();
                    let (min, max, step, digits) = hint(key, float);
                    let sb = gtk::SpinButton::with_range(min, max, step);
                    sb.set_digits(if float {
                        digits.max(if step < 1.0 { 2 } else { 0 })
                    } else {
                        0
                    });
                    sb.set_value(n.as_f64().unwrap_or(0.0));
                    sb.connect_value_changed(move |sb| {
                        let v = sb.value();
                        set(if float {
                            serde_json::json!(v)
                        } else if v < 0.0 {
                            serde_json::json!(v.round() as i64)
                        } else {
                            serde_json::json!(v.round() as u64)
                        });
                    });
                    sb.upcast()
                }
                serde_json::Value::Array(a) if a.len() == 4 => {
                    let c: Vec<f32> = a
                        .iter()
                        .map(|v| v.as_u64().unwrap_or(0) as f32 / 255.0)
                        .collect();
                    let btn = gtk::ColorDialogButton::new(Some(
                        gtk::ColorDialog::builder().with_alpha(true).build(),
                    ));
                    btn.set_rgba(&gdk::RGBA::new(c[0], c[1], c[2], c[3]));
                    btn.set_halign(gtk::Align::Start);
                    btn.connect_rgba_notify(move |b| {
                        let c = b.rgba();
                        let q = |f: f32| (f * 255.0).round().clamp(0.0, 255.0) as u64;
                        set(serde_json::json!([
                            q(c.red()),
                            q(c.green()),
                            q(c.blue()),
                            q(c.alpha())
                        ]));
                    });
                    btn.upcast()
                }
                serde_json::Value::String(s) if key == "position" => {
                    let names: Vec<&str> = Anchor::ALL.iter().map(|a| a.name()).collect();
                    let dd = gtk::DropDown::from_strings(&names);
                    dd.set_selected(names.iter().position(|n| n == s).unwrap_or(8) as u32);
                    dd.connect_selected_notify(move |d| {
                        set(Anchor::ALL[(d.selected() as usize).min(8)].name().into())
                    });
                    dd.upcast()
                }
                serde_json::Value::String(s) => {
                    let entry = gtk::Entry::builder().text(s).hexpand(true).build();
                    let set = Rc::new(set);
                    let s2 = set.clone();
                    entry.connect_changed(move |e| s2(e.text().to_string().into()));
                    if key == "path" {
                        let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                        b.add_css_class("linked");
                        b.append(&entry);
                        let browse = gtk::Button::from_icon_name("document-open-symbolic");
                        browse.connect_clicked(glib::clone!(
                            #[weak]
                            entry,
                            #[weak]
                            ui,
                            move |_| {
                                let dlg =
                                    gtk::FileDialog::builder().title("Watermark image").build();
                                let parent = ui.window.upgrade();
                                dlg.open(parent.as_ref(), gtk::gio::Cancellable::NONE, move |r| {
                                    if let Some(p) = r.ok().and_then(|f| f.path()) {
                                        entry.set_text(&p.to_string_lossy());
                                    }
                                });
                            }
                        ));
                        b.append(&browse);
                        b.upcast()
                    } else {
                        if key == "text" {
                            entry.set_tooltip_text(Some("Placeholders: %y year, %mo month, %d day, %h hour, %mi minute, %s second"));
                        }
                        entry.upcast()
                    }
                }
                _ => gtk::Label::new(Some(&val.to_string())).upcast(),
            };
            widget.set_hexpand(true);
            grid.attach(&label, 0, row as i32, 1, 1);
            grid.attach(&widget, 1, row as i32, 1, 1);
        }
        ui.props.append(&grid);
    }

    fn schedule_preview(ui: &Rc<Ui>) {
        if let Some(id) = ui.pending.borrow_mut().take() {
            id.remove();
        }
        // bumping the generation also stops a render that is still running
        let gen_ = ui.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let id = glib::timeout_add_local_once(
            std::time::Duration::from_millis(120),
            glib::clone!(
                #[weak]
                ui,
                move || {
                    ui.pending.borrow_mut().take();
                    let img = ui.img.clone();
                    let preset = ui.preset.borrow().clone();
                    let generation = ui.generation.clone();
                    let (tx, rx) = async_channel::bounded(1);
                    ui.status.set_text("Rendering…");
                    std::thread::spawn(move || {
                        let t = std::time::Instant::now();
                        let stale = || generation.load(Ordering::Relaxed) != gen_;
                        let out = match try_apply_cancellable(&img, &preset, &stale) {
                            Ok(Some(out)) => Ok(out),
                            Ok(None) => return,
                            Err(e) => Err(e),
                        };
                        let _ = tx.send_blocking((out, t.elapsed()));
                    });
                    glib::spawn_future_local(glib::clone!(
                        #[weak]
                        ui,
                        async move {
                            if let Ok((out, took)) = rx.recv().await {
                                if ui.generation.load(Ordering::Relaxed) != gen_ {
                                    return;
                                }
                                match out {
                                    Ok(out) => {
                                        ui.status.set_text(&format!(
                                            "{} × {} px · rendered in {} ms",
                                            out.width(),
                                            out.height(),
                                            took.as_millis()
                                        ));
                                        ui.picture.set_paintable(Some(&to_texture(&out)));
                                    }
                                    Err(e) => ui.status.set_text(&e.to_string()),
                                }
                            }
                        }
                    ));
                }
            ),
        );
        *ui.pending.borrow_mut() = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: Color) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(c))
    }

    fn preset(effects: Vec<Effect>) -> EffectsPreset {
        EffectsPreset {
            name: "t".into(),
            effects: effects.into_iter().map(EffectItem::new).collect(),
        }
    }

    #[test]
    fn serde_roundtrip_all() {
        let p = preset(Effect::all_defaults());
        let s = serde_json::to_string(&p).unwrap();
        assert!(s.contains("\"type\":\"Blur\""));
        let back: EffectsPreset = serde_json::from_str(&s).unwrap();
        assert_eq!(p, back);
        let empty: EffectsPreset = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, EffectsPreset::default());
    }

    #[test]
    fn disabled_effects_skipped() {
        let img = solid(4, 4, [10, 20, 30, 255]);
        let mut p = preset(vec![Effect::Invert]);
        p.effects[0].enabled = false;
        assert_eq!(apply(&img, &p), img);
    }

    #[test]
    fn color_ops() {
        let img = solid(2, 2, [10, 20, 30, 255]);
        assert_eq!(
            apply_effect(&img, &Effect::Invert).get_pixel(0, 0).0,
            [245, 235, 225, 255]
        );
        let g = apply_effect(&img, &Effect::Grayscale);
        let p = g.get_pixel(1, 1);
        assert!(p[0] == p[1] && p[1] == p[2]);
        let b = apply_effect(
            &solid(1, 1, [100, 100, 100, 255]),
            &Effect::Brightness { amount: 100.0 },
        );
        assert_eq!(b.get_pixel(0, 0).0, [255, 255, 255, 255]);
        let s = apply_effect(
            &solid(1, 1, [200, 50, 50, 255]),
            &Effect::Saturation { amount: -100.0 },
        );
        let p = s.get_pixel(0, 0);
        assert!(p[0] == p[1] && p[1] == p[2]);
        let g = apply_effect(
            &solid(1, 1, [128, 128, 128, 255]),
            &Effect::Gamma { gamma: 1.0 },
        );
        assert_eq!(g.get_pixel(0, 0)[0], 128);
    }

    #[test]
    fn geometry_effects() {
        let img = solid(10, 6, [255, 0, 0, 255]);
        assert_eq!(
            apply_effect(&img, &Effect::Scale { percent: 50.0 }).dimensions(),
            (5, 3)
        );
        let c = Effect::Canvas {
            left: 1,
            top: 2,
            right: 3,
            bottom: 4,
            color: [0, 0, 0, 255],
        };
        assert_eq!(apply_effect(&img, &c).dimensions(), (14, 12));
        let c = Effect::Crop {
            left: 1,
            top: 1,
            right: 2,
            bottom: 2,
        };
        assert_eq!(apply_effect(&img, &c).dimensions(), (7, 3));
        let r = Effect::Rotate {
            degrees: 90.0,
            expand: true,
            background: [0; 4],
        };
        assert_eq!(apply_effect(&img, &r).dimensions(), (6, 10));
        let r = Effect::Rotate {
            degrees: 45.0,
            expand: false,
            background: [0; 4],
        };
        assert_eq!(apply_effect(&img, &r).dimensions(), (10, 6));
        let b = Effect::Border {
            color: [0, 0, 255, 255],
            size: 2,
            inside: false,
            dashed: false,
        };
        let o = apply_effect(&img, &b);
        assert_eq!(o.dimensions(), (14, 10));
        assert_eq!(o.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(o.get_pixel(5, 5).0, [255, 0, 0, 255]);
        let b = Effect::Border {
            color: [0, 0, 255, 255],
            size: 1,
            inside: true,
            dashed: false,
        };
        let o = apply_effect(&img, &b);
        assert_eq!(o.dimensions(), (10, 6));
        assert_eq!(o.get_pixel(9, 5).0, [0, 0, 255, 255]);
        let o = apply_effect(
            &img,
            &Effect::Outline {
                color: [0, 255, 0, 255],
                size: 3,
            },
        );
        assert_eq!(o.dimensions(), (16, 12));
        assert_eq!(o.get_pixel(0, 0).0, [0, 255, 0, 255]);
        let r = Effect::Reflection {
            percentage: 50,
            opacity_start: 0.5,
            opacity_end: 0.0,
            offset: 1,
        };
        assert_eq!(apply_effect(&img, &r).dimensions(), (10, 10));
        let s = Effect::Shadow {
            opacity: 1.0,
            size: 2,
            offset_x: 3,
            offset_y: 0,
            color: [0, 0, 0, 255],
        };
        // shadow spans [-1, 17) horizontally, [-4, 10) vertically
        assert_eq!(apply_effect(&img, &s).dimensions(), (18, 14));
    }

    #[test]
    fn resize_dims_rules() {
        assert_eq!(resize_dims((100, 50), 50, 0, true, false), (50, 25));
        assert_eq!(resize_dims((100, 50), 0, 10, true, false), (20, 10));
        assert_eq!(resize_dims((100, 50), 40, 40, true, false), (40, 20));
        assert_eq!(resize_dims((100, 50), 40, 40, false, false), (40, 40));
        assert_eq!(resize_dims((100, 50), 400, 0, true, true), (100, 50));
    }

    #[test]
    fn rounded_and_torn() {
        let mut img = solid(20, 20, [1, 2, 3, 255]);
        round_corners(&mut img, 6.0);
        assert_eq!(img.get_pixel(0, 0)[3], 0);
        assert_eq!(img.get_pixel(19, 19)[3], 0);
        assert_eq!(img.get_pixel(10, 10)[3], 255);
        assert_eq!(img.get_pixel(10, 0)[3], 255);
        let t = Effect::TornEdge {
            depth: 5,
            range: 4,
            top: false,
            right: false,
            bottom: true,
            left: false,
        };
        let o = apply_effect(&solid(20, 20, [1, 2, 3, 255]), &t);
        assert_eq!(o.get_pixel(10, 0)[3], 255);
        assert!((0..20).any(|x| o.get_pixel(x, 19)[3] == 0));
    }

    #[test]
    fn blur_and_pixelate() {
        let mut img = solid(10, 10, [0, 0, 0, 255]);
        img.put_pixel(5, 5, Rgba([255, 255, 255, 255]));
        let b = apply_effect(&img, &Effect::Blur { radius: 4.0 });
        assert!(b.get_pixel(5, 5)[0] < 255 && b.get_pixel(4, 5)[0] > 0);
        // blurring a transparent-surrounded red square keeps red colour
        let mut t = RgbaImage::new(10, 10);
        for x in 3..7 {
            for y in 3..7 {
                t.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let b = blur(&t, 4.0);
        let p = b.get_pixel(2, 5);
        assert!(p[3] > 0 && p[0] >= 250);
        let p = apply_effect(&img, &Effect::Pixelate { size: 10 });
        let v = p.get_pixel(0, 0)[0];
        assert!(p.pixels().all(|q| q[0] == v));
    }

    #[test]
    fn anchors_and_dates() {
        assert_eq!(
            Anchor::BottomRight.place((100, 50), (10, 10), 5, 5),
            (85, 35)
        );
        assert_eq!(Anchor::Center.place((100, 50), (10, 10), 0, 0), (45, 20));
        assert_eq!(Anchor::TopLeft.place((100, 50), (10, 10), 2, 3), (2, 3));
        let t = jiff::civil::date(2026, 3, 4)
            .at(5, 6, 7, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap();
        assert_eq!(
            expand_date_placeholders("%y-%mo-%d %h:%mi:%s", &t),
            "2026-03-04 05:06:07"
        );
    }

    #[test]
    fn surface_roundtrip_and_text() {
        let mut img = solid(3, 2, [200, 100, 50, 255]);
        img.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        let mut s = to_surface(&img);
        assert_eq!(from_surface(&mut s), img);
        let t = render_text(
            "Hello",
            "Sans",
            20.0,
            [255, 255, 255, 255],
            [0, 0, 0, 255],
            4,
            3,
        )
        .unwrap();
        assert!(t.width() > 30 && t.height() > 15);
        let o = apply_effect(
            &solid(200, 100, [0, 0, 255, 255]),
            &Effect::WatermarkText {
                text: "X".into(),
                font: "Sans".into(),
                font_size: 20.0,
                color: [255, 255, 255, 255],
                background: [255, 0, 0, 255],
                padding: 4,
                corner_radius: 0,
                position: Anchor::TopLeft,
                offset_x: 0,
                offset_y: 0,
            },
        );
        assert_eq!(o.get_pixel(1, 1).0, [255, 0, 0, 255]);
    }

    #[test]
    fn sanitize_clamps_parameters() {
        // defaults are inside the ranges and survive unchanged
        for e in Effect::all_defaults() {
            assert_eq!(e.sanitized(), e, "{}", e.name());
        }
        let e = Effect::Canvas {
            left: u32::MAX,
            top: 7,
            right: 20_000,
            bottom: 0,
            color: [0; 4],
        };
        assert_eq!(
            e.sanitized(),
            Effect::Canvas {
                left: 10_000,
                top: 7,
                right: 10_000,
                bottom: 0,
                color: [0; 4],
            }
        );
        assert_eq!(
            Effect::Scale { percent: 1e9 }.sanitized(),
            Effect::Scale { percent: 1000.0 }
        );
        assert_eq!(
            Effect::Scale { percent: f32::NAN }.sanitized(),
            Effect::Scale { percent: 1.0 }
        );
        assert_eq!(
            Effect::Outline {
                color: [1; 4],
                size: 1_000_000
            }
            .sanitized(),
            Effect::Outline {
                color: [1; 4],
                size: 500
            }
        );
        let s = Effect::Shadow {
            opacity: 7.0,
            size: 9999,
            offset_x: i32::MIN,
            offset_y: 3,
            color: [0; 4],
        }
        .sanitized();
        assert_eq!(
            s,
            Effect::Shadow {
                opacity: 1.0,
                size: 500,
                offset_x: -5000,
                offset_y: 3,
                color: [0; 4],
            }
        );
        // hand-edited preset files are clamped on load
        let mut p: EffectsPreset = serde_json::from_str(
            r#"{"name":"x","effects":[{"type":"Reflection","percentage":4000000000,"opacity_start":0.5,"opacity_end":0.0,"offset":4000000000}]}"#,
        )
        .unwrap();
        p.sanitize();
        assert_eq!(
            p.effects[0].effect,
            Effect::Reflection {
                percentage: 100,
                opacity_start: 0.5,
                opacity_end: 0.0,
                offset: 5000,
            }
        );
    }

    #[test]
    fn pixel_budget_and_overflow() {
        let img = solid(4000, 4000, [0, 0, 0, 255]);
        // 16 MP × 1000 % = 1.6 GP
        let e = try_apply_effect(&img, &Effect::Scale { percent: 1000.0 }).unwrap_err();
        assert_eq!(e.effect, "Scale");
        assert!(e.to_string().contains("40000"));
        // canvas padding that would overflow u32 is clamped, not panicking
        let small = solid(2, 2, [0, 0, 0, 255]);
        let c = Effect::Canvas {
            left: u32::MAX,
            top: 0,
            right: u32::MAX,
            bottom: 0,
            color: [0; 4],
        };
        assert_eq!(
            try_apply_effect(&small, &c).unwrap().dimensions(),
            (20_002, 2)
        );
        let crop = Effect::Crop {
            left: u32::MAX,
            top: u32::MAX,
            right: u32::MAX,
            bottom: u32::MAX,
        };
        assert_eq!(apply_effect(&small, &crop).dimensions(), (1, 1));
        // apply() keeps the input when the budget is exceeded
        let p = preset(vec![Effect::Scale { percent: 1000.0 }]);
        assert_eq!(apply(&img, &p).dimensions(), (4000, 4000));
        assert!(try_apply(&img, &p).is_err());
        // cancellation between effects
        let p = preset(vec![Effect::Invert, Effect::Invert]);
        assert_eq!(try_apply_cancellable(&small, &p, &|| true), Ok(None));
    }

    #[test]
    fn output_size_matches_result() {
        let img = solid(30, 20, [9, 9, 9, 255]);
        for e in Effect::all_defaults() {
            if matches!(e, Effect::Beautify { .. }) {
                continue; // reports its larger shadow buffer
            }
            let (w, h) = e.output_size(img.dimensions());
            let out = apply_effect(&img, &e);
            assert_eq!(
                (w, h),
                (out.width() as u64, out.height() as u64),
                "{}",
                e.name()
            );
        }
    }

    #[test]
    fn fast_dilate_matches_naive() {
        let (w, h) = (23, 17);
        let a: Vec<u8> = (0..w * h).map(|i| ((i * 7919) % 251) as u8).collect();
        for r in [0, 1, 2, 5, 30] {
            let fast = dilate(&a, w, h, r);
            for y in 0..h {
                for x in 0..w {
                    let mut m = 0;
                    for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                        for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                            m = m.max(a[yy * w + xx]);
                        }
                    }
                    assert_eq!(fast[y * w + x], m, "r={r} x={x} y={y}");
                }
            }
        }
    }

    #[test]
    fn surfaces_for_oversized_images() {
        let wide = RgbaImage::new(MAX_SURFACE_SIDE + 10, 2);
        assert!(try_to_surface(&wide).is_none());
        let (s, f) = to_surface_fitted(&wide).unwrap();
        assert_eq!(s.width() as u32, MAX_SURFACE_SIDE);
        assert!(f < 1.0);
        let (s, f) = to_surface_fitted(&RgbaImage::new(3, 3)).unwrap();
        assert_eq!((s.width(), f), (3, 1.0));
    }

    #[test]
    fn beautify_and_background() {
        let img = solid(10, 10, [255, 255, 255, 255]);
        let e = Effect::all_defaults()
            .into_iter()
            .find(|e| matches!(e, Effect::Beautify { .. }))
            .unwrap();
        let o = apply_effect(&img, &e);
        assert_eq!(o.dimensions(), (106, 106));
        assert_eq!(o.get_pixel(0, 0)[3], 255);
        let g = fill(100, 1, [0, 0, 0, 255], Some([255, 255, 255, 255]), 0.0);
        assert!(g.get_pixel(0, 0)[0] < 10 && g.get_pixel(99, 0)[0] > 245);
        let t = apply_effect(
            &RgbaImage::new(2, 2),
            &Effect::Background {
                color: [9, 9, 9, 255],
                gradient: false,
                color2: [0; 4],
                angle: 0.0,
            },
        );
        assert_eq!(t.get_pixel(0, 0).0, [9, 9, 9, 255]);
    }
}
