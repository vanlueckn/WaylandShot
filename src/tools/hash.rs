#![allow(dead_code)]
//! Hash checker (ShareX "Hash checker"): compute file checksums, compare against an expected
//! hash or against a second file.

use adw::prelude::*;
use anyhow::{Context, Result, bail};
use gtk::{gdk, gio, glib};
use sha2::digest::DynDigest;
use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HashAlgo {
    Crc32,
    Md5,
    Sha1,
    #[default]
    Sha256,
    Sha384,
    Sha512,
    Sha3_256,
    Blake3,
}

impl HashAlgo {
    pub const ALL: [HashAlgo; 8] = [
        HashAlgo::Crc32,
        HashAlgo::Md5,
        HashAlgo::Sha1,
        HashAlgo::Sha256,
        HashAlgo::Sha384,
        HashAlgo::Sha512,
        HashAlgo::Sha3_256,
        HashAlgo::Blake3,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HashAlgo::Crc32 => "CRC32",
            HashAlgo::Md5 => "MD5",
            HashAlgo::Sha1 => "SHA-1",
            HashAlgo::Sha256 => "SHA-256",
            HashAlgo::Sha384 => "SHA-384",
            HashAlgo::Sha512 => "SHA-512",
            HashAlgo::Sha3_256 => "SHA3-256",
            HashAlgo::Blake3 => "BLAKE3",
        }
    }
}

enum State {
    Crc(crc32fast::Hasher),
    Digest(Box<dyn DynDigest>),
    Blake3(Box<blake3::Hasher>),
}

impl State {
    fn new(algo: HashAlgo) -> Self {
        match algo {
            HashAlgo::Crc32 => State::Crc(crc32fast::Hasher::new()),
            HashAlgo::Md5 => State::Digest(Box::new(md5::Md5::default())),
            HashAlgo::Sha1 => State::Digest(Box::new(sha1::Sha1::default())),
            HashAlgo::Sha256 => State::Digest(Box::new(sha2::Sha256::default())),
            HashAlgo::Sha384 => State::Digest(Box::new(sha2::Sha384::default())),
            HashAlgo::Sha512 => State::Digest(Box::new(sha2::Sha512::default())),
            HashAlgo::Sha3_256 => State::Digest(Box::new(sha3::Sha3_256::default())),
            HashAlgo::Blake3 => State::Blake3(Box::new(blake3::Hasher::new())),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            State::Crc(h) => h.update(data),
            State::Digest(h) => h.update(data),
            State::Blake3(h) => {
                h.update(data);
            }
        }
    }

    fn finish(self) -> String {
        match self {
            State::Crc(h) => format!("{:08x}", h.finalize()),
            State::Digest(h) => hex::encode(h.finalize()),
            State::Blake3(h) => h.finalize().to_hex().to_string(),
        }
    }
}

/// Hash in-memory data (lowercase hex).
pub fn hash_bytes(data: &[u8], algo: HashAlgo) -> String {
    let mut s = State::new(algo);
    s.update(data);
    s.finish()
}

/// Hash a file (lowercase hex).
pub fn hash_file(path: &Path, algo: HashAlgo) -> Result<String> {
    hash_file_with_progress(path, algo, &AtomicBool::new(false), |_, _| {})
}

/// Hash a file, reporting `(bytes_done, bytes_total)`; aborts with an error when `cancel` is set.
pub fn hash_file_with_progress(
    path: &Path,
    algo: HashAlgo,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
    let total = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut state = State::new(algo);
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("Cancelled");
        }
        let n = file
            .read(&mut buf)
            .with_context(|| format!("Cannot read {}", path.display()))?;
        if n == 0 {
            break;
        }
        state.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    Ok(state.finish())
}

