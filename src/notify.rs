//! Desktop notifications (ShareX toast window equivalent) with click-to-open actions.

use std::path::{Path, PathBuf};

pub enum ClickAction {
    None,
    OpenUrl(String),
    OpenFile(PathBuf),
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
        ClickAction::OpenUrl(u) => open_url(u),
        ClickAction::OpenFile(p) => open_uri(&p.to_string_lossy()),
    }
}

/// Open a local path or URI with the default application.
pub fn open_uri(uri: &str) {
    match std::process::Command::new("xdg-open")
        .arg(uri)
        .stdin(std::process::Stdio::null())
        .spawn()
    {
        // Reap it so it does not linger as a zombie.
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => log::error!("xdg-open failed: {e}"),
    }
}

/// Whether a URL returned by an upload server may be handed to `xdg-open`.
fn is_openable_url(url: &str) -> bool {
    url::Url::parse(url.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "file"))
}

/// Open a URL that came from an upload server: only http(s) and file URLs are opened, so a
/// server cannot make us launch arbitrary URI scheme handlers.
pub fn open_url(url: &str) {
    if is_openable_url(url) {
        open_uri(url.trim());
    } else {
        log::warn!("Not opening URL with an unexpected scheme: {url}");
    }
}

/// `file://` URI for a path, percent-encoded.
pub fn file_uri(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    url::Url::from_file_path(&abs)
        .map(String::from)
        .unwrap_or_else(|_| format!("file://{}", abs.display()))
}

/// Reveal a file in the file manager (FileManager1 D-Bus interface, falling back to the folder).
/// Main thread only.
pub fn show_in_folder(path: &Path) {
    use gtk::gio;
    use gtk::prelude::*;
    let uri = file_uri(path);
    let path = path.to_path_buf();
    let fallback = move |path: &Path| {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        open_uri(&dir.to_string_lossy());
    };
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |conn| {
        let conn = match conn {
            Ok(c) => c,
            Err(e) => {
                log::debug!("Session bus not available: {e}");
                return fallback(&path);
            }
        };
        conn.call(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1",
            "ShowItems",
            Some(&(vec![uri], "").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
            move |res| {
                if let Err(e) = res {
                    log::debug!("FileManager1.ShowItems failed: {e}");
                    fallback(&path);
                }
            },
        );
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(file_uri(Path::new("/tmp/a b.png")), "file:///tmp/a%20b.png");
        assert_eq!(
            file_uri(Path::new("/tmp/50%#?.png")),
            "file:///tmp/50%25%23%3F.png"
        );
        assert_eq!(file_uri(Path::new("/tmp/it's.png")), "file:///tmp/it's.png");
        let u = file_uri(Path::new("/tmp/日本.png"));
        assert_eq!(
            url::Url::parse(&u).unwrap().to_file_path().unwrap(),
            PathBuf::from("/tmp/日本.png")
        );
    }

    #[test]
    fn only_safe_url_schemes_are_opened() {
        assert!(is_openable_url("https://example.com/a.png"));
        assert!(is_openable_url(" http://example.com "));
        assert!(is_openable_url("file:///home/u/a.png"));
        assert!(!is_openable_url("javascript:alert(1)"));
        assert!(!is_openable_url("smb://host/share"));
        assert!(!is_openable_url("--help"));
        assert!(!is_openable_url("/etc/passwd"));
    }
}
