//! Tools (ShareX "Tools" menu). Each tool is a self-contained window.
//! Everything that needs the app's own services (screen capture, uploading) goes through
//! `host`, which the app implements.

pub mod effects;
pub mod host;
pub mod combiner;
pub mod image_viewer;
pub mod pin;
pub mod splitter;
pub mod thumbnailer;
pub mod video;