/// Normalize a pasted hash for comparison: first whitespace-separated token (so `sha256sum`
/// output works), lowercase, optional `0x` prefix removed.
pub fn normalize_hash(s: &str) -> String {
    let t = s
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    t.strip_prefix("0x").map(str::to_string).unwrap_or(t)
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

enum Msg {
    Progress(f64),
    Done(usize, std::result::Result<String, String>),
    Finished,
}

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    file_row: adw::ActionRow,
    second_switch: adw::SwitchRow,
    second_row: adw::ActionRow,
    algo: adw::ComboRow,
    compute: gtk::Button,
    cancel_btn: gtk::Button,
    progress: gtk::ProgressBar,
    result: gtk::Entry,
    result2: gtk::Entry,
    result2_row: gtk::Box,
    expected: gtk::Entry,
    status: gtk::Label,
    files: RefCell<[Option<PathBuf>; 2]>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn set_file(self: &Rc<Self>, idx: usize, path: PathBuf) {
        let row = if idx == 0 {
            &self.file_row
        } else {
            &self.second_row
        };
        row.set_subtitle(&glib::markup_escape_text(&path.display().to_string()));
        self.files.borrow_mut()[idx] = Some(path);
        if idx == 0 {
            &self.result
        } else {
            &self.result2
        }
        .set_text("");
        self.compare();
        self.start();
    }

    fn choose(self: &Rc<Self>, idx: usize) {
        let dialog = gtk::FileDialog::builder().title("Choose file").build();
        let w = Rc::downgrade(self);
        dialog.open(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |res| {
                if let (Some(ui), Some(path)) = (w.upgrade(), res.ok().and_then(|f| f.path())) {
                    ui.set_file(idx, path);
                }
            },
        );
    }

    fn selected_algo(&self) -> HashAlgo {
        HashAlgo::ALL
            .get(self.algo.selected() as usize)
            .copied()
            .unwrap_or_default()
    }

    fn start(self: &Rc<Self>) {
        if let Some(c) = self.cancel.borrow_mut().take() {
            c.store(true, Ordering::Relaxed);
        }
        let second = self.second_switch.is_active();
        let files = self.files.borrow().clone();
        let jobs: Vec<(usize, PathBuf)> = files
            .iter()
            .enumerate()
            .filter(|(i, _)| *i == 0 || second)
            .filter_map(|(i, p)| p.clone().map(|p| (i, p)))
            .collect();
        if jobs.is_empty() {
            // A running job was cancelled above; its future returns without cleaning up.
            self.progress.set_visible(false);
            self.cancel_btn.set_visible(false);
            self.compute.set_sensitive(false);
            self.status.set_text("");
            return;
        }
        let algo = self.selected_algo();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());
        self.result.set_text("");
        self.result2.set_text("");
        self.progress.set_fraction(0.0);
        self.progress.set_visible(true);
        self.cancel_btn.set_visible(true);
        self.compute.set_sensitive(false);
        self.status.set_text("Computing…");
        self.status.remove_css_class("success");
        self.status.remove_css_class("error");

        let (tx, rx) = async_channel::unbounded::<Msg>();
        let thread_cancel = cancel.clone();
        std::thread::spawn(move || {
            let n = jobs.len() as f64;
            for (k, (idx, path)) in jobs.into_iter().enumerate() {
                let mut last = -1.0;
                let r = hash_file_with_progress(&path, algo, &thread_cancel, |done, total| {
                    let frac = if total == 0 {
                        1.0
                    } else {
                        done as f64 / total as f64
                    };
                    let overall = (k as f64 + frac) / n;
                    if overall - last >= 0.005 {
                        last = overall;
                        let _ = tx.send_blocking(Msg::Progress(overall));
                    }
                });
                let _ = tx.send_blocking(Msg::Done(idx, r.map_err(|e| e.to_string())));
            }
            let _ = tx.send_blocking(Msg::Finished);
        });

        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(ui) = w.upgrade() else { return };
                // A newer run replaced this one: drop stale messages.
                if !ui
                    .cancel
                    .borrow()
                    .as_ref()
                    .is_some_and(|c| Arc::ptr_eq(c, &cancel))
                {
                    return;
                }
                match msg {
                    Msg::Progress(f) => ui.progress.set_fraction(f),
                    Msg::Done(idx, res) => {
                        let entry = if idx == 0 { &ui.result } else { &ui.result2 };
                        match res {
                            Ok(h) => entry.set_text(&h),
                            Err(e) => {
                                entry.set_text("");
                                ui.toast(&e);
                            }
                        }
                    }
                    Msg::Finished => {
                        ui.cancel.borrow_mut().take();
                        ui.progress.set_fraction(1.0);
                        ui.progress.set_visible(false);
                        ui.cancel_btn.set_visible(false);
                        ui.compute.set_sensitive(true);
                        ui.compare();
                        return;
                    }
                }
            }
        });
    }

    fn stop(&self) {
        if let Some(c) = self.cancel.borrow_mut().take() {
            c.store(true, Ordering::Relaxed);
        }
        self.progress.set_visible(false);
        self.cancel_btn.set_visible(false);
        self.compute.set_sensitive(true);
        self.status.set_text("Cancelled");
    }

    fn compare(&self) {
        for e in [&self.expected, &self.result, &self.result2] {
            e.remove_css_class("success");
            e.remove_css_class("error");
        }
        self.status.remove_css_class("success");
        self.status.remove_css_class("error");
        let h1 = self.result.text().to_string();
        if h1.is_empty() {
            self.status.set_text("");
            return;
        }
        let mut verdicts = Vec::new();
        let expected = normalize_hash(&self.expected.text());
        if !expected.is_empty() {
            let ok = expected == h1;
            self.expected
                .add_css_class(if ok { "success" } else { "error" });
            verdicts.push((
                ok,
                if ok {
                    "Hash matches"
                } else {
                    "Hash does NOT match"
                },
            ));
        }
        let h2 = self.result2.text().to_string();
        if self.second_switch.is_active() && !h2.is_empty() {
            let ok = h1 == h2;
            let class = if ok { "success" } else { "error" };
            self.result.add_css_class(class);
            self.result2.add_css_class(class);
            verdicts.push((
                ok,
                if ok {
                    "Files are identical"
                } else {
                    "Files differ"
                },
            ));
        }
        if verdicts.is_empty() {
            self.status.set_text("");
            return;
        }
        let all_ok = verdicts.iter().all(|v| v.0);
        let text: Vec<&str> = verdicts.iter().map(|v| v.1).collect();
        self.status.set_text(&text.join(" · "));
        self.status
            .add_css_class(if all_ok { "success" } else { "error" });
    }
}

