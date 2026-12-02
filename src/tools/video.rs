#![allow(dead_code, unused_variables)]
//! Placeholder; replaced by the real implementation on merge.
use image::RgbaImage;
use std::path::PathBuf;
pub fn gif_from_video(
    input: &std::path::Path,
    output: &std::path::Path,
    fps: u32,
    width: u32,
) -> anyhow::Result<()> {
    Ok(())
}
pub fn open_video_converter(app: &adw::Application, file: Option<PathBuf>) {}
pub fn open_video_thumbnailer(app: &adw::Application, file: Option<PathBuf>) {}
