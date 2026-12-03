#![allow(dead_code)]
//! Directory indexer (ShareX "Directory indexer"): renders a folder tree as Text/HTML/XML/JSON.

use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexFormat {
    #[default]
    Text,
    Html,
    Xml,
    Json,
}

impl IndexFormat {
    pub const ALL: [IndexFormat; 4] = [
        IndexFormat::Text,
        IndexFormat::Html,
        IndexFormat::Xml,
        IndexFormat::Json,
    ];

    pub fn label(self) -> &'static str {
        match self {
            IndexFormat::Text => "Text",
            IndexFormat::Html => "HTML",
            IndexFormat::Xml => "XML",
            IndexFormat::Json => "JSON",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            IndexFormat::Text => "txt",
            IndexFormat::Html => "html",
            IndexFormat::Xml => "xml",
            IndexFormat::Json => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexSettings {
    pub format: IndexFormat,
    /// Maximum folder depth to descend into (0 = unlimited).
    pub max_depth: usize,
    pub skip_hidden: bool,
    pub show_sizes: bool,
    pub show_file_counts: bool,
    pub folders_first: bool,
}

impl Default for IndexSettings {
    fn default() -> Self {
        Self {
            format: IndexFormat::Text,
            max_depth: 0,
            skip_hidden: true,
            show_sizes: true,
            show_file_counts: true,
            folders_first: true,
        }
    }
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    is_dir: bool,
    /// File size, or total size of the (indexed) contents for folders.
    size: u64,
    /// Number of files (recursive, within the indexed depth) for folders.
    files: u64,
    children: Vec<Node>,
}

/// Recursively list `path`; stops early (with a partial tree) once `cancel` is set.
fn scan(path: &Path, name: String, depth: usize, s: &IndexSettings, cancel: &AtomicBool) -> Node {
    let mut node = Node {
        name,
        is_dir: true,
        size: 0,
        files: 0,
        children: Vec::new(),
    };
    if s.max_depth != 0 && depth >= s.max_depth {
        return node;
    }
    let Ok(rd) = std::fs::read_dir(path) else {
        return node;
    };
    for entry in rd.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if s.skip_hidden && name.starts_with('.') {
            continue;
        }
        // Don't follow symlinks (avoids loops); a symlinked folder is listed as an entry.
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            let child = scan(&entry.path(), name, depth + 1, s, cancel);
            node.size += child.size;
            node.files += child.files;
            node.children.push(child);
        } else {
            node.size += meta.len();
            node.files += 1;
            node.children.push(Node {
                name,
                is_dir: false,
                size: meta.len(),
                files: 0,
                children: Vec::new(),
            });
        }
    }
    node.children.sort_by(|a, b| {
        let key = |n: &Node| (s.folders_first && !n.is_dir, n.name.to_lowercase());
        key(a).cmp(&key(b))
    });
    node
}

/// Human readable byte size (binary units).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    format!("{v:.1} {}", UNITS[u])
}

