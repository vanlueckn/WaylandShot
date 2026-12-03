//! Tools (ShareX "Tools" menu). Each tool is a self-contained window.
//! Everything that needs the app's own services (screen capture, uploading) goes through
//! `host`, which the app implements.

pub mod clipboard_viewer;
pub mod color;
pub mod combiner;
pub mod effects;
pub mod hash;
pub mod host;
pub mod image_viewer;
pub mod indexer;
pub mod monitor_test;
pub mod ocr;
pub mod pin;
pub mod qr;
pub mod ruler;
pub mod splitter;
pub mod thumbnailer;
pub mod video;
