//! Upload/capture history (ShareX History.json equivalent), stored as JSON lines so appending
//! is cheap and a partially written line never corrupts the rest.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct HistoryItem {
    pub id: String,
    /// RFC 3339 local time.
    pub date: String,
    /// "Image", "Text", "File", "URL".
    pub kind: String,
    pub file_name: String,
    pub file_path: String,
    pub host: String,
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub shortened_url: String,
    pub window_title: String,
    pub process_name: String,
}

impl HistoryItem {
    pub fn best_url(&self) -> &str {
        if !self.shortened_url.is_empty() {
            &self.shortened_url
        } else {
            &self.url
        }
    }
    pub fn is_image(&self) -> bool {
        let ext = std::path::Path::new(&self.file_path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        self.kind == "Image"
            || ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tiff"].contains(&ext.as_str())
    }
}

pub fn path() -> PathBuf {
    crate::config::config_file("history.jsonl")
}

/// Serialises every write (append and read-modify-write), since removals run on worker threads
/// while captures append from the main thread.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn write_lock() -> std::sync::MutexGuard<'static, ()> {
    WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn append(item: &HistoryItem) {
    let _guard = write_lock();
    let p = path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = match serde_json::to_string(item) {
        Ok(l) => l,
        Err(_) => return,
    };
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&p)
    {
        Ok(mut f) => {
            let _ = writeln!(f, "{line}");
        }
        Err(e) => log::error!("Failed to write history: {e}"),
    }
}

/// Load all items, newest first.
pub fn load() -> Vec<HistoryItem> {
    let Ok(text) = std::fs::read_to_string(path()) else {
        return Vec::new();
    };
    let mut items: Vec<HistoryItem> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    items.reverse();
    items
}

/// Replace the whole history with these items.
pub fn rewrite(items_newest_first: &[HistoryItem]) {
    let _guard = write_lock();
    rewrite_locked(items_newest_first);
}

fn rewrite_locked(items_newest_first: &[HistoryItem]) {
    let mut out = String::new();
    for item in items_newest_first.iter().rev() {
        if let Ok(l) = serde_json::to_string(item) {
            out.push_str(&l);
            out.push('\n');
        }
    }
    // Atomic, so a crash mid-write never loses the whole history.
    if let Err(e) = crate::config::write_private_atomic(&path(), out.as_bytes()) {
        log::error!("Failed to rewrite history: {e:#}");
    }
}

pub fn remove(ids: &[String]) {
    let _guard = write_lock();
    let items: Vec<HistoryItem> = load()
        .into_iter()
        .filter(|i| !ids.contains(&i.id))
        .collect();
    rewrite_locked(&items);
}

pub fn trim(max: usize) {
    let _guard = write_lock();
    let items = load();
    if items.len() > max {
        rewrite_locked(&items[..max]);
    }
}