fn info(n: &Node, s: &IndexSettings) -> String {
    let mut parts = Vec::new();
    if n.is_dir && s.show_file_counts {
        parts.push(if n.files == 1 {
            "1 file".to_string()
        } else {
            format!("{} files", n.files)
        });
    }
    if s.show_sizes {
        parts.push(format_size(n.size));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

fn esc_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // not allowed in XML 1.0 at all (not even as character references)
            '\t' | '\n' | '\r' => out.push(c),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}

fn render_text(n: &Node, prefix: &str, s: &IndexSettings, out: &mut String) {
    let count = n.children.len();
    for (i, c) in n.children.iter().enumerate() {
        let last = i + 1 == count;
        let slash = if c.is_dir { "/" } else { "" };
        let _ = writeln!(
            out,
            "{prefix}{}{}{slash}{}",
            if last { "└── " } else { "├── " },
            c.name,
            info(c, s)
        );
        if c.is_dir {
            render_text(
                c,
                &format!("{prefix}{}", if last { "    " } else { "│   " }),
                s,
                out,
            );
        }
    }
}

fn render_html(n: &Node, s: &IndexSettings, indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    let _ = writeln!(out, "{pad}<ul>");
    for c in &n.children {
        let meta = info(c, s);
        let meta = if meta.is_empty() {
            String::new()
        } else {
            format!(" <span class=\"info\">{}</span>", esc_xml(meta.trim()))
        };
        if c.is_dir {
            let _ = writeln!(
                out,
                "{pad}  <li class=\"folder\"><span class=\"name\">{}/</span>{meta}",
                esc_xml(&c.name)
            );
            if !c.children.is_empty() {
                render_html(c, s, indent + 2, out);
            }
            let _ = writeln!(out, "{pad}  </li>");
        } else {
            let _ = writeln!(
                out,
                "{pad}  <li class=\"file\"><span class=\"name\">{}</span>{meta}</li>",
                esc_xml(&c.name)
            );
        }
    }
    let _ = writeln!(out, "{pad}</ul>");
}

fn xml_attrs(n: &Node, s: &IndexSettings) -> String {
    let mut a = format!(" name=\"{}\"", esc_xml(&n.name));
    if s.show_sizes {
        let _ = write!(a, " size=\"{}\"", n.size);
    }
    if n.is_dir && s.show_file_counts {
        let _ = write!(a, " files=\"{}\"", n.files);
    }
    a
}

fn render_xml(n: &Node, s: &IndexSettings, indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    if !n.is_dir {
        let _ = writeln!(out, "{pad}<file{} />", xml_attrs(n, s));
    } else if n.children.is_empty() {
        let _ = writeln!(out, "{pad}<folder{} />", xml_attrs(n, s));
    } else {
        let _ = writeln!(out, "{pad}<folder{}>", xml_attrs(n, s));
        for c in &n.children {
            render_xml(c, s, indent + 1, out);
        }
        let _ = writeln!(out, "{pad}</folder>");
    }
}

fn to_json(n: &Node, s: &IndexSettings) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("name".into(), n.name.clone().into());
    m.insert(
        "type".into(),
        if n.is_dir { "folder" } else { "file" }.into(),
    );
    if s.show_sizes {
        m.insert("size".into(), n.size.into());
    }
    if n.is_dir {
        if s.show_file_counts {
            m.insert("files".into(), n.files.into());
        }
        m.insert(
            "children".into(),
            serde_json::Value::Array(n.children.iter().map(|c| to_json(c, s)).collect()),
        );
    }
    serde_json::Value::Object(m)
}

/// Index `folder` and render the tree in the configured format.
pub fn index(folder: &Path, settings: &IndexSettings) -> String {
    index_cancellable(folder, settings, &AtomicBool::new(false)).unwrap_or_default()
}

