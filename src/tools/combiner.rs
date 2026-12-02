//! Image combiner (ShareX "Image combiner"): stitch several images side by side or stacked.

#![allow(dead_code)]

use super::effects::{blend_over, resize, to_texture};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Horizontal,
    Vertical,
}

/// Cross-axis alignment (top/left, centre, bottom/right).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Alignment {
    Start,
    #[default]
    Center,
    End,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CombineOptions {
    pub orientation: Orientation,
    pub alignment: Alignment,
    pub spacing: u32,
    /// Outer padding around everything.
    pub padding: u32,
    pub background: [u8; 4],
    /// Scale every image to the same height (horizontal) / width (vertical) — the largest.
    pub auto_fill: bool,
}

impl Default for CombineOptions {
    fn default() -> Self {
        Self {
            orientation: Orientation::Horizontal,
            alignment: Alignment::Center,
            spacing: 0,
            padding: 0,
            background: [0, 0, 0, 0],
            auto_fill: false,
        }
    }
}

/// Positions (x, y, w, h) of each image and the canvas size, given the input sizes.
pub fn layout(
    sizes: &[(u32, u32)],
    opts: &CombineOptions,
) -> (Vec<(u32, u32, u32, u32)>, (u32, u32)) {
    let horizontal = opts.orientation == Orientation::Horizontal;
    // size of each image along the cross axis after auto-fill
    let cross_max = sizes
        .iter()
        .map(|&(w, h)| if horizontal { h } else { w })
        .max()
        .unwrap_or(0);
    let scaled: Vec<(u32, u32)> = sizes
        .iter()
        .map(|&(w, h)| {
            if !opts.auto_fill || w == 0 || h == 0 {
                return (w, h);
            }
            if horizontal {
                (
                    ((w as u64 * cross_max as u64 + h as u64 / 2) / h as u64).max(1) as u32,
                    cross_max,
                )
            } else {
                (
                    cross_max,
                    ((h as u64 * cross_max as u64 + w as u64 / 2) / w as u64).max(1) as u32,
                )
            }
        })
        .collect();
    let p = opts.padding;
    let mut pos = p;
    let mut rects = Vec::with_capacity(scaled.len());
    for (i, &(w, h)) in scaled.iter().enumerate() {
        if i > 0 {
            pos += opts.spacing;
        }
        let (main, cross) = if horizontal { (w, h) } else { (h, w) };
        let off = match opts.alignment {
            Alignment::Start => 0,
            Alignment::Center => (cross_max - cross) / 2,
            Alignment::End => cross_max - cross,
        };
        rects.push(if horizontal {
            (pos, p + off, w, h)
        } else {
            (p + off, pos, w, h)
        });
        pos += main;
    }
    let main_total = pos + p;
    let size = if horizontal {
        (main_total, cross_max + 2 * p)
    } else {
        (cross_max + 2 * p, main_total)
    };
    (rects, (size.0.max(1), size.1.max(1)))
}

/// Combine images into one.
pub fn combine(imgs: &[RgbaImage], opts: &CombineOptions) -> RgbaImage {
    let sizes: Vec<(u32, u32)> = imgs.iter().map(|i| i.dimensions()).collect();
    let (rects, (w, h)) = layout(&sizes, opts);
    let mut out = RgbaImage::from_pixel(w, h, Rgba(opts.background));
    for (img, &(x, y, rw, rh)) in imgs.iter().zip(&rects) {
        if (rw, rh) == img.dimensions() {
            blend_over(&mut out, img, x as i64, y as i64, 1.0);
        } else {
            blend_over(&mut out, &resize(img, rw, rh), x as i64, y as i64, 1.0);
        }
    }
    out
}

struct Ui {
    window: adw::ApplicationWindow,
    files: RefCell<Vec<(PathBuf, RgbaImage)>>,
    opts: RefCell<CombineOptions>,
    list: gtk::ListBox,
    picture: gtk::Picture,
    status: gtk::Label,
}

