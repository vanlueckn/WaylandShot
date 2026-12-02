//! Simple image viewer: zoom, next/previous in the same folder, copy, edit, delete, open folder.

#![allow(dead_code)]

use super::effects::{to_surface, to_texture};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "ico",
];

pub fn is_image(p: &Path) -> bool {
    p.extension()
        .map(|e| IMAGE_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

/// Images in the folder of `path`, sorted by (case-insensitive) name.
pub fn sibling_images(path: &Path) -> Vec<PathBuf> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && is_image(p))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    v
}

struct Viewer {
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    area: gtk::DrawingArea,
    scroller: gtk::ScrolledWindow,
    zoom_label: gtk::Label,
    files: RefCell<Vec<PathBuf>>,
    index: Cell<usize>,
    img: RefCell<Option<RgbaImage>>,
    surface: RefCell<Option<gtk::cairo::ImageSurface>>,
    /// `None` = fit to window.
    zoom: Cell<Option<f64>>,
    on_edit: Option<Box<dyn Fn(PathBuf)>>,
}

impl Viewer {
    fn current(&self) -> Option<PathBuf> {
        self.files.borrow().get(self.index.get()).cloned()
    }

    fn fit_scale(&self) -> f64 {
        let (Some(img), w, h) = (
            self.img.borrow().as_ref().map(|i| i.dimensions()),
            self.scroller.width(),
            self.scroller.height(),
        ) else {
            return 1.0;
        };
        (w as f64 / img.0 as f64)
            .min(h as f64 / img.1 as f64)
            .clamp(0.01, 1.0)
    }

    fn effective_scale(&self) -> f64 {
        self.zoom.get().unwrap_or_else(|| self.fit_scale())
    }

    fn set_zoom(&self, z: Option<f64>) {
        let z = z.map(|z| z.clamp(0.02, 32.0));
        self.zoom.set(z);
        match (z, self.img.borrow().as_ref()) {
            (Some(z), Some(img)) => {
                self.scroller
                    .set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
                self.area
                    .set_content_width((img.width() as f64 * z).round() as i32);
                self.area
                    .set_content_height((img.height() as f64 * z).round() as i32);
            }
            _ => {
                self.scroller
                    .set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
                self.area.set_content_width(1);
                self.area.set_content_height(1);
            }
        }
        self.update_labels();
        self.area.queue_draw();
    }

    fn update_labels(&self) {
        let n = self.files.borrow().len();
        match (self.current(), self.img.borrow().as_ref()) {
            (Some(p), Some(img)) => {
                self.title
                    .set_title(&p.file_name().unwrap_or_default().to_string_lossy());
                self.title.set_subtitle(&format!(
                    "{} / {} · {} × {}",
                    self.index.get() + 1,
                    n,
                    img.width(),
                    img.height()
                ));
            }
            (Some(p), None) => {
                self.title
                    .set_title(&p.file_name().unwrap_or_default().to_string_lossy());
                self.title.set_subtitle("Cannot load image");
            }
            _ => {
                self.title.set_title("Image viewer");
                self.title.set_subtitle("No image");
            }
        }
        let z = if self.zoom.get().is_some() {
            self.effective_scale()
        } else {
            self.fit_scale()
        };
        self.zoom_label.set_text(&format!("{:.0} %", z * 100.0));
    }

    fn load_index(&self, i: usize) {
        let n = self.files.borrow().len();
        if n == 0 {
            *self.img.borrow_mut() = None;
            *self.surface.borrow_mut() = None;
            self.update_labels();
            self.area.queue_draw();
            return;
        }
        self.index.set(i.min(n - 1));
        let img = self
            .current()
            .and_then(|p| image::open(p).ok())
            .map(|i| i.to_rgba8());
        *self.surface.borrow_mut() = img.as_ref().map(to_surface);
        *self.img.borrow_mut() = img;
        self.set_zoom(None);
    }

