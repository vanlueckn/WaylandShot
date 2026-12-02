//! Desktop notifications (ShareX toast window equivalent) with click-to-open actions.

use std::path::{Path, PathBuf};

pub enum ClickAction {
    None,
    OpenUrl(String),
    OpenFile(PathBuf),
    OpenFolder(PathBuf),
}

pub fn show(title: &str, body: &str, image: Option<&Path>, action: ClickAction) {
    let title = title.to_string();
    let body = body.to_string();
    let image = image.map(Path::to_path_buf);
    // Waiting for an action blocks, so notifications live on their own thread.
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.appname(crate::config::APP_NAME)
            .summary(&title)
            .body(&body)
            .icon("camera-photo")
            .timeout(6000);
        if let Some(img) = &image {
            n.image_path(&img.to_string_lossy());
        }
        let has_action = !matches!(action, ClickAction::None);
        if has_action {
            n.action("default", "Open");
        }
        match n.show() {
            Ok(handle) if has_action => handle.wait_for_action(|a| {
                if a == "default" {
                    open_action(&action);
                }
            }),
            Ok(_) => {}
            Err(e) => log::warn!("Notification failed: {e}"),
        }
    });
}

pub fn error(title: &str, body: &str) {
    log::error!("{title}: {body}");
    show(title, body, None, ClickAction::None);
}

fn open_action(a: &ClickAction) {
    match a {
        ClickAction::None => {}
        ClickAction::OpenUrl(u) => open_uri(u),
        ClickAction::OpenFile(p) => open_uri(&p.to_string_lossy()),
        ClickAction::OpenFolder(p) => show_in_folder(p),
    }
}

pub fn open_uri(uri: &str) {
    if let Err(e) = std::process::Command::new("xdg-open").arg(uri).spawn() {
        log::error!("xdg-open failed: {e}");
    }
}

/// Reveal a file in the file manager (FileManager1 D-Bus interface, falling back to the folder).
pub fn show_in_folder(path: &Path) {
    let uri = format!("file://{}", path.display());
    let ok = std::process::Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("['{uri}']"))
        .arg("")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        open_uri(&dir.to_string_lossy());
    }
}

/// Play the capture sound (freedesktop sound theme).
pub fn play_capture_sound() {
    std::thread::spawn(|| {
        let ok = std::process::Command::new("canberra-gtk-play")
            .args(["-i", "camera-shutter"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            for f in [
                "/usr/share/sounds/freedesktop/stereo/camera-shutter.oga",
                "/usr/share/sounds/freedesktop/stereo/screen-capture.oga",
            ] {
                if Path::new(f).exists() {
                    let _ = std::process::Command::new("pw-play").arg(f).output();
                    break;
                }
            }
        }
    });
}