/// Open the combiner window with an initial list of files.
pub fn open_combiner(app: &impl IsA<gtk::Application>, files: Vec<PathBuf>) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Image combiner")
        .default_width(1000)
        .default_height(680)
        .build();
    let ui = Rc::new(Ui {
        window: window.clone(),
        files: RefCell::new(Vec::new()),
        opts: RefCell::new(CombineOptions::default()),
        list: gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build(),
        picture: gtk::Picture::builder()
            .can_shrink(true)
            .hexpand(true)
            .vexpand(true)
            .build(),
        status: gtk::Label::builder()
            .css_classes(["dim-label", "caption"])
            .xalign(0.0)
            .build(),
    });
    add_files(&ui, files);

    let header = adw::HeaderBar::new();
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add images")
        .build();
    header.pack_start(&add);
    let process = gtk::Button::builder()
        .label("Process")
        .tooltip_text("Run the after-capture tasks on the result")
        .css_classes(["suggested-action"])
        .build();
    let save = gtk::Button::builder().label("Save as…").build();
    header.pack_end(&process);
    header.pack_end(&save);

    // options
    let orient = gtk::DropDown::from_strings(&["Horizontal", "Vertical"]);
    let align = gtk::DropDown::from_strings(&["Top / Left", "Center", "Bottom / Right"]);
    align.set_selected(1);
    let spacing = gtk::SpinButton::with_range(0.0, 2000.0, 1.0);
    let padding = gtk::SpinButton::with_range(0.0, 2000.0, 1.0);
    let bg =
        gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(true).build()));
    bg.set_rgba(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
    let autofill = gtk::Switch::builder().halign(gtk::Align::Start).build();
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(10)
        .build();
    for (i, (l, w)) in [
        ("Orientation", orient.upcast_ref::<gtk::Widget>()),
        ("Alignment", align.upcast_ref()),
        ("Spacing", spacing.upcast_ref()),
        ("Padding", padding.upcast_ref()),
        ("Background", bg.upcast_ref()),
        ("Auto fill", autofill.upcast_ref()),
    ]
    .into_iter()
    .enumerate()
    {
        grid.attach(
            &gtk::Label::builder().label(l).xalign(0.0).build(),
            0,
            i as i32,
            1,
            1,
        );
        grid.attach(w, 1, i as i32, 1, 1);
    }
    let left = gtk::Box::new(gtk::Orientation::Vertical, 10);
    left.set_margin_start(10);
    left.set_margin_end(10);
    left.set_margin_top(10);
    left.set_margin_bottom(10);
    left.append(
        &gtk::ScrolledWindow::builder()
            .child(&ui.list)
            .vexpand(true)
            .min_content_width(300)
            .build(),
    );
    left.append(&grid);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 4);
    right.set_margin_top(10);
    right.set_margin_end(10);
    right.set_margin_bottom(10);
    right.append(&gtk::Frame::builder().child(&ui.picture).build());
    right.append(&ui.status);

    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&left);
    body.append(&right);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&body));
    window.set_content(Some(&tv));

    let changed = {
        let ui = Rc::downgrade(&ui);
        let (orient, align, spacing, padding, bg, autofill) = (
            orient.clone(),
            align.clone(),
            spacing.clone(),
            padding.clone(),
            bg.clone(),
            autofill.clone(),
        );
        move || {
            let Some(ui) = ui.upgrade() else { return };
            let c = bg.rgba();
            let q = |f: f32| (f * 255.0).round() as u8;
            *ui.opts.borrow_mut() = CombineOptions {
                orientation: if orient.selected() == 1 {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                },
                alignment: match align.selected() {
                    0 => Alignment::Start,
                    2 => Alignment::End,
                    _ => Alignment::Center,
                },
                spacing: spacing.value() as u32,
                padding: padding.value() as u32,
                background: [q(c.red()), q(c.green()), q(c.blue()), q(c.alpha())],
                auto_fill: autofill.is_active(),
            };
            update_preview(&ui);
        }
    };
    let changed = Rc::new(changed);
    let c = changed.clone();
    orient.connect_selected_notify(move |_| c());
    let c = changed.clone();
    align.connect_selected_notify(move |_| c());
    let c = changed.clone();
    spacing.connect_value_changed(move |_| c());
    let c = changed.clone();
    padding.connect_value_changed(move |_| c());
    let c = changed.clone();
    bg.connect_rgba_notify(move |_| c());
    let c = changed.clone();
    autofill.connect_active_notify(move |_| c());

    add.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Images"));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dlg = gtk::FileDialog::builder()
                .title("Add images")
                .filters(&filters)
                .build();
            dlg.open_multiple(
                Some(&ui.window),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    ui,
                    move |r| {
                        if let Ok(list) = r {
                            let paths: Vec<PathBuf> = (0..list.n_items())
                                .filter_map(|i| {
                                    list.item(i)
                                        .and_downcast::<gio::File>()
                                        .and_then(|f| f.path())
                                })
                                .collect();
                            add_files(&ui, paths);
                        }
                    }
                ),
            );
        }
    ));
    save.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if ui.files.borrow().is_empty() {
                return;
            }
            let dlg = gtk::FileDialog::builder()
                .title("Save combined image")
                .initial_name("combined.png")
                .build();
            dlg.save(
                Some(&ui.window),
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    ui,
                    move |r| {
                        if let Some(path) = r.ok().and_then(|f| f.path()) {
                            let img = result(&ui);
                            match img.save(&path) {
                                Ok(()) => ui.status.set_text(&format!("Saved {}", path.display())),
                                Err(e) => ui.status.set_text(&format!("Save failed: {e}")),
                            }
                        }
                    }
                ),
            );
        }
    ));
    process.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if ui.files.borrow().is_empty() {
                return;
            }
            let img = result(&ui);
            super::host::with(|h| (h.process_image)(img));
            ui.window.close();
        }
    ));

    rebuild_list(&ui);
    // keep the state alive as long as the window exists
    window.connect_destroy(move |_| {
        let _ = &ui;
    });
    window.present();
}

fn result(ui: &Ui) -> RgbaImage {
    let imgs: Vec<RgbaImage> = ui.files.borrow().iter().map(|(_, i)| i.clone()).collect();
    combine(&imgs, &ui.opts.borrow())
}