    fn step(&self, d: isize) {
        let n = self.files.borrow().len() as isize;
        if n == 0 {
            return;
        }
        self.load_index((self.index.get() as isize + d).rem_euclid(n) as usize);
    }

    fn zoom_by(&self, f: f64) {
        self.set_zoom(Some(self.effective_scale() * f));
    }

    fn copy(&self) {
        if let Some(img) = self.img.borrow().as_ref() {
            WidgetExt::display(&self.window)
                .clipboard()
                .set_texture(&to_texture(img));
        }
    }

    fn delete(&self) {
        let Some(p) = self.current() else { return };
        match gio::File::for_path(&p).trash(gio::Cancellable::NONE) {
            Ok(()) => {
                let i = self.index.get();
                self.files.borrow_mut().remove(i);
                self.load_index(i);
            }
            Err(e) => {
                super::host::with(|h| (h.notify)("Delete failed", &e.to_string()));
            }
        }
    }

    fn open_folder(&self) {
        if let Some(p) = self.current() {
            gtk::FileLauncher::new(Some(&gio::File::for_path(p))).open_containing_folder(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            );
        }
    }

    fn edit(&self) {
        if let (Some(cb), Some(p)) = (self.on_edit.as_ref(), self.current()) {
            cb(p);
        }
    }
}

