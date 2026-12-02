//! Tools (ShareX "Tools" menu). Each tool is a self-contained window.
//! Everything that needs the app's own services (screen capture, uploading) goes through
//! `host`, which the app implements.

pub mod effects;
pub mod host;
pub mod clipboard_viewer;
pub mod color;
pub mod hash;
pub mod indexer;
pub mod monitor_test;
pub mod ocr;
pub mod qr;
pub mod ruler;