fn add_files(ui: &Rc<Ui>, paths: Vec<PathBuf>) {
    let mut errors = Vec::new();
    for p in paths {
        match image::open(&p) {
            Ok(i) => ui.files.borrow_mut().push((p, i.to_rgba8())),
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    rebuild_list(ui);
    if !errors.is_empty() {
        ui.status.set_text(&errors.join("; "));
    }
}

fn rebuild_list(ui: &Rc<Ui>) {
    ui.list.remove_all();
    let n = ui.files.borrow().len();
    for (i, (path, img)) in ui.files.borrow().iter().enumerate() {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(
                &path.file_name().unwrap_or_default().to_string_lossy(),
            ))
            .subtitle(format!("{} × {}", img.width(), img.height()))
            .build();
        let thumb =
            gtk::Picture::for_paintable(&to_texture(&super::thumbnailer::thumbnail(img, 48, 48)));
        thumb.set_size_request(48, 48);
        row.add_prefix(&thumb);
        let mk = |icon: &str,
                  tip: &str,
                  sensitive: bool,
                  f: Box<dyn Fn(&mut Vec<(PathBuf, RgbaImage)>)>| {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(sensitive)
                .build();
            b.connect_clicked(glib::clone!(
                #[weak]
                ui,
                move |_| {
                    f(&mut ui.files.borrow_mut());
                    rebuild_list(&ui);
                }
            ));
            b
        };
        row.add_suffix(&mk(
            "go-up-symbolic",
            "Move up",
            i > 0,
            Box::new(move |v| v.swap(i, i - 1)),
        ));
        row.add_suffix(&mk(
            "go-down-symbolic",
            "Move down",
            i + 1 < n,
            Box::new(move |v| v.swap(i, i + 1)),
        ));
        row.add_suffix(&mk(
            "list-remove-symbolic",
            "Remove",
            true,
            Box::new(move |v| {
                v.remove(i);
            }),
        ));

        // drag-and-drop reordering
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(&(i as u32).to_value()))
        });
        row.add_controller(drag);
        let drop = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
        drop.connect_drop(glib::clone!(
            #[weak]
            ui,
            #[upgrade_or]
            false,
            move |_, v, _, _| {
                let Ok(from) = v.get::<u32>() else {
                    return false;
                };
                let from = from as usize;
                {
                    let mut f = ui.files.borrow_mut();
                    if from >= f.len() || from == i {
                        return false;
                    }
                    let item = f.remove(from);
                    let at = i.min(f.len());
                    f.insert(at, item);
                }
                rebuild_list(&ui);
                true
            }
        ));
        row.add_controller(drop);
        ui.list.append(&row);
    }
    ui.list.set_placeholder(Some(
        &gtk::Label::builder()
            .label("No images. Use + to add some.")
            .css_classes(["dim-label"])
            .margin_top(12)
            .margin_bottom(12)
            .build(),
    ));
    update_preview(ui);
}

fn update_preview(ui: &Rc<Ui>) {
    if ui.files.borrow().is_empty() {
        ui.picture.set_paintable(None::<&gdk::Paintable>);
        return;
    }
    let img = result(ui);
    ui.status.set_text(&format!(
        "{} images · result {} × {} px",
        ui.files.borrow().len(),
        img.width(),
        img.height()
    ));
    ui.picture.set_paintable(Some(&to_texture(&img)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_layout_center() {
        let opts = CombineOptions {
            spacing: 5,
            ..Default::default()
        };
        let (rects, size) = layout(&[(10, 20), (30, 10)], &opts);
        assert_eq!(size, (45, 20));
        assert_eq!(rects, vec![(0, 0, 10, 20), (15, 5, 30, 10)]);
    }

    #[test]
    fn vertical_layout_end_padding() {
        let opts = CombineOptions {
            orientation: Orientation::Vertical,
            alignment: Alignment::End,
            padding: 2,
            spacing: 1,
            ..Default::default()
        };
        let (rects, size) = layout(&[(10, 20), (30, 10)], &opts);
        assert_eq!(size, (34, 35));
        assert_eq!(rects, vec![(22, 2, 10, 20), (2, 23, 30, 10)]);
    }

    #[test]
    fn auto_fill_scales() {
        let opts = CombineOptions {
            auto_fill: true,
            ..Default::default()
        };
        let (rects, size) = layout(&[(10, 20), (30, 10)], &opts);
        assert_eq!(rects[1], (10, 0, 60, 20));
        assert_eq!(size, (70, 20));
    }

    #[test]
    fn combine_pixels() {
        let a = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
        let b = RgbaImage::from_pixel(2, 1, Rgba([0, 255, 0, 255]));
        let opts = CombineOptions {
            background: [0, 0, 255, 255],
            alignment: Alignment::Start,
            ..Default::default()
        };
        let o = combine(&[a, b], &opts);
        assert_eq!(o.dimensions(), (4, 2));
        assert_eq!(o.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(o.get_pixel(2, 0).0, [0, 255, 0, 255]);
        assert_eq!(o.get_pixel(2, 1).0, [0, 0, 255, 255]);
    }
}
