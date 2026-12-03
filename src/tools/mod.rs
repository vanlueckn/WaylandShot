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

use adw::prelude::*;

/// Show `label` instead of 0 in a spin row whose 0 is a special value (default, unlimited, …),
/// so nobody has to remember what 0 means. Typing the label back is accepted too. Build the
/// row from an adjustment: rows made with `SpinRow::with_range` keep showing an empty entry.
pub fn zero_means(row: &adw::SpinRow, label: &'static str) {
    // The entry is sized for the largest number; make room for the label.
    let chars = label.chars().count() as i32;
    if row.width_chars() < chars {
        row.set_width_chars(chars);
    }
    row.connect_output(move |r| {
        if r.value() == 0.0 {
            r.set_text(label);
            true
        } else {
            false
        }
    });
    row.connect_input(move |r| {
        r.text()
            .trim()
            .eq_ignore_ascii_case(label)
            .then_some(Ok(0.0))
    });
    // The output handler only runs on changes, and the entry text is reset when the row is
    // shown, so format the value again whenever it appears.
    row.connect_map(move |r| {
        if r.value() == 0.0 {
            r.set_text(label);
        }
    });
}
