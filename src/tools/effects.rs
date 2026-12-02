//! Image effects / watermark preset applied by the "Add image effects" after-capture task.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EffectsPreset {
    pub name: String,
}

pub fn apply(img: &image::RgbaImage, _preset: &EffectsPreset) -> image::RgbaImage {
    img.clone()
}

pub fn open_effects_window(
    _app: &adw::Application,
    img: image::RgbaImage,
    preset: EffectsPreset,
    on_done: impl Fn(Option<(image::RgbaImage, EffectsPreset)>) + 'static,
) {
    on_done(Some((img, preset)));
}