/// Open the image viewer on `path`. `on_edit` is called with the current file when the user
/// clicks "Edit" (the button is hidden when `None`).
pub fn open_image_viewer(
    app: &impl IsA<gtk::Application>,
    path: PathBuf,
    on_edit: Option<Box<dyn Fn(PathBuf)>>,
) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1100)
        .default_height(760)
        .title("Image viewer")
        .build();
    let title = adw::WindowTitle::new("Image viewer", "");
    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&area)
        .hexpand(true)
        .vexpand(true)
        .build();
    let mut files = sibling_images(&path);
    let path = path.canonicalize().unwrap_or(path);
    let index = files
        .iter()
        .position(|p| p.canonicalize().map(|c| c == path).unwrap_or(false))
        .unwrap_or_else(|| {
            files.insert(0, path.clone());
            0
        });
    let has_edit = on_edit.is_some();
    let v = Rc::new(Viewer {
        window: window.clone(),
        title: title.clone(),
        area: area.clone(),
        scroller: scroller.clone(),
        zoom_label: gtk::Label::builder().width_chars(6).build(),
        files: RefCell::new(files),
        index: Cell::new(index),
        img: RefCell::new(None),
        surface: RefCell::new(None),
        zoom: Cell::new(None),
        on_edit,
    });

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    let btn = |icon: &str, tip: &str| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .build()
    };
    let prev = btn("go-previous-symbolic", "Previous (←)");
    let next = btn("go-next-symbolic", "Next (→)");
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    nav.add_css_class("linked");
    nav.append(&prev);
    nav.append(&next);
    header.pack_start(&nav);
    let zout = btn("zoom-out-symbolic", "Zoom out (−)");
    let zfit = btn("zoom-fit-best-symbolic", "Fit (F)");
    let z100 = btn("zoom-original-symbolic", "100 % (0)");
    let zin = btn("zoom-in-symbolic", "Zoom in (+)");
    let zoom_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    zoom_box.add_css_class("linked");
    for b in [&zout, &zfit, &z100, &zin] {
        zoom_box.append(b);
    }
    header.pack_start(&zoom_box);
    header.pack_start(&v.zoom_label);
    let del = btn("user-trash-symbolic", "Move to trash (Delete)");
    let folder = btn("folder-open-symbolic", "Open containing folder");
    let edit = btn("document-edit-symbolic", "Edit (E)");
    edit.set_visible(has_edit);
    let copy = btn("edit-copy-symbolic", "Copy (Ctrl+C)");
    header.pack_end(&del);
    header.pack_end(&folder);
    header.pack_end(&edit);
    header.pack_end(&copy);

    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&scroller));
    window.set_content(Some(&tv));

    area.set_draw_func(glib::clone!(
        #[weak]
        v,
        move |_, cr, w, h| {
            let surf = v.surface.borrow();
            let Some(s) = surf.as_ref() else { return };
            let scale = v.effective_scale();
            let (iw, ih) = (s.width() as f64 * scale, s.height() as f64 * scale);
            let (ox, oy) = (
                ((w as f64 - iw) / 2.0).max(0.0).round(),
                ((h as f64 - ih) / 2.0).max(0.0).round(),
            );
            // checkerboard behind transparent images
            let tile = 8.0;
            cr.set_source_rgb(0.8, 0.8, 0.8);
            cr.rectangle(ox, oy, iw, ih);
            let _ = cr.fill();
            cr.set_source_rgb(0.65, 0.65, 0.65);
            let mut y = 0.0;
            while y < ih {
                let mut x = if ((y / tile) as i64) % 2 == 0 {
                    0.0
                } else {
                    tile
                };
                while x < iw {
                    cr.rectangle(ox + x, oy + y, tile.min(iw - x), tile.min(ih - y));
                    x += tile * 2.0;
                }
                y += tile;
            }
            let _ = cr.fill();
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(s, 0.0, 0.0);
            cr.source().set_filter(if scale >= 2.0 {
                gtk::cairo::Filter::Nearest
            } else {
                gtk::cairo::Filter::Good
            });
            let _ = cr.paint();
        }
    ));
    area.connect_resize(glib::clone!(
        #[weak]
        v,
        move |_, _, _| v.update_labels()
    ));

    prev.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.step(-1)
    ));
    next.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.step(1)
    ));
    zout.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.zoom_by(1.0 / 1.25)
    ));
    zin.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.zoom_by(1.25)
    ));
    zfit.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.set_zoom(None)
    ));
    z100.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.set_zoom(Some(1.0))
    ));
    copy.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.copy()
    ));
    edit.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.edit()
    ));
    del.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.delete()
    ));
    folder.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.open_folder()
    ));

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |c, _, dy| {
            if c.current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
                || v.zoom.get().is_none()
            {
                if dy != 0.0 {
                    v.zoom_by(if dy < 0.0 { 1.1 } else { 1.0 / 1.1 });
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    scroller.add_controller(scroll);

    let click = gtk::GestureClick::new();
    click.connect_pressed(glib::clone!(
        #[weak]
        v,
        move |_, n, _, _| {
            if n == 2 {
                v.set_zoom(if v.zoom.get().is_some() {
                    None
                } else {
                    Some(1.0)
                });
            }
        }
    ));
    area.add_controller(click);

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, k, _, m| {
            let ctrl = m.contains(gdk::ModifierType::CONTROL_MASK);
            match k {
                gdk::Key::Left | gdk::Key::Page_Up | gdk::Key::BackSpace => v.step(-1),
                gdk::Key::Right | gdk::Key::Page_Down | gdk::Key::space => v.step(1),
                gdk::Key::Home => v.load_index(0),
                gdk::Key::End => v.load_index(usize::MAX),
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => v.zoom_by(1.25),
                gdk::Key::minus | gdk::Key::KP_Subtract => v.zoom_by(1.0 / 1.25),
                gdk::Key::_0 | gdk::Key::KP_0 => v.set_zoom(Some(1.0)),
                gdk::Key::f | gdk::Key::F => v.set_zoom(None),
                gdk::Key::c | gdk::Key::C if ctrl => v.copy(),
                gdk::Key::e | gdk::Key::E => v.edit(),
                gdk::Key::Delete => v.delete(),
                gdk::Key::Escape => v.window.close(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    window.add_controller(keys);

    v.load_index(index);
    window.connect_destroy(move |_| {
        let _ = &v;
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siblings_sorted_and_filtered() {
        let dir = std::env::temp_dir().join(format!("ws-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["b.png", "A.jpg", "c.txt", "d.WEBP"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let v = sibling_images(&dir.join("b.png"));
        let names: Vec<String> = v
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["A.jpg", "b.png", "d.WEBP"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
