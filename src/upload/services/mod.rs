//! Built-in upload destinations (ShareX-compatible set).

mod drives;
mod files;
mod image;
mod sharing;
mod shorteners;
mod storage;
mod text;

use super::Service;

pub fn all() -> Vec<Box<dyn Service>> {
    let mut v: Vec<Box<dyn Service>> = Vec::new();
    v.extend(image::services());
    v.extend(text::services());
    v.extend(files::services());
    v.extend(storage::services());
    v.extend(drives::services());
    v.extend(shorteners::services());
    v.extend(sharing::services());
    v
}