fn keep_alive<T: 'static>(win: &impl IsA<gtk::Widget>, value: T) {
    win.connect_destroy(move |_| {
        let _ = &value;
    });
}

fn hash_entry() -> gtk::Entry {
    gtk::Entry::builder()
        .editable(false)
        .hexpand(true)
        .css_classes(["monospace"])
        .placeholder_text("—")
        .build()
}

fn copy_button(toasts: &adw::ToastOverlay, entry: &gtk::Entry) -> gtk::Button {
    let btn = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy")
        .valign(gtk::Align::Center)
        .build();
    let (t, e) = (toasts.downgrade(), entry.downgrade());
    btn.connect_clicked(move |_| {
        if let (Some(t), Some(e)) = (t.upgrade(), e.upgrade())
            && !e.text().is_empty()
        {
            t.clipboard().set_text(&e.text());
            t.add_toast(adw::Toast::new("Copied"));
        }
    });
    btn
}

/// Open the hash checker, optionally with a file preselected (hashing starts immediately).
pub fn open_hash_checker(app: &adw::Application, file: Option<PathBuf>) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Hash Checker")
        .default_width(640)
        .default_height(560)
        .content(&view)
        .build();

    let file_row = adw::ActionRow::builder()
        .title("File")
        .subtitle("Choose a file or drop it here")
        .subtitle_selectable(true)
        .build();
    let choose1 = gtk::Button::builder()
        .label("Choose…")
        .valign(gtk::Align::Center)
        .build();
    file_row.add_suffix(&choose1);
    let second_switch = adw::SwitchRow::builder()
        .title("Compare with a second file")
        .build();
    let second_row = adw::ActionRow::builder()
        .title("Second file")
        .subtitle("Choose a file")
        .subtitle_selectable(true)
        .visible(false)
        .build();
    let choose2 = gtk::Button::builder()
        .label("Choose…")
        .valign(gtk::Align::Center)
        .build();
    second_row.add_suffix(&choose2);
    let labels: Vec<&str> = HashAlgo::ALL.iter().map(|a| a.label()).collect();
    let algo = adw::ComboRow::builder()
        .title("Algorithm")
        .model(&gtk::StringList::new(&labels))
        .selected(
            HashAlgo::ALL
                .iter()
                .position(|a| *a == HashAlgo::Sha256)
                .unwrap_or(0) as u32,
        )
        .build();
    let input = adw::PreferencesGroup::new();
    input.add(&file_row);
    input.add(&second_switch);
    input.add(&second_row);
    input.add(&algo);

    let compute = gtk::Button::builder()
        .label("Compute")
        .css_classes(["suggested-action"])
        // Enabled once a file is chosen (hashing then runs and re-enables it).
        .sensitive(false)
        .build();
    let cancel_btn = gtk::Button::builder()
        .label("Cancel")
        .visible(false)
        .build();
    let progress = gtk::ProgressBar::builder()
        .visible(false)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    header.pack_end(&compute);
    let run = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    run.append(&cancel_btn);
    run.append(&progress);
    // Only takes up space while a hash is running.
    progress
        .bind_property("visible", &run, "visible")
        .sync_create()
        .build();

    let result = hash_entry();
    let result2 = hash_entry();
    let expected = gtk::Entry::builder()
        .hexpand(true)
        .placeholder_text("Paste the expected hash to verify")
        .css_classes(["monospace"])
        .build();
    let status = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["heading"])
        .build();

    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(6)
        .build();
    let lbl = |s: &str| gtk::Label::builder().label(s).xalign(0.0).build();
    grid.attach(&lbl("Hash"), 0, 0, 1, 1);
    grid.attach(&result, 1, 0, 1, 1);
    grid.attach(&copy_button(&toasts, &result), 2, 0, 1, 1);
    let result2_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    result2_row.append(&result2);
    result2_row.append(&copy_button(&toasts, &result2));
    result2_row.set_visible(false);
    let lbl2 = lbl("Second hash");
    grid.attach(&lbl2, 0, 1, 1, 1);
    grid.attach(&result2_row, 1, 1, 2, 1);
    grid.attach(&lbl("Expected"), 0, 2, 1, 1);
    grid.attach(&expected, 1, 2, 2, 1);
    lbl2.set_visible(false);
    second_switch
        .bind_property("active", &lbl2, "visible")
        .sync_create()
        .build();
    second_switch
        .bind_property("active", &result2_row, "visible")
        .sync_create()
        .build();
    second_switch
        .bind_property("active", &second_row, "visible")
        .sync_create()
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&input);
    content.append(&run);
    content.append(&grid);
    content.append(&status);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .child(&content)
        .build();
    toasts.set_child(Some(&gtk::ScrolledWindow::builder().child(&clamp).build()));

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        file_row,
        second_switch: second_switch.clone(),
        second_row,
        algo: algo.clone(),
        compute: compute.clone(),
        cancel_btn: cancel_btn.clone(),
        progress,
        result,
        result2,
        result2_row,
        expected: expected.clone(),
        status,
        files: RefCell::new([None, None]),
        cancel: RefCell::new(None),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    for (idx, b) in [(0usize, &choose1), (1, &choose2)] {
        let w = weak.clone();
        b.connect_clicked(move |_| {
            if let Some(ui) = w.upgrade() {
                ui.choose(idx);
            }
        });
    }
    let w = weak.clone();
    compute.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.start();
        }
    });
    let w = weak.clone();
    cancel_btn.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.stop();
        }
    });
    let w = weak.clone();
    algo.connect_selected_notify(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.start();
        }
    });
    let w = weak.clone();
    second_switch.connect_active_notify(move |s| {
        if let Some(ui) = w.upgrade() {
            if s.is_active() && ui.files.borrow()[1].is_some() {
                ui.start();
            } else {
                ui.compare();
            }
        }
    });
    let w = weak.clone();
    expected.connect_changed(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.compare();
        }
    });

    // Drag & drop: first file → file 1, second file → file 2 (enables compare mode).
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let w = weak.clone();
    drop.connect_drop(move |_, value, _, _| {
        let Some(ui) = w.upgrade() else { return false };
        let Ok(list) = value.get::<gdk::FileList>() else {
            return false;
        };
        let paths: Vec<PathBuf> = list.files().iter().filter_map(|f| f.path()).collect();
        match paths.as_slice() {
            [] => return false,
            [one] => ui.set_file(0, one.clone()),
            [a, b, ..] => {
                ui.files.borrow_mut()[1] = Some(b.clone());
                ui.second_row
                    .set_subtitle(&glib::markup_escape_text(&b.display().to_string()));
                ui.second_switch.set_active(true);
                ui.set_file(0, a.clone());
            }
        }
        true
    });
    win.add_controller(drop);

    if let Some(f) = file {
        ui.set_file(0, f);
    }
    keep_alive(&win, ui);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        let d = b"abc";
        assert_eq!(hash_bytes(d, HashAlgo::Crc32), "352441c2");
        assert_eq!(
            hash_bytes(d, HashAlgo::Md5),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_bytes(d, HashAlgo::Sha1),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_bytes(d, HashAlgo::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(hash_bytes(d, HashAlgo::Sha384).starts_with("cb00753f45a35e8bb5a03d699ac65007"));
        assert!(hash_bytes(d, HashAlgo::Sha512).starts_with("ddaf35a193617abacc417349ae204131"));
        assert_eq!(
            hash_bytes(d, HashAlgo::Sha3_256),
            "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532"
        );
        assert_eq!(
            hash_bytes(d, HashAlgo::Blake3),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
    }

    #[test]
    fn file_matches_bytes_and_progress() {
        let dir = std::env::temp_dir().join(format!("ws-hash-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.bin");
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        for algo in HashAlgo::ALL {
            assert_eq!(
                hash_file(&path, algo).unwrap(),
                hash_bytes(&data, algo),
                "{algo:?}"
            );
        }
        let mut last = (0, 0);
        hash_file_with_progress(&path, HashAlgo::Md5, &AtomicBool::new(false), |d, t| {
            last = (d, t)
        })
        .unwrap();
        assert_eq!(last, (data.len() as u64, data.len() as u64));
        assert!(
            hash_file_with_progress(&path, HashAlgo::Md5, &AtomicBool::new(true), |_, _| {})
                .is_err()
        );
        assert!(hash_file(&dir.join("missing"), HashAlgo::Md5).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_hash("  ABCDEF  file.iso\n"), "abcdef");
        assert_eq!(normalize_hash("0xDEADBEEF"), "deadbeef");
        assert_eq!(normalize_hash(""), "");
    }
}
