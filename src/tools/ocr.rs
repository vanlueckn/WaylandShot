#![allow(dead_code, unused_variables)]
//! Placeholder; replaced by the real implementation on merge.
use image::RgbaImage;
use std::path::PathBuf;
pub fn recognize(img: &RgbaImage, lang: &str) -> anyhow::Result<String> {
    anyhow::bail!("n/a")
}
pub fn open_ocr_window(app: &adw::Application, img: RgbaImage, lang: String) {}
