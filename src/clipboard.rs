//! Clipboard helpers. The GDK clipboard is used while the app runs (it is a daemon, so the
//! data stays available); `wl-copy` is used as fallback when no display is available.

use gtk::prelude::*;
use gtk::{gdk, glib};
use image::RgbaImage;
use std::path::Path;

fn clipboard() -> Option<gdk::Clipboard> {
    gdk::Display::default().map(|d| d.clipboard())
}

pub fn set_text(text: &str) {
    match clipboard() {
        Some(c) => c.set_text(text),
        None => wl_copy(text.as_bytes(), "text/plain;charset=utf-8"),
    }
}

pub fn set_image(img: &RgbaImage) {
    match clipboard() {
        Some(c) => c.set_texture(&crate::imgutil::to_texture(img)),
        None => {
            if let Ok(png) = crate::imgutil::encode(img, crate::config::ImageFormat::Png, 100) {
                wl_copy(&png, "image/png");
            }
        }
    }
}

/// Copy a file (as `text/uri-list` + GNOME copied-files + plain path), so file managers and
/// chat apps paste the file itself.
pub fn set_file(path: &Path) {
    let uri = crate::notify::file_uri(path);
    let Some(c) = clipboard() else {
        wl_copy(format!("{uri}\r\n").as_bytes(), "text/uri-list");
        return;
    };
    let providers = [
        gdk::ContentProvider::for_bytes(
            "text/uri-list",
            &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
        ),
        gdk::ContentProvider::for_bytes(
            "x-special/gnome-copied-files",
            &glib::Bytes::from_owned(format!("copy\n{uri}").into_bytes()),
        ),
        gdk::ContentProvider::for_value(&path.to_string_lossy().to_value()),
    ];
    let _ = c.set_content(Some(&gdk::ContentProvider::new_union(&providers)));
}

fn wl_copy(data: &[u8], mime: &str) {
    use std::io::Write;
    match std::process::Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            let data = data.to_vec();
            // Feed and reap it off the main thread (wl-copy forks to serve the selection
            // and its first process exits once stdin is closed).
            std::thread::spawn(move || {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(&data);
                }
                let _ = child.wait();
            });
        }
        Err(e) => log::error!("wl-copy failed: {e}"),
    }
}

/// What is currently on the clipboard.
pub enum ClipContent {
    Image(RgbaImage),
    Files(Vec<std::path::PathBuf>),
    Text(String),
    Empty,
}

/// Read the clipboard (image > files > text), like ShareX "Upload from clipboard".
pub async fn read() -> ClipContent {
    let Some(c) = clipboard() else {
        return ClipContent::Empty;
    };
    let formats = c.formats();
    if (formats.contains_type(gdk::Texture::static_type())
        || formats.mime_types().iter().any(|m| m.starts_with("image/")))
        && let Ok(Some(tex)) = c.read_texture_future().await
    {
        return ClipContent::Image(crate::imgutil::from_texture(&tex));
    }
    if formats.contain_mime_type("text/uri-list")
        && let Ok((stream, _)) = c
            .read_future(&["text/uri-list"], glib::Priority::DEFAULT)
            .await
    {
        let mut data = Vec::new();
        loop {
            match stream
                .read_bytes_future(65536, glib::Priority::DEFAULT)
                .await
            {
                Ok(b) if !b.is_empty() => data.extend_from_slice(&b),
                _ => break,
            }
        }
        let files: Vec<_> = String::from_utf8_lossy(&data)
            .lines()
            .filter(|l| l.starts_with("file://"))
            .filter_map(|l| url::Url::parse(l.trim()).ok()?.to_file_path().ok())
            .collect();
        if !files.is_empty() {
            return ClipContent::Files(files);
        }
    }
    match c.read_text_future().await {
        Ok(Some(t)) if !t.is_empty() => ClipContent::Text(t.to_string()),
        _ => ClipContent::Empty,
    }
}