/// Like [`index`], but gives up (returning `None`) once `cancel` is set.
pub fn index_cancellable(
    folder: &Path,
    settings: &IndexSettings,
    cancel: &AtomicBool,
) -> Option<String> {
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string());
    let root = scan(folder, name, 0, settings, cancel);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut out = String::new();
    match settings.format {
        IndexFormat::Text => {
            let _ = writeln!(out, "{}/{}", root.name, info(&root, settings));
            render_text(&root, "", settings, &mut out);
        }
        IndexFormat::Html => {
            let title = esc_xml(&root.name);
            let _ = write!(
                out,
                "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>Index of {title}</title>\n\
                 <style>\nbody {{ font-family: sans-serif; }}\nul {{ list-style: none; padding-left: 1.2em; }}\n\
                 li.folder > .name {{ font-weight: bold; }}\n.info {{ color: #888; font-size: 0.9em; }}\n</style>\n\
                 </head>\n<body>\n<h1>{title}/</h1>\n"
            );
            let meta = info(&root, settings);
            if !meta.is_empty() {
                let _ = writeln!(out, "<p class=\"info\">{}</p>", esc_xml(meta.trim()));
            }
            render_html(&root, settings, 0, &mut out);
            out.push_str("</body>\n</html>\n");
        }
        IndexFormat::Xml => {
            out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            render_xml(&root, settings, 0, &mut out);
        }
        IndexFormat::Json => {
            out = serde_json::to_string_pretty(&to_json(&root, settings)).unwrap_or_default();
            out.push('\n');
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

struct Ui {
    win: glib::WeakRef<adw::ApplicationWindow>,
    toasts: adw::ToastOverlay,
    folder_row: adw::ActionRow,
    format: adw::ComboRow,
    depth: adw::SpinRow,
    skip_hidden: adw::SwitchRow,
    sizes: adw::SwitchRow,
    counts: adw::SwitchRow,
    folders_first: adw::SwitchRow,
    buffer: gtk::TextBuffer,
    spinner: gtk::Spinner,
    folder: RefCell<Option<PathBuf>>,
    generation: Cell<u64>,
    /// Cancel flag of the scan in progress; set when a new scan starts or the window closes.
    cancel: RefCell<Option<Arc<AtomicBool>>>,
}

impl Ui {
    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(msg));
    }

    fn settings(&self) -> IndexSettings {
        IndexSettings {
            format: IndexFormat::ALL
                .get(self.format.selected() as usize)
                .copied()
                .unwrap_or_default(),
            max_depth: self.depth.value().max(0.0) as usize,
            skip_hidden: self.skip_hidden.is_active(),
            show_sizes: self.sizes.is_active(),
            show_file_counts: self.counts.is_active(),
            folders_first: self.folders_first.is_active(),
        }
    }

    fn text(&self) -> String {
        let (s, e) = self.buffer.bounds();
        self.buffer.text(&s, &e, false).to_string()
    }

    fn set_folder(self: &Rc<Self>, path: PathBuf) {
        self.folder_row
            .set_subtitle(&glib::markup_escape_text(&path.display().to_string()));
        *self.folder.borrow_mut() = Some(path);
        self.run();
    }

    fn choose(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title("Choose folder").build();
        let w = Rc::downgrade(self);
        dialog.select_folder(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |res| {
                if let (Some(ui), Some(p)) = (w.upgrade(), res.ok().and_then(|f| f.path())) {
                    ui.set_folder(p);
                }
            },
        );
    }

    fn cancel_scan(&self) {
        if let Some(c) = self.cancel.borrow_mut().take() {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn run(self: &Rc<Self>) {
        let Some(folder) = self.folder.borrow().clone() else {
            return;
        };
        let settings = self.settings();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        // only the newest scan is useful; stop the previous one instead of letting them pile up
        self.cancel_scan();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());
        self.spinner.set_visible(true);
        self.spinner.set_spinning(true);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            if let Some(text) = index_cancellable(&folder, &settings, &cancel) {
                let _ = tx.send_blocking(text);
            }
        });
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(text) = rx.recv().await else { return };
            let Some(ui) = w.upgrade() else { return };
            if ui.generation.get() != generation {
                return;
            }
            ui.cancel.borrow_mut().take();
            ui.spinner.set_spinning(false);
            ui.spinner.set_visible(false);
            ui.buffer.set_text(&text);
        });
    }

    fn save(self: &Rc<Self>) {
        let text = self.text();
        if text.is_empty() {
            self.toast("Nothing to save");
            return;
        }
        let ext = self.settings().format.extension();
        let dialog = gtk::FileDialog::builder()
            .title("Save index")
            .initial_name(format!("index.{ext}"))
            .build();
        let w = Rc::downgrade(self);
        dialog.save(
            self.win.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |res| {
                let Some(ui) = w.upgrade() else { return };
                let Some(path) = res.ok().and_then(|f| f.path()) else {
                    return;
                };
                match std::fs::write(&path, text) {
                    Ok(()) => ui.toast(&format!("Saved {}", path.display())),
                    Err(e) => ui.toast(&format!("Save failed: {e}")),
                }
            },
        );
    }
}

fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name(icon)
        .label(label)
        .build();
    gtk::Button::builder().child(&content).build()
}

