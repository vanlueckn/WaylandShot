#![allow(dead_code, unused_variables)]
//! Placeholder; replaced by the real implementation on merge.
use image::RgbaImage;
use std::path::PathBuf;
pub fn open_image_viewer(
    app: &adw::Application,
    path: PathBuf,
    on_edit: Option<Box<dyn Fn(PathBuf)>>,
) {
}