/// Open the directory indexer, optionally indexing `folder` immediately.
pub fn open_indexer(app: &adw::Application, folder: Option<PathBuf>) {
    let header = adw::HeaderBar::new();
    let toasts = adw::ToastOverlay::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Directory Indexer")
        .default_width(900)
        .default_height(640)
        .content(&view)
        .build();
    let spinner = gtk::Spinner::builder().visible(false).build();
    header.pack_end(&spinner);

    let folder_row = adw::ActionRow::builder()
        .title("Folder")
        .subtitle("Choose a folder")
        .subtitle_selectable(true)
        .build();
    let choose = gtk::Button::builder()
        .label("Choose…")
        .valign(gtk::Align::Center)
        .build();
    folder_row.add_suffix(&choose);
    let labels: Vec<&str> = IndexFormat::ALL.iter().map(|f| f.label()).collect();
    let format = adw::ComboRow::builder()
        .title("Output format")
        .model(&gtk::StringList::new(&labels))
        .build();
    let depth = adw::SpinRow::builder()
        .title("Max depth")
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 100.0, 1.0, 5.0, 0.0))
        .build();
    super::zero_means(&depth, "Unlimited");
    let d = IndexSettings::default();
    let skip_hidden = adw::SwitchRow::builder()
        .title("Skip hidden files")
        .active(d.skip_hidden)
        .build();
    let sizes = adw::SwitchRow::builder()
        .title("Show sizes")
        .active(d.show_sizes)
        .build();
    let counts = adw::SwitchRow::builder()
        .title("Show file counts")
        .active(d.show_file_counts)
        .build();
    let folders_first = adw::SwitchRow::builder()
        .title("Folders first")
        .active(d.folders_first)
        .build();
    let group = adw::PreferencesGroup::new();
    group.add(&folder_row);
    group.add(&format);
    group.add(&depth);
    group.add(&skip_hidden);
    group.add(&sizes);
    group.add(&counts);
    group.add(&folders_first);
    let side = gtk::ScrolledWindow::builder()
        .child(&group)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .width_request(320)
        .build();

    let buffer = gtk::TextBuffer::new(None);
    let tv = gtk::TextView::builder()
        .buffer(&buffer)
        .monospace(true)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let out_scroll = gtk::ScrolledWindow::builder()
        .child(&tv)
        .hexpand(true)
        .vexpand(true)
        .build();
    let frame = gtk::Frame::new(None);
    frame.set_child(Some(&out_scroll));
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&side);
    content.append(&frame);
    toasts.set_child(Some(&content));

    // The main action sits in the header bar, like in the other tools; the bottom bar holds
    // what you can do with the result.
    let refresh = gtk::Button::with_label("Index");
    refresh.add_css_class("suggested-action");
    header.pack_end(&refresh);
    // Nothing to index until a folder is chosen.
    refresh.set_sensitive(false);
    {
        let refresh = refresh.downgrade();
        folder_row.connect_subtitle_notify(move |_| {
            if let Some(r) = refresh.upgrade() {
                r.set_sensitive(true);
            }
        });
    }
    let save = icon_button("document-save-symbolic", "Save…");
    let copy = icon_button("edit-copy-symbolic", "Copy");
    let upload = icon_button("document-send-symbolic", "Upload");
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_halign(gtk::Align::End);
    bar.set_margin_top(6);
    bar.set_margin_bottom(6);
    bar.set_margin_end(12);
    for b in [&save, &copy, &upload] {
        bar.append(b);
    }
    view.add_bottom_bar(&bar);
    // Saving, copying or uploading needs an index first.
    let set_output_actions = {
        let (save, copy, upload) = (save.downgrade(), copy.downgrade(), upload.downgrade());
        move |has: bool| {
            for b in [&save, &copy, &upload] {
                if let Some(b) = b.upgrade() {
                    b.set_sensitive(has);
                }
            }
        }
    };
    set_output_actions(false);
    buffer.connect_changed(move |b| set_output_actions(b.char_count() > 0));

    let ui = Rc::new(Ui {
        win: win.downgrade(),
        toasts: toasts.clone(),
        folder_row,
        format: format.clone(),
        depth: depth.clone(),
        skip_hidden: skip_hidden.clone(),
        sizes: sizes.clone(),
        counts: counts.clone(),
        folders_first: folders_first.clone(),
        buffer,
        spinner,
        folder: RefCell::new(None),
        generation: Cell::new(0),
        cancel: RefCell::new(None),
    });
    let weak: Weak<Ui> = Rc::downgrade(&ui);

    let w = weak.clone();
    choose.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.choose();
        }
    });
    let w = weak.clone();
    refresh.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.run();
        }
    });
    let w = weak.clone();
    save.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.save();
        }
    });
    let w = weak.clone();
    copy.connect_clicked(move |_| {
        if let Some(ui) = w.upgrade() {
            ui.toasts.clipboard().set_text(&ui.text());
            ui.toast("Index copied");
        }
    });
    let w = weak.clone();
    upload.connect_clicked(move |_| {
        let Some(ui) = w.upgrade() else { return };
        let text = ui.text();
        if text.is_empty() {
            ui.toast("Nothing to upload");
        } else if crate::tools::host::with(|h| (h.upload_text)(text)).is_none() {
            ui.toast("Uploading is not available");
        }
    });
    // Re-index whenever an option changes.
    let rerun = {
        let w = weak.clone();
        move || {
            if let Some(ui) = w.upgrade() {
                ui.run();
            }
        }
    };
    let r = rerun.clone();
    format.connect_selected_notify(move |_| r());
    let r = rerun.clone();
    depth.connect_value_notify(move |_| r());
    for row in [&skip_hidden, &sizes, &counts, &folders_first] {
        let r = rerun.clone();
        row.connect_active_notify(move |_| r());
    }

    if let Some(f) = folder {
        ui.set_folder(f);
    }
    // keep the state alive with the window; stop a running scan when it goes away
    win.connect_destroy(move |_| ui.cancel_scan());
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ws-indexer-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub/deep")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::write(dir.join("b.txt"), "12345").unwrap();
        std::fs::write(dir.join("a&<.txt"), "1").unwrap();
        std::fs::write(dir.join("sub/c.bin"), vec![0u8; 2048]).unwrap();
        std::fs::write(dir.join("sub/deep/d"), "").unwrap();
        std::fs::write(dir.join(".hidden/x"), "xx").unwrap();
        dir
    }

    #[test]
    fn all_formats() {
        let dir = fixture();
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let mut s = IndexSettings::default();

        let text = index(&dir, &s);
        let expected = format!(
            "{name}/ (4 files, 2.0 KiB)\n\
             ├── sub/ (2 files, 2.0 KiB)\n\
             │   ├── deep/ (1 file, 0 B)\n\
             │   │   └── d (0 B)\n\
             │   └── c.bin (2.0 KiB)\n\
             ├── a&<.txt (1 B)\n\
             └── b.txt (5 B)\n"
        );
        assert_eq!(text, expected);

        s.max_depth = 1;
        s.show_sizes = false;
        s.show_file_counts = false;
        s.skip_hidden = false;
        let text = index(&dir, &s);
        assert_eq!(
            text,
            format!("{name}/\n├── .hidden/\n├── sub/\n├── a&<.txt\n└── b.txt\n")
        );

        let s = IndexSettings {
            format: IndexFormat::Json,
            ..Default::default()
        };
        let v: serde_json::Value = serde_json::from_str(&index(&dir, &s)).unwrap();
        assert_eq!(v["files"], 4);
        assert_eq!(v["size"], 2054);
        assert_eq!(v["children"][0]["name"], "sub");
        assert_eq!(v["children"][0]["children"][0]["children"][0]["name"], "d");

        let s = IndexSettings {
            format: IndexFormat::Xml,
            ..Default::default()
        };
        let xml = index(&dir, &s);
        assert!(xml.starts_with("<?xml"));
        assert!(xml.contains("<file name=\"a&amp;&lt;.txt\" size=\"1\" />"));
        assert!(xml.contains("<folder name=\"deep\" size=\"0\" files=\"1\">"));
        assert!(xml.trim_end().ends_with("</folder>"));

        let s = IndexSettings {
            format: IndexFormat::Html,
            ..Default::default()
        };
        let html = index(&dir, &s);
        assert!(html.contains("<span class=\"name\">a&amp;&lt;.txt</span>"));
        assert!(html.contains("<li class=\"folder\"><span class=\"name\">sub/</span>"));
        assert!(!html.contains(".hidden"));
        assert_eq!(html.matches("<ul>").count(), html.matches("</ul>").count());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn xml_escaping() {
        assert_eq!(esc_xml("a&<>\"'"), "a&amp;&lt;&gt;&quot;&#39;");
        assert_eq!(esc_xml("t\tn\nr\r"), "t\tn\nr\r");
        assert_eq!(
            esc_xml("x\u{1}y\u{1f}z\u{0}"),
            "x\u{fffd}y\u{fffd}z\u{fffd}"
        );
        assert_eq!(esc_xml("ü€😀"), "ü€😀");
    }

    #[test]
    fn cancelled_index_returns_none() {
        let dir = std::env::temp_dir();
        let cancel = AtomicBool::new(true);
        assert!(index_cancellable(&dir, &IndexSettings::default(), &cancel).is_none());
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }
}
