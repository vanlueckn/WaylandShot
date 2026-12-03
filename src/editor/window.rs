//! The editor window: layout, canvas interaction, keyboard handling and editing operations.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::cairo::{self, ImageSurface};
use gtk::{gdk, gio, glib};
use image::RgbaImage;

use super::EditorOutcome;
use super::history::{Document, History};
use super::render::{self, Bgra};
use super::shapes::{Color, Handle, InsertedImage, Point, Rect, Shape, ShapeKind};
use super::tools::{EditorConfig, Tool};
use super::{io, sidebar};

mod selftest;

/// Empty space around the image inside the canvas (logical px), so handles stay reachable.
pub const MARGIN: f64 = 24.0;
/// Handle half-size / pick radius in logical px.
const HANDLE: f64 = 4.5;
const PICK: f64 = 8.0;
const ZOOM_STEPS: &[f64] = &[
    0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0,
    32.0,
];
const ACCENT: (f64, f64, f64) = (0.21, 0.52, 0.89);
/// Memory the undo history may hold in image buffers before old steps are dropped.
const HISTORY_BYTES: usize = 1 << 30;

pub enum Drag {
    None,
    Create {
        id: u64,
    },
    Move {
        id: u64,
        start: Point,
        orig: Box<Shape>,
    },
    Resize {
        id: u64,
        handle: Handle,
        orig: Box<Shape>,
    },
    CropNew {
        anchor: Point,
    },
    CropMove {
        start: Point,
        orig: Rect,
    },
    CropResize {
        handle: Handle,
        orig: Rect,
    },
}

pub struct State {
    pub doc: Document,
    pub history: History<Document>,
    pub cfg: EditorConfig,
    pub tool: Tool,
    pub selected: Option<u64>,
    pub hover: Option<u64>,
    pub drag: Drag,
    /// Device pixels per image pixel.
    pub zoom: f64,
    pub cache: Option<ImageSurface>,
    /// Converted base image. The `Weak` keeps the allocation (not the pixels) alive, so its
    /// address cannot be reused by a new base image while cached.
    base_cache: Option<(Weak<RgbaImage>, Bgra)>,
    /// Render of the shapes below the one being dragged: `(first index not included, pixels)`.
    prefix: Option<(usize, Bgra)>,
    pub crop: Option<Rect>,
    pub file_path: Option<PathBuf>,
    pub saved_rev: u64,
    rev_counter: u64,
    next_id: u64,
    /// Shape whose style is being edited from the sidebar (one undo step per session).
    style_session: Option<u64>,
    pub editing_text: Option<u64>,
    pub finished: bool,
    initial_fit: bool,
}

impl State {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Snapshot the document before a modification.
    pub fn begin_change(&mut self) {
        self.history.push(self.doc.clone());
        self.rev_counter += 1;
        self.doc.rev = self.rev_counter;
        self.style_session = None;
    }

    /// Revert to the last snapshot and drop it (the operation was a no-op or got discarded).
    pub fn cancel_change(&mut self) {
        if let Some(prev) = self.history.discard_last() {
            self.doc = prev;
        }
    }

    pub fn modified(&self) -> bool {
        self.doc.rev != self.saved_rev
    }

    pub fn selected_shape(&self) -> Option<&Shape> {
        self.selected.and_then(|id| self.doc.get(id))
    }

    /// The document was saved: it is unmodified again, and further style edits start a new
    /// undo step (and revision) instead of silently joining the saved one.
    pub fn mark_saved(&mut self, path: PathBuf) {
        self.saved_rev = self.doc.rev;
        self.file_path = Some(path);
        self.style_session = None;
    }

    /// End any mouse drag without touching the document (the change so far is kept).
    fn abort_drag(&mut self) {
        self.drag = Drag::None;
        self.prefix = None;
    }

    fn image_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.doc.width() as f64, self.doc.height() as f64)
    }

    fn base_bgra(&mut self) -> &Bgra {
        let stale = self
            .base_cache
            .as_ref()
            .is_none_or(|(w, _)| !std::ptr::eq(w.as_ptr(), Rc::as_ptr(&self.doc.base)));
        if stale {
            self.base_cache = Some((
                Rc::downgrade(&self.doc.base),
                render::rgba_to_bgra(&self.doc.base),
            ));
        }
        &self.base_cache.as_ref().unwrap().1
    }

    fn ensure_render(&mut self) {
        if self.cache.is_some() {
            return;
        }
        let surface = match &self.prefix {
            Some((k, pre)) if *k <= self.doc.shapes.len() => {
                render::render(pre, &self.doc.shapes[*k..])
            }
            _ => {
                let shapes = self.doc.shapes.clone();
                render::render(self.base_bgra(), &shapes)
            }
        };
        self.cache = Some(surface);
    }

    /// Cache the render of all shapes below index `k` for fast interactive redraws.
    fn start_prefix(&mut self, k: usize) {
        let k = k.min(self.doc.shapes.len());
        let shapes = self.doc.shapes[..k].to_vec();
        let surface = render::render(self.base_bgra(), &shapes);
        self.prefix = Some((k, Bgra::from_surface(surface)));
    }
}

pub struct Editor {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    title: adw::WindowTitle,
    pub canvas: gtk::DrawingArea,
    scroller: gtk::ScrolledWindow,
    pub sidebar: gtk::Box,
    tool_buttons: RefCell<Vec<(Tool, gtk::ToggleButton)>>,
    undo_btn: gtk::Button,
    redo_btn: gtk::Button,
    zoom_label: gtk::Label,
    size_label: gtk::Label,
    pos_label: gtk::Label,
    context_menu: gtk::PopoverMenu,
    text_editor: RefCell<Option<(gtk::Popover, gtk::TextView)>>,
    /// Transparency checkerboard, built once.
    checker: std::cell::OnceCell<Option<cairo::SurfacePattern>>,
    /// Accumulated Ctrl+scroll delta (smooth scrolling sends many small events).
    zoom_scroll: Cell<f64>,
    pub actions: gio::SimpleActionGroup,
    pub st: RefCell<State>,
    callback: RefCell<Option<Box<dyn Fn(EditorOutcome)>>>,
    pub updating: Cell<bool>,
}

/// Run `f` with a strong reference if the editor is still alive.
pub fn with<R: Default>(w: &Weak<Editor>, f: impl FnOnce(&Rc<Editor>) -> R) -> R {
    match w.upgrade() {
        Some(ed) => f(&ed),
        None => R::default(),
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.set_focus_on_click(false);
    b
}

fn menu_item(label: &str, action: &str, accel: Option<&str>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), Some(action));
    if let Some(a) = accel {
        item.set_attribute_value("accel", Some(&a.to_variant()));
    }
    item
}

impl Editor {
    pub fn new(
        app: &adw::Application,
        image: RgbaImage,
        file_path: Option<PathBuf>,
        callback: Box<dyn Fn(EditorOutcome)>,
    ) -> Rc<Self> {
        let cfg = EditorConfig::load();
        let tool = cfg.tool;
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Annotate image")
            .default_width(1280)
            .default_height(820)
            .build();

        // ── header bar ──
        let header = adw::HeaderBar::new();
        let title = adw::WindowTitle::new("Annotate image", "");
        header.set_title_widget(Some(&title));
        let undo_btn = icon_button("edit-undo-symbolic", "Undo (Ctrl+Z)");
        undo_btn.set_action_name(Some("ed.undo"));
        let redo_btn = icon_button("edit-redo-symbolic", "Redo (Ctrl+Y)");
        redo_btn.set_action_name(Some("ed.redo"));
        let save_btn = icon_button("document-save-symbolic", "Save (Ctrl+S)");
        save_btn.set_action_name(Some("ed.save"));
        let copy_btn = icon_button("edit-copy-symbolic", "Copy to clipboard (Ctrl+C)");
        copy_btn.set_action_name(Some("ed.copy"));
        header.pack_start(&undo_btn);
        header.pack_start(&redo_btn);
        header.pack_start(&gtk::Separator::new(gtk::Orientation::Vertical));
        header.pack_start(&save_btn);
        header.pack_start(&copy_btn);

        let menu = gio::Menu::new();
        let file = gio::Menu::new();
        file.append_item(&menu_item("Save", "ed.save", Some("<Ctrl>s")));
        file.append_item(&menu_item("Save as…", "ed.save-as", Some("<Ctrl><Shift>s")));
        file.append_item(&menu_item("Copy to clipboard", "ed.copy", Some("<Ctrl>c")));
        file.append_item(&menu_item("Print…", "ed.print", Some("<Ctrl>p")));
        menu.append_section(None, &file);
        let insert = gio::Menu::new();
        insert.append_item(&menu_item(
            "Insert image from file…",
            "ed.insert-file",
            None,
        ));
        insert.append_item(&menu_item(
            "Insert image from clipboard",
            "ed.insert-clipboard",
            Some("<Ctrl>v"),
        ));
        menu.append_section(None, &insert);
        let canvas_menu = gio::Menu::new();
        canvas_menu.append_item(&menu_item("Add padding…", "ed.pad", None));
        canvas_menu.append_item(&menu_item("Resize image…", "ed.resize", None));
        canvas_menu.append_item(&menu_item("Auto crop", "ed.auto-crop", None));
        canvas_menu.append_item(&menu_item("Rotate 90° clockwise", "ed.rotate-cw", None));
        canvas_menu.append_item(&menu_item(
            "Rotate 90° counter-clockwise",
            "ed.rotate-ccw",
            None,
        ));
        canvas_menu.append_item(&menu_item("Flip horizontally", "ed.flip-h", None));
        canvas_menu.append_item(&menu_item("Flip vertically", "ed.flip-v", None));
        menu.append_submenu(Some("Canvas"), &canvas_menu);
        let close = gio::Menu::new();
        close.append_item(&menu_item("Close", "ed.close", Some("Escape")));
        menu.append_section(None, &close);
        let menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Menu")
            .focus_on_click(false)
            .build();
        header.pack_end(&menu_btn);
        let continue_btn = gtk::Button::builder()
            .label("Continue")
            .tooltip_text("Continue task (Enter)")
            .action_name("ed.continue")
            .focus_on_click(false)
            .css_classes(["suggested-action"])
            .build();
        header.pack_end(&continue_btn);
        let upload_btn = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("send-to-symbolic")
                    .label("Upload")
                    .build(),
            )
            .tooltip_text("Upload the image")
            .action_name("ed.upload")
            .focus_on_click(false)
            .build();
        header.pack_end(&upload_btn);

        // ── tool bar ──
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        toolbar.add_css_class("toolbar");
        toolbar.set_halign(gtk::Align::Center);
        let tool_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .child(&toolbar)
            .build();

        // ── canvas ──
        let canvas = gtk::DrawingArea::new();
        canvas.set_focusable(true);
        canvas.set_halign(gtk::Align::Center);
        canvas.set_valign(gtk::Align::Center);
        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&canvas)
            .build();
        scroller.add_css_class("view");

        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 18);
        sidebar.set_margin_top(12);
        sidebar.set_margin_bottom(12);
        sidebar.set_margin_start(12);
        sidebar.set_margin_end(12);
        let side_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(320)
            .hexpand(false)
            .child(&sidebar)
            .build();

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.append(&scroller);
        content.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        content.append(&side_scroller);

        // ── status bar ──
        let status = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        status.add_css_class("toolbar");
        let size_label = gtk::Label::new(None);
        size_label.add_css_class("dim-label");
        size_label.add_css_class("numeric");
        let pos_label = gtk::Label::new(None);
        pos_label.add_css_class("dim-label");
        pos_label.add_css_class("numeric");
        pos_label.set_hexpand(true);
        pos_label.set_xalign(0.0);
        pos_label.set_margin_start(12);
        let zoom_out = icon_button("zoom-out-symbolic", "Zoom out (Ctrl+−)");
        zoom_out.set_action_name(Some("ed.zoom-out"));
        let zoom_label = gtk::Label::new(Some("100%"));
        zoom_label.add_css_class("numeric");
        zoom_label.set_width_chars(6);
        let zoom_in = icon_button("zoom-in-symbolic", "Zoom in (Ctrl++)");
        zoom_in.set_action_name(Some("ed.zoom-in"));
        let zoom_fit = icon_button("zoom-fit-best-symbolic", "Fit to window (Ctrl+0)");
        zoom_fit.set_action_name(Some("ed.zoom-fit"));
        let zoom_one = icon_button("zoom-original-symbolic", "Actual size (Ctrl+1)");
        zoom_one.set_action_name(Some("ed.zoom-100"));
        for w in [&zoom_out, &zoom_in, &zoom_fit, &zoom_one] {
            w.add_css_class("flat");
        }
        status.append(&size_label);
        status.append(&pos_label);
        status.append(&zoom_out);
        status.append(&zoom_label);
        status.append(&zoom_in);
        status.append(&zoom_fit);
        status.append(&zoom_one);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.add_top_bar(&tool_scroller);
        toolbar_view.add_bottom_bar(&status);
        toolbar_view.set_top_bar_style(adw::ToolbarStyle::Raised);
        toolbar_view.set_bottom_bar_style(adw::ToolbarStyle::Raised);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content));
        toolbar_view.set_content(Some(&toasts));
        window.set_content(Some(&toolbar_view));

        // Context menu for shapes.
        let ctx = gio::Menu::new();
        let s1 = gio::Menu::new();
        s1.append_item(&menu_item("Edit text", "ed.edit-text", Some("F2")));
        s1.append_item(&menu_item("Duplicate", "ed.duplicate", Some("<Ctrl>d")));
        s1.append_item(&menu_item("Delete", "ed.delete", Some("Delete")));
        ctx.append_section(None, &s1);
        let s2 = gio::Menu::new();
        s2.append_item(&menu_item("Bring to front", "ed.to-front", Some("Home")));
        s2.append_item(&menu_item("Bring forward", "ed.forward", Some("Page_Up")));
        s2.append_item(&menu_item(
            "Send backward",
            "ed.backward",
            Some("Page_Down"),
        ));
        s2.append_item(&menu_item("Send to back", "ed.to-back", Some("End")));
        ctx.append_section(None, &s2);
        let context_menu = gtk::PopoverMenu::from_model(Some(&ctx));
        context_menu.set_has_arrow(false);
        context_menu.set_halign(gtk::Align::Start);
        context_menu.set_parent(&canvas);

        let (image, too_large) = sanitize_image(image);
        let doc = Document::new(image);
        let st = State {
            doc,
            history: History::new(100).with_budget(HISTORY_BYTES, Document::buffers),
            cfg,
            tool,
            selected: None,
            hover: None,
            drag: Drag::None,
            zoom: 1.0,
            cache: None,
            base_cache: None,
            prefix: None,
            crop: None,
            file_path,
            saved_rev: 0,
            rev_counter: 0,
            next_id: 0,
            style_session: None,
            editing_text: None,
            finished: false,
            initial_fit: false,
        };

        let ed = Rc::new(Editor {
            window,
            toasts,
            title,
            canvas,
            scroller,
            sidebar,
            tool_buttons: RefCell::new(Vec::new()),
            undo_btn,
            redo_btn,
            zoom_label,
            size_label,
            pos_label,
            context_menu,
            text_editor: RefCell::new(None),
            checker: std::cell::OnceCell::new(),
            zoom_scroll: Cell::new(0.0),
            actions: gio::SimpleActionGroup::new(),
            st: RefCell::new(st),
            callback: RefCell::new(Some(callback)),
            updating: Cell::new(false),
        });

        ed.build_toolbar(&toolbar);
        ed.setup_actions();
        ed.setup_canvas();
        ed.setup_window();
        ed.set_tool(tool);
        ed.update_chrome();
        ed.update_canvas_size();
        if too_large {
            ed.toast("The image was too large and has been scaled down");
        }
        ed
    }

    // ───────────────────────── setup ─────────────────────────

    fn build_toolbar(self: &Rc<Self>, toolbar: &gtk::Box) {
        let mut first: Option<gtk::ToggleButton> = None;
        let mut group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let mut buttons = Vec::new();
        for entry in Tool::TOOLBAR {
            let Some(tool) = *entry else {
                toolbar.append(&group);
                toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
                group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                continue;
            };
            let icon = gtk::DrawingArea::new();
            icon.set_content_width(16);
            icon.set_content_height(16);
            icon.set_draw_func(move |area, cr, _, _| {
                let c = area.color();
                cr.set_source_rgba(
                    c.red() as f64,
                    c.green() as f64,
                    c.blue() as f64,
                    c.alpha() as f64,
                );
                super::tools::draw_icon(cr, tool);
            });
            let btn = gtk::ToggleButton::builder()
                .child(&icon)
                .tooltip_text(tool.tooltip())
                .focus_on_click(false)
                .css_classes(["flat"])
                .build();
            if let Some(f) = &first {
                btn.set_group(Some(f));
            } else {
                first = Some(btn.clone());
            }
            let w = Rc::downgrade(self);
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    with(&w, |ed| {
                        if !ed.updating.get() {
                            ed.set_tool(tool);
                        }
                    });
                }
            });
            group.append(&btn);
            buttons.push((tool, btn));
        }
        toolbar.append(&group);
        toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        // Image insert (one-shot action, not a mode).
        let icon = gtk::DrawingArea::new();
        icon.set_content_width(16);
        icon.set_content_height(16);
        icon.set_draw_func(|area, cr, _, _| {
            let c = area.color();
            cr.set_source_rgba(
                c.red() as f64,
                c.green() as f64,
                c.blue() as f64,
                c.alpha() as f64,
            );
            super::tools::draw_icon(cr, Tool::Draw(ShapeKind::Image));
        });
        let insert = gtk::MenuButton::builder()
            .child(&icon)
            .tooltip_text("Insert image")
            .focus_on_click(false)
            .css_classes(["flat"])
            .build();
        let m = gio::Menu::new();
        m.append_item(&menu_item("From file…", "ed.insert-file", None));
        m.append_item(&menu_item(
            "From clipboard",
            "ed.insert-clipboard",
            Some("<Ctrl>v"),
        ));
        insert.set_menu_model(Some(&m));
        toolbar.append(&insert);
        *self.tool_buttons.borrow_mut() = buttons;
    }

    fn setup_actions(self: &Rc<Self>) {
        let add = |name: &str, f: fn(&Rc<Editor>)| {
            let a = gio::SimpleAction::new(name, None);
            let w = Rc::downgrade(self);
            a.connect_activate(move |_, _| with(&w, f));
            self.actions.add_action(&a);
        };
        add("undo", |ed| ed.undo());
        add("redo", |ed| ed.redo());
        add("save", io::save);
        add("save-as", io::save_as);
        add("copy", io::copy);
        add("print", io::print);
        add("insert-file", io::insert_from_file);
        add("insert-clipboard", io::insert_from_clipboard);
        add("pad", io::pad_dialog);
        add("resize", io::resize_dialog);
        add("auto-crop", |ed| ed.auto_crop());
        add("rotate-cw", |ed| {
            ed.flatten("Rotate", |i| image::imageops::rotate90(&i))
        });
        add("rotate-ccw", |ed| {
            ed.flatten("Rotate", |i| image::imageops::rotate270(&i))
        });
        add("flip-h", |ed| {
            ed.flatten("Flip", |i| image::imageops::flip_horizontal(&i))
        });
        add("flip-v", |ed| {
            ed.flatten("Flip", |i| image::imageops::flip_vertical(&i))
        });
        add("continue", |ed| ed.finish(Finish::Continue));
        add("upload", |ed| ed.finish(Finish::Upload));
        add("close", |ed| ed.request_close());
        add("edit-text", |ed| {
            // Copy first: an `if let` scrutinee's borrow would live across `edit_text`.
            let selected = ed.st.borrow().selected;
            if let Some(id) = selected {
                ed.clone().edit_text(id, true);
            }
        });
        add("duplicate", |ed| ed.duplicate());
        add("delete", |ed| ed.delete_selected());
        add("to-front", |ed| ed.reorder(Reorder::Front));
        add("forward", |ed| ed.reorder(Reorder::Forward));
        add("backward", |ed| ed.reorder(Reorder::Backward));
        add("to-back", |ed| ed.reorder(Reorder::Back));
        add("zoom-in", |ed| ed.zoom_step(1, None));
        add("zoom-out", |ed| ed.zoom_step(-1, None));
        add("zoom-fit", |ed| ed.zoom_fit(false));
        add("zoom-100", |ed| ed.set_zoom(1.0, None));
        self.window.insert_action_group("ed", Some(&self.actions));
    }

    fn setup_window(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(ed) = w.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if ed.st.borrow().finished {
                glib::Propagation::Proceed
            } else {
                ed.request_close();
                glib::Propagation::Stop
            }
        });
        // The window owns the editor: this closure keeps it alive until the window is destroyed.
        let strong = self.clone();
        self.window.connect_destroy(move |_| {
            strong.context_menu.unparent();
            let text_editor = strong.text_editor.borrow_mut().take();
            if let Some((pop, _)) = text_editor {
                pop.unparent();
            }
            let cb = strong.callback.borrow_mut().take();
            if let Some(cb) = cb {
                strong.st.borrow().cfg.save();
                cb(EditorOutcome::Cancel);
            }
        });

        let key = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        key.connect_key_pressed(move |_, k, _, m| {
            w.upgrade()
                .map(|ed| ed.handle_key(k, m))
                .unwrap_or(glib::Propagation::Proceed)
        });
        self.window.add_controller(key);
        let key = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        key.connect_key_pressed(move |_, k, _, m| {
            w.upgrade()
                .map(|ed| ed.handle_key(k, m))
                .unwrap_or(glib::Propagation::Proceed)
        });
        self.canvas.add_controller(key);

        let w = Rc::downgrade(self);
        self.canvas.connect_scale_factor_notify(move |_| {
            with(&w, |ed| ed.update_canvas_size());
        });
        // Fractional scale changes (e.g. moving to another monitor).
        let w = Rc::downgrade(self);
        self.window.connect_realize(move |win| {
            let Some(surface) = win.surface() else { return };
            let w = w.clone();
            surface.connect_scale_notify(move |_| {
                with(&w, |ed| ed.update_canvas_size());
            });
        });

        // Fit large images once the viewport has a size.
        let w = Rc::downgrade(self);
        self.scroller.add_tick_callback(move |sc, _| {
            with(&w, |ed| {
                if sc.width() > 1 && !ed.st.borrow().initial_fit {
                    ed.st.borrow_mut().initial_fit = true;
                    ed.zoom_fit(true);
                    Some(glib::ControlFlow::Break)
                } else {
                    None
                }
            })
            .unwrap_or(glib::ControlFlow::Continue)
        });
    }

    fn setup_canvas(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.canvas.set_draw_func(move |_, cr, _, _| {
            with(&w, |ed| ed.draw(cr));
        });

        // Primary button: draw / move / resize.
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let w = Rc::downgrade(self);
        drag.connect_drag_begin(move |g, x, y| {
            with(&w, |ed| ed.drag_begin(x, y, g.current_event_state()));
        });
        let w = Rc::downgrade(self);
        drag.connect_drag_update(move |g, dx, dy| {
            let Some((sx, sy)) = g.start_point() else {
                return;
            };
            with(&w, |ed| {
                ed.drag_update(sx + dx, sy + dy, g.current_event_state())
            });
        });
        let w = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            with(&w, |ed| ed.drag_end());
        });
        self.canvas.add_controller(drag);

        // Middle button: pan.
        let pan = gtk::GestureDrag::new();
        pan.set_button(gdk::BUTTON_MIDDLE);
        let origin = Rc::new(Cell::new((0.0, 0.0)));
        let w = Rc::downgrade(self);
        let o = origin.clone();
        pan.connect_drag_begin(move |_, _, _| {
            with(&w, |ed| {
                o.set((
                    ed.scroller.hadjustment().value(),
                    ed.scroller.vadjustment().value(),
                ));
                ed.canvas.set_cursor_from_name(Some("grabbing"));
            });
        });
        let w = Rc::downgrade(self);
        pan.connect_drag_update(move |_, dx, dy| {
            with(&w, |ed| {
                let (h, v) = origin.get();
                ed.scroller.hadjustment().set_value(h - dx);
                ed.scroller.vadjustment().set_value(v - dy);
            });
        });
        let w = Rc::downgrade(self);
        pan.connect_drag_end(move |_, _, _| {
            with(&w, |ed| ed.canvas.set_cursor_from_name(Some("default")));
        });
        self.canvas.add_controller(pan);

        // Double click (edit text / apply crop) and right click (context menu).
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let w = Rc::downgrade(self);
        click.connect_pressed(move |g, n, x, y| {
            with(&w, |ed| ed.clicked(g.current_button(), n, x, y));
        });
        self.canvas.add_controller(click);

        // Drop image files (or image data) onto the canvas to insert them.
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        drop.set_types(&[gdk::FileList::static_type(), gdk::Texture::static_type()]);
        let w = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            with(&w, |ed| {
                if let Ok(tex) = value.get::<gdk::Texture>()
                    && let Some(img) = io::rgba_from_texture(&tex)
                {
                    ed.insert_image(img);
                    return true;
                }
                let Ok(files) = value.get::<gdk::FileList>() else {
                    return false;
                };
                let mut any = false;
                for f in files.files() {
                    let Some(path) = f.path() else { continue };
                    match image::open(&path) {
                        Ok(img) => {
                            ed.insert_image(img.to_rgba8());
                            any = true;
                        }
                        Err(e) => ed.toast(&format!("Could not open {}: {e}", path.display())),
                    }
                }
                any
            })
        });
        self.canvas.add_controller(drop);

        let motion = gtk::EventControllerMotion::new();
        let w = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            with(&w, |ed| ed.hover(x, y));
        });
        let w = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            with(&w, |ed| ed.pos_label.set_text(""));
        });
        self.canvas.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let w = Rc::downgrade(self);
        let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
        let p2 = pointer.clone();
        let motion2 = gtk::EventControllerMotion::new();
        motion2.connect_motion(move |_, x, y| p2.set(Some((x, y))));
        self.canvas.add_controller(motion2);
        scroll.connect_scroll(move |c, _, dy| {
            if !c
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }
            // Touchpads report pixels; treat ~20 px like one wheel notch.
            let dy = if c.unit() == gdk::ScrollUnit::Surface {
                dy / 20.0
            } else {
                dy
            };
            with(&w, |ed| {
                let mut acc = ed.zoom_scroll.get();
                let steps = scroll_zoom_steps(&mut acc, dy);
                ed.zoom_scroll.set(acc);
                if steps != 0 {
                    ed.zoom_step(steps, pointer.get());
                }
            });
            glib::Propagation::Stop
        });
        self.canvas.add_controller(scroll);
    }

    // ───────────────────────── coordinates & zoom ─────────────────────────

    /// Device pixels per logical pixel, including fractional scaling.
    pub fn device_scale(&self) -> f64 {
        self.canvas
            .native()
            .and_then(|n| n.surface())
            .map(|s| s.scale())
            .filter(|s| *s > 0.0)
            .unwrap_or_else(|| self.canvas.scale_factor().max(1) as f64)
    }

    pub fn view_scale(&self) -> f64 {
        self.st.borrow().zoom / self.device_scale()
    }

    fn to_image(&self, x: f64, y: f64) -> Point {
        let s = self.view_scale();
        Point::new((x - MARGIN) / s, (y - MARGIN) / s)
    }

    fn to_widget(&self, p: Point) -> Point {
        let s = self.view_scale();
        Point::new(p.x * s + MARGIN, p.y * s + MARGIN)
    }

    pub fn update_canvas_size(&self) {
        let s = self.view_scale();
        let (w, h) = {
            let st = self.st.borrow();
            (st.doc.width() as f64, st.doc.height() as f64)
        };
        self.canvas
            .set_content_width((w * s + 2.0 * MARGIN).ceil() as i32);
        self.canvas
            .set_content_height((h * s + 2.0 * MARGIN).ceil() as i32);
        self.zoom_label
            .set_text(&format!("{:.0}%", self.st.borrow().zoom * 100.0));
        self.size_label.set_text(&format!("{} × {}", w, h));
        self.canvas.queue_draw();
    }

    /// Set the zoom; `anchor` (canvas coords) stays under the pointer.
    pub fn set_zoom(&self, zoom: f64, anchor: Option<(f64, f64)>) {
        let zoom = zoom.clamp(0.02, 32.0);
        let (ax, ay) = anchor.unwrap_or_else(|| {
            // Default anchor: viewport center.
            let (hx, vy) = (self.scroller.hadjustment(), self.scroller.vadjustment());
            let cx = hx.value() + hx.page_size() / 2.0;
            let cy = vy.value() + vy.page_size() / 2.0;
            map_point(
                &self.scroller,
                &self.canvas,
                cx - hx.value(),
                cy - vy.value(),
            )
            .unwrap_or((cx, cy))
        });
        let img_pt = self.to_image(ax, ay);
        let in_view = map_point(&self.canvas, &self.scroller, ax, ay);
        self.st.borrow_mut().zoom = zoom;
        self.update_canvas_size();
        if let Some((vx, vy)) = in_view {
            let new = self.to_widget(img_pt);
            let (h, v) = (self.scroller.hadjustment(), self.scroller.vadjustment());
            let content_w = self.canvas.content_width() as f64;
            let content_h = self.canvas.content_height() as f64;
            // Apply once the new size is allocated.
            glib::idle_add_local_once(move || {
                if h.upper() >= content_w - 1.0 {
                    h.set_value(new.x - vx);
                }
                if v.upper() >= content_h - 1.0 {
                    v.set_value(new.y - vy);
                }
            });
        }
    }

    pub fn zoom_step(&self, dir: i32, anchor: Option<(f64, f64)>) {
        let z = self.st.borrow().zoom;
        let next = if dir > 0 {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|&s| s > z * 1.001)
                .unwrap_or(z)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|&s| s < z * 0.999)
                .unwrap_or(z)
        };
        self.set_zoom(next, anchor);
    }

    /// Fit the image into the viewport. With `shrink_only`, small images stay at 100%.
    pub fn zoom_fit(&self, shrink_only: bool) {
        let (iw, ih) = {
            let st = self.st.borrow();
            (st.doc.width() as f64, st.doc.height() as f64)
        };
        let vw = (self.scroller.width() as f64 - 2.0 * MARGIN - 2.0).max(16.0);
        let vh = (self.scroller.height() as f64 - 2.0 * MARGIN - 2.0).max(16.0);
        let sf = self.device_scale();
        let mut z = (vw / iw).min(vh / ih) * sf;
        if shrink_only {
            z = z.min(1.0);
        }
        self.set_zoom(z, None);
    }

    // ───────────────────────── rendering ─────────────────────────

    /// The document changed: re-render and refresh chrome.
    pub fn changed(&self) {
        self.st.borrow_mut().cache = None;
        self.canvas.queue_draw();
        self.update_chrome();
    }

    pub fn update_chrome(&self) {
        let st = self.st.borrow();
        let sel = st.selected_shape();
        for (name, on) in [
            ("edit-text", sel.is_some_and(|s| s.kind.is_text())),
            ("duplicate", sel.is_some()),
            ("delete", sel.is_some()),
            ("to-front", sel.is_some()),
            ("forward", sel.is_some()),
            ("backward", sel.is_some()),
            ("to-back", sel.is_some()),
        ] {
            if let Some(a) = self
                .actions
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                a.set_enabled(on);
            }
        }
        self.undo_btn.set_sensitive(st.history.can_undo());
        self.redo_btn.set_sensitive(st.history.can_redo());
        if let Some(a) = self
            .actions
            .lookup_action("undo")
            .and_downcast::<gio::SimpleAction>()
        {
            a.set_enabled(st.history.can_undo());
        }
        if let Some(a) = self
            .actions
            .lookup_action("redo")
            .and_downcast::<gio::SimpleAction>()
        {
            a.set_enabled(st.history.can_redo());
        }
        let name = st
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Unsaved image".into());
        let dirty = if st.modified() { "• " } else { "" };
        self.title.set_subtitle(&format!(
            "{dirty}{name} — {} × {}",
            st.doc.width(),
            st.doc.height()
        ));
    }

    fn draw(&self, cr: &cairo::Context) {
        let scale = self.view_scale();
        let mut st = self.st.borrow_mut();
        st.ensure_render();
        let (iw, ih) = (st.doc.width() as f64, st.doc.height() as f64);
        let (w, h) = (iw * scale, ih * scale);

        // Drop shadow + checkerboard for transparency.
        cr.save().ok();
        cr.translate(MARGIN, MARGIN);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
        cr.rectangle(1.0, 2.0, w, h);
        let _ = cr.fill();
        cr.rectangle(0.0, 0.0, w, h);
        cr.clip();
        // Checkerboard for transparent areas, as a repeating 16×16 pattern.
        if let Some(pat) = self.checker.get_or_init(checker_pattern) {
            let _ = cr.set_source(pat);
            let _ = cr.paint();
        }
        cr.scale(scale, scale);
        if let Some(surface) = &st.cache {
            let _ = cr.set_source_surface(surface, 0.0, 0.0);
            let filter = if st.zoom >= 0.999 {
                cairo::Filter::Nearest
            } else {
                cairo::Filter::Good
            };
            cr.source().set_filter(filter);
            let _ = cr.paint();
        }
        cr.restore().ok();

        // Hover outline.
        if let Some(id) = st.hover.filter(|h| Some(*h) != st.selected)
            && let Some(s) = st.doc.get(id)
        {
            let b = s.bounds();
            let tl = self.to_widget_raw(b.tl(), scale);
            cr.rectangle(tl.x - 0.5, tl.y - 0.5, b.w * scale + 1.0, b.h * scale + 1.0);
            cr.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.6);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }

        // Selection.
        if let Some(s) = st.selected_shape() {
            if !s.kind.is_line() {
                let b = s.bounds();
                let tl = self.to_widget_raw(b.tl(), scale);
                cr.rectangle(
                    tl.x.round() + 0.5,
                    tl.y.round() + 0.5,
                    (b.w * scale).round(),
                    (b.h * scale).round(),
                );
                cr.set_line_width(1.0);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
                let _ = cr.stroke_preserve();
                cr.set_dash(&[4.0, 4.0], 0.0);
                cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
            for (h, p) in s.handles() {
                let wp = self.to_widget_raw(p, scale);
                draw_handle(cr, wp, h);
            }
        }

        // Crop overlay.
        if let Some(c) = st.crop {
            let tl = self.to_widget_raw(c.tl(), scale);
            let (cw, ch) = (c.w * scale, c.h * scale);
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.rectangle(MARGIN, MARGIN, w, h);
            cr.rectangle(tl.x, tl.y, cw, ch);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
            let _ = cr.fill();
            cr.set_fill_rule(cairo::FillRule::Winding);
            cr.rectangle(
                tl.x.round() + 0.5,
                tl.y.round() + 0.5,
                cw.round(),
                ch.round(),
            );
            cr.set_line_width(1.0);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.stroke();
            // Rule-of-thirds guides.
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
            for i in 1..3 {
                let f = i as f64 / 3.0;
                cr.move_to(tl.x + cw * f, tl.y);
                cr.line_to(tl.x + cw * f, tl.y + ch);
                cr.move_to(tl.x, tl.y + ch * f);
                cr.line_to(tl.x + cw, tl.y + ch * f);
            }
            let _ = cr.stroke();
            for h in Handle::BOX {
                draw_handle(cr, self.to_widget_raw(c.handle_pos(h), scale), h);
            }
            let label = format!("{} × {}", c.w.round(), c.h.round());
            draw_badge(cr, &label, tl.x, (tl.y - 26.0).max(2.0));
        }
    }

    fn to_widget_raw(&self, p: Point, scale: f64) -> Point {
        Point::new(p.x * scale + MARGIN, p.y * scale + MARGIN)
    }

    // ───────────────────────── tools & selection ─────────────────────────

    pub fn set_tool(self: &Rc<Self>, tool: Tool) {
        {
            let mut st = self.st.borrow_mut();
            st.tool = tool;
            if tool != Tool::Crop {
                st.cfg.tool = tool;
                st.crop = None;
            }
            if tool != Tool::Select {
                st.selected = None;
            }
            st.style_session = None;
        }
        self.updating.set(true);
        for (t, b) in self.tool_buttons.borrow().iter() {
            b.set_active(*t == tool);
        }
        self.updating.set(false);
        self.canvas
            .set_cursor_from_name(Some(if tool == Tool::Select {
                "default"
            } else {
                "crosshair"
            }));
        sidebar::rebuild(self);
        self.canvas.queue_draw();
        self.canvas.grab_focus();
    }

    pub fn select(self: &Rc<Self>, id: Option<u64>) {
        let changed = {
            let mut st = self.st.borrow_mut();
            let changed = st.selected != id;
            st.selected = id;
            if changed {
                st.style_session = None;
            }
            changed
        };
        if changed {
            sidebar::rebuild(self);
        }
        self.update_chrome();
        self.canvas.queue_draw();
    }

    /// Shape kind whose options the sidebar shows (selected shape first, then active tool).
    pub fn options_kind(&self) -> Option<(ShapeKind, bool)> {
        let st = self.st.borrow();
        if let Some(s) = st.selected_shape() {
            return Some((s.kind, true));
        }
        match st.tool {
            Tool::Draw(k) => Some((k, false)),
            _ => None,
        }
    }

    pub fn current_style(&self) -> Option<super::shapes::Style> {
        let mut st = self.st.borrow_mut();
        if let Some(s) = st.selected_shape() {
            return Some(s.style.clone());
        }
        match st.tool {
            Tool::Draw(k) => Some(st.cfg.style(k).clone()),
            _ => None,
        }
    }

    /// Change a style option: remembered for the tool and applied to the selected shape.
    pub fn set_style(&self, f: impl Fn(&mut super::shapes::Style)) {
        let mut st = self.st.borrow_mut();
        let kind = match (st.selected_shape(), st.tool) {
            (Some(s), _) => s.kind,
            (None, Tool::Draw(k)) => k,
            _ => return,
        };
        f(st.cfg.style(kind));
        if let Some(id) = st.selected {
            if st.style_session != Some(id) {
                st.begin_change();
                st.style_session = Some(id);
            }
            if let Some(s) = st.doc.get_mut(id) {
                f(&mut s.style);
                s.fit_text();
            }
            drop(st);
            self.changed();
        }
    }

    pub fn set_sticker(&self, emoji: &str) {
        let mut st = self.st.borrow_mut();
        st.cfg.sticker = emoji.to_string();
        if let Some(id) = st.selected.filter(|_| {
            st.selected_shape()
                .is_some_and(|s| s.kind == ShapeKind::Sticker)
        }) {
            // Typing in the emoji entry is one undo step, like other sidebar edits.
            if st.style_session != Some(id) {
                st.begin_change();
                st.style_session = Some(id);
            }
            if let Some(s) = st.doc.get_mut(id) {
                s.text = emoji.to_string();
            }
            drop(st);
            self.changed();
        }
    }

    pub fn reset_steps(&self) {
        let mut st = self.st.borrow_mut();
        if st.doc.next_step != 1 {
            st.begin_change();
            st.doc.next_step = 1;
            drop(st);
            self.changed();
        }
        self.toast("Step numbering restarts at 1");
    }

    /// Add shapes programmatically (demo / tests).
    pub fn add_shapes(&self, shapes: Vec<Shape>) {
        let mut st = self.st.borrow_mut();
        for mut s in shapes {
            s.id = st.new_id();
            if s.kind == ShapeKind::Step {
                s.number = st.doc.next_step;
                st.doc.next_step += 1;
            }
            st.doc.shapes.push(s);
        }
        drop(st);
        self.changed();
    }

    pub fn toast(&self, msg: &str) {
        let t = adw::Toast::new(msg);
        t.set_timeout(2);
        self.toasts.add_toast(t);
    }

    // ───────────────────────── mouse ─────────────────────────

    fn pick_tolerance(&self) -> f64 {
        PICK / self.view_scale()
    }

    fn handle_at(&self, x: f64, y: f64) -> Option<Handle> {
        let st = self.st.borrow();
        let scale = self.view_scale();
        let check = |pts: Vec<(Handle, Point)>| {
            pts.into_iter()
                .find(|(_, p)| {
                    let w = self.to_widget_raw(*p, scale);
                    (w.x - x).abs() <= HANDLE + 3.0 && (w.y - y).abs() <= HANDLE + 3.0
                })
                .map(|(h, _)| h)
        };
        if st.tool == Tool::Crop {
            let c = st.crop?;
            return check(Handle::BOX.iter().map(|&h| (h, c.handle_pos(h))).collect());
        }
        check(st.selected_shape()?.handles())
    }

    fn drag_begin(self: &Rc<Self>, x: f64, y: f64, mods: gdk::ModifierType) {
        self.canvas.grab_focus();
        if self.st.borrow().editing_text.is_some() {
            return;
        }
        let p = self.to_image(x, y);
        let tol = self.pick_tolerance();
        let handle = self.handle_at(x, y);
        let tool = self.st.borrow().tool;

        if tool == Tool::Crop {
            let mut st = self.st.borrow_mut();
            st.drag = match (handle, st.crop) {
                (Some(h), Some(c)) => Drag::CropResize { handle: h, orig: c },
                (None, Some(c)) if c.contains(p) => Drag::CropMove { start: p, orig: c },
                _ => {
                    // The margin around the image is clickable too: start on the image edge.
                    let anchor = clamp_to(p, st.image_rect());
                    st.crop = Some(Rect::new(anchor.x, anchor.y, 0.0, 0.0));
                    Drag::CropNew { anchor }
                }
            };
            drop(st);
            self.canvas.queue_draw();
            return;
        }

        // Resize via handle of the selected shape.
        if let Some(h) = handle {
            let mut st = self.st.borrow_mut();
            if let Some(s) = st.selected_shape().cloned() {
                let idx = st.doc.index_of(s.id).unwrap_or(0);
                st.begin_change();
                st.start_prefix(idx);
                st.drag = Drag::Resize {
                    id: s.id,
                    handle: h,
                    orig: Box::new(s),
                };
                return;
            }
        }

        // Grab an existing shape.
        let hit = {
            let st = self.st.borrow();
            if tool == Tool::Select {
                st.doc.hit(p, tol)
            } else {
                let sel = st
                    .selected
                    .filter(|id| st.doc.get(*id).is_some_and(|s| s.hit(p, tol)));
                sel.or_else(|| {
                    st.doc
                        .shapes
                        .iter()
                        .rev()
                        .find(|s| s.hit_strict(p, tol))
                        .map(|s| s.id)
                })
            }
        };
        if let Some(id) = hit {
            self.select(Some(id));
            let mut st = self.st.borrow_mut();
            let orig = st.doc.get(id).cloned().unwrap();
            let idx = st.doc.index_of(id).unwrap_or(0);
            st.begin_change();
            st.start_prefix(idx);
            st.drag = Drag::Move {
                id,
                start: p,
                orig: Box::new(orig),
            };
            self.canvas.set_cursor_from_name(Some("grabbing"));
            return;
        }

        let Tool::Draw(kind) = tool else {
            self.select(None);
            return;
        };

        // Create a new shape.
        let id = {
            let mut st = self.st.borrow_mut();
            st.begin_change();
            let id = st.new_id();
            let style = st.cfg.style(kind).clone();
            let mut shape = Shape::new(id, kind, p, style);
            match kind {
                ShapeKind::Step => {
                    shape.number = st.doc.next_step;
                    st.doc.next_step += 1;
                }
                ShapeKind::Sticker => shape.text = st.cfg.sticker.clone(),
                ShapeKind::SmartEraser => {
                    let (w, h) = (st.doc.width(), st.doc.height());
                    let px = (p.x.max(0.0) as u32).min(w - 1);
                    let py = (p.y.max(0.0) as u32).min(h - 1);
                    let mut c = st.doc.base.get_pixel(px, py).0;
                    c[3] = 255;
                    shape.sample = Color::from_rgba8(c);
                }
                _ => {}
            }
            let n = st.doc.shapes.len();
            st.start_prefix(n);
            st.doc.shapes.push(shape);
            st.drag = Drag::Create { id };
            st.cache = None;
            id
        };
        let _ = mods;
        self.select(Some(id));
    }

    fn drag_update(self: &Rc<Self>, x: f64, y: f64, mods: gdk::ModifierType) {
        let p = self.to_image(x, y);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let mut st = self.st.borrow_mut();
        let is_crop_drag = matches!(
            st.drag,
            Drag::CropNew { .. } | Drag::CropMove { .. } | Drag::CropResize { .. }
        );
        if is_crop_drag && st.tool != Tool::Crop {
            // The crop was applied or cancelled mid-drag (e.g. by a double click).
            st.abort_drag();
            return;
        }
        let (iw, ih) = (st.doc.width() as f64, st.doc.height() as f64);
        let image_rect = st.image_rect();
        let mut crop = st.crop;
        match &st.drag {
            Drag::None => return,
            Drag::Create { id } => {
                let id = *id;
                if let Some(s) = st.doc.get_mut(id) {
                    s.update_create(p, shift);
                }
            }
            Drag::Move { id, start, orig } => {
                let mut d = p.sub(*start);
                if shift {
                    if d.x.abs() > d.y.abs() {
                        d.y = 0.0
                    } else {
                        d.x = 0.0
                    }
                }
                let mut moved = (**orig).clone();
                moved.translate(d);
                let id = *id;
                if let Some(s) = st.doc.get_mut(id) {
                    *s = moved;
                }
            }
            Drag::Resize { id, handle, orig } => {
                let mut s2 = (**orig).clone();
                s2.resize(orig, *handle, p, shift);
                let id = *id;
                if let Some(s) = st.doc.get_mut(id) {
                    *s = s2;
                }
            }
            Drag::CropNew { anchor } => {
                let p = clamp_to(p, image_rect);
                crop = Some(if shift {
                    crop_square(*anchor, p, image_rect)
                } else {
                    Rect::from_points(*anchor, p)
                });
            }
            Drag::CropMove { start, orig } => {
                crop = Some(crop_moved(*orig, p.sub(*start), image_rect));
            }
            Drag::CropResize { handle, orig } => {
                let p = Point::new(p.x.clamp(0.0, iw), p.y.clamp(0.0, ih));
                crop = orig
                    .resized(*handle, p, shift)
                    .intersect(&image_rect)
                    .or(Some(Rect::new(p.x, p.y, 0.0, 0.0)));
            }
        }
        if is_crop_drag {
            st.crop = crop;
            let label = crop
                .map(|c| format!("{} × {}", c.w.round(), c.h.round()))
                .unwrap_or_default();
            drop(st);
            self.pos_label.set_text(&label);
            self.canvas.queue_draw();
            return;
        }
        st.cache = None;
        drop(st);
        self.canvas.queue_draw();
    }

    fn drag_end(self: &Rc<Self>) {
        let drag = std::mem::replace(&mut self.st.borrow_mut().drag, Drag::None);
        self.st.borrow_mut().prefix = None;
        match drag {
            Drag::None => {}
            Drag::Create { id } => {
                let mut st = self.st.borrow_mut();
                let mut open_editor = false;
                let mut keep = true;
                if let Some(s) = st.doc.get_mut(id) {
                    if s.is_degenerate() {
                        keep = s.apply_click_defaults();
                        open_editor = keep && s.kind.is_text();
                    } else if s.kind.is_text() {
                        open_editor = true;
                    }
                }
                if !keep {
                    st.cancel_change();
                    st.selected = None;
                }
                drop(st);
                if !keep {
                    sidebar::rebuild(self);
                }
                self.changed();
                if open_editor {
                    self.clone().edit_text(id, false);
                }
            }
            Drag::Move { id, orig, .. } | Drag::Resize { id, orig, .. } => {
                let mut st = self.st.borrow_mut();
                let unchanged = st.doc.get(id).is_some_and(|s| {
                    s.start == orig.start
                        && s.end == orig.end
                        && s.tail == orig.tail
                        && s.points == orig.points
                });
                if unchanged {
                    st.cancel_change();
                }
                drop(st);
                self.changed();
                let tool = self.st.borrow().tool;
                self.canvas
                    .set_cursor_from_name(Some(if tool == Tool::Select {
                        "default"
                    } else {
                        "crosshair"
                    }));
            }
            Drag::CropNew { .. } | Drag::CropMove { .. } | Drag::CropResize { .. } => {
                let mut st = self.st.borrow_mut();
                let image_rect = st.image_rect();
                st.crop = st
                    .crop
                    .and_then(|c| c.intersect(&image_rect))
                    .filter(|c| c.w >= 2.0 && c.h >= 2.0);
                drop(st);
                self.pos_label.set_text("");
                sidebar::rebuild(self);
                self.canvas.queue_draw();
            }
        }
    }

    fn clicked(self: &Rc<Self>, button: u32, n: i32, x: f64, y: f64) {
        let p = self.to_image(x, y);
        let tol = self.pick_tolerance();
        if button == gdk::BUTTON_SECONDARY {
            self.canvas.grab_focus();
            let hit = self.st.borrow().doc.hit(p, tol);
            if let Some(id) = hit {
                self.select(Some(id));
                self.context_menu
                    .set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                self.context_menu.popup();
            }
            return;
        }
        if button == gdk::BUTTON_PRIMARY && n == 2 {
            let tool = self.st.borrow().tool;
            if tool == Tool::Crop {
                let inside = self.st.borrow().crop.is_some_and(|c| c.contains(p));
                if inside {
                    self.apply_crop();
                }
                return;
            }
            let hit = {
                let st = self.st.borrow();
                st.doc
                    .hit(p, tol)
                    .filter(|id| st.doc.get(*id).is_some_and(|s| s.kind.is_text()))
            };
            if let Some(id) = hit {
                self.clone().edit_text(id, true);
            }
        }
    }

    fn hover(self: &Rc<Self>, x: f64, y: f64) {
        let p = self.to_image(x, y);
        self.pos_label
            .set_text(&format!("{:.0}, {:.0}", p.x.floor(), p.y.floor()));
        if !matches!(self.st.borrow().drag, Drag::None) {
            return;
        }
        let tol = self.pick_tolerance();
        let handle = self.handle_at(x, y);
        let (tool, hit, crop) = {
            let st = self.st.borrow();
            let hit = if st.tool == Tool::Select {
                st.doc.hit(p, tol)
            } else if st.tool == Tool::Crop {
                None
            } else {
                st.selected
                    .filter(|id| st.doc.get(*id).is_some_and(|s| s.hit(p, tol)))
                    .or_else(|| {
                        st.doc
                            .shapes
                            .iter()
                            .rev()
                            .find(|s| s.hit_strict(p, tol))
                            .map(|s| s.id)
                    })
            };
            (st.tool, hit, st.crop)
        };
        let cursor = if let Some(h) = handle {
            h.cursor()
        } else if hit.is_some() || (tool == Tool::Crop && crop.is_some_and(|c| c.contains(p))) {
            "move"
        } else if tool == Tool::Select {
            "default"
        } else {
            "crosshair"
        };
        self.canvas.set_cursor_from_name(Some(cursor));
        let mut st = self.st.borrow_mut();
        if st.hover != hit {
            st.hover = hit;
            drop(st);
            self.canvas.queue_draw();
        }
    }

    // ───────────────────────── keyboard ─────────────────────────

    fn handle_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use gdk::Key;
        use glib::Propagation::{Proceed, Stop};
        if self.st.borrow().editing_text.is_some() {
            return Proceed;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        let k = key.to_lower();
        // While the mouse drags a shape or the crop rectangle, editing keys would change the
        // document under the drag: only allow the harmless shortcuts.
        let dragging = !matches!(self.st.borrow().drag, Drag::None);
        if dragging {
            let harmless = ctrl
                && !alt
                && matches!(
                    k,
                    Key::c
                        | Key::_0
                        | Key::KP_0
                        | Key::_1
                        | Key::KP_1
                        | Key::plus
                        | Key::equal
                        | Key::KP_Add
                        | Key::minus
                        | Key::KP_Subtract
                );
            if !harmless {
                return Stop;
            }
        }
        let act = |name: &str| {
            self.actions.activate_action(name, None);
            Stop
        };
        if ctrl && !alt {
            return match k {
                Key::z if shift => act("redo"),
                Key::z => act("undo"),
                Key::y => act("redo"),
                Key::s if shift => act("save-as"),
                Key::s => act("save"),
                Key::c => act("copy"),
                Key::v => act("insert-clipboard"),
                Key::p => act("print"),
                Key::d => act("duplicate"),
                Key::_0 | Key::KP_0 => act("zoom-fit"),
                Key::_1 | Key::KP_1 => act("zoom-100"),
                Key::plus | Key::equal | Key::KP_Add => act("zoom-in"),
                Key::minus | Key::KP_Subtract => act("zoom-out"),
                _ => Proceed,
            };
        }
        if alt {
            return Proceed;
        }
        let has_sel = self.st.borrow().selected.is_some();
        match k {
            Key::Return | Key::KP_Enter => {
                let crop_pending = {
                    let st = self.st.borrow();
                    st.tool == Tool::Crop && st.crop.is_some()
                };
                if crop_pending {
                    self.apply_crop();
                    Stop
                } else {
                    act("continue")
                }
            }
            Key::Escape => {
                let has_crop = self.st.borrow().crop.is_some();
                if has_crop {
                    self.st.borrow_mut().crop = None;
                    sidebar::rebuild(self);
                    self.canvas.queue_draw();
                    Stop
                } else {
                    act("close")
                }
            }
            Key::Delete | Key::KP_Delete | Key::BackSpace if has_sel => act("delete"),
            Key::F2 if has_sel => act("edit-text"),
            Key::Page_Up if has_sel => act("forward"),
            Key::Page_Down if has_sel => act("backward"),
            Key::Home if has_sel => act("to-front"),
            Key::End if has_sel => act("to-back"),
            Key::Left | Key::Right | Key::Up | Key::Down if has_sel => {
                let d = if shift { 10.0 } else { 1.0 };
                let v = match k {
                    Key::Left => Point::new(-d, 0.0),
                    Key::Right => Point::new(d, 0.0),
                    Key::Up => Point::new(0.0, -d),
                    _ => Point::new(0.0, d),
                };
                self.nudge(v);
                Stop
            }
            _ => match key.to_unicode().and_then(Tool::from_shortcut) {
                Some(t) => {
                    self.set_tool(t);
                    Stop
                }
                None => Proceed,
            },
        }
    }

    // ───────────────────────── operations ─────────────────────────

    pub fn undo(self: &Rc<Self>) {
        self.history_step(true);
    }

    pub fn redo(self: &Rc<Self>) {
        self.history_step(false);
    }

    fn history_step(self: &Rc<Self>, undo: bool) {
        {
            let mut st = self.st.borrow_mut();
            if !matches!(st.drag, Drag::None) || st.editing_text.is_some() {
                return;
            }
            let cur = st.doc.clone();
            let res = if undo {
                st.history.undo(cur)
            } else {
                st.history.redo(cur)
            };
            match res {
                Ok(doc) => st.doc = doc,
                Err(_) => return,
            }
            st.style_session = None;
            if st.selected.is_some_and(|id| st.doc.get(id).is_none()) {
                st.selected = None;
            }
            st.hover = None;
            // The canvas size may have changed: a pending crop rectangle no longer applies.
            st.crop = None;
        }
        self.update_canvas_size();
        self.changed();
        sidebar::rebuild(self);
    }

    pub fn delete_selected(self: &Rc<Self>) {
        let mut st = self.st.borrow_mut();
        let Some(id) = st.selected else { return };
        let Some(i) = st.doc.index_of(id) else { return };
        st.begin_change();
        st.doc.shapes.remove(i);
        st.selected = None;
        st.hover = None;
        drop(st);
        self.changed();
        sidebar::rebuild(self);
    }

    pub fn duplicate(self: &Rc<Self>) {
        let mut st = self.st.borrow_mut();
        let Some(mut s) = st.selected_shape().cloned() else {
            return;
        };
        st.begin_change();
        s.id = st.new_id();
        s.translate(Point::new(12.0, 12.0));
        if s.kind == ShapeKind::Step {
            s.number = st.doc.next_step;
            st.doc.next_step += 1;
        }
        let id = s.id;
        st.doc.shapes.push(s);
        drop(st);
        self.changed();
        self.select(Some(id));
    }

    fn nudge(&self, d: Point) {
        let mut st = self.st.borrow_mut();
        let Some(id) = st.selected else { return };
        st.begin_change();
        if let Some(s) = st.doc.get_mut(id) {
            s.translate(d);
        }
        drop(st);
        self.changed();
    }

    fn reorder(&self, r: Reorder) {
        let mut st = self.st.borrow_mut();
        let Some(id) = st.selected else { return };
        let Some(i) = st.doc.index_of(id) else { return };
        let n = st.doc.shapes.len();
        let j = match r {
            Reorder::Front => n - 1,
            Reorder::Forward => (i + 1).min(n - 1),
            Reorder::Backward => i.saturating_sub(1),
            Reorder::Back => 0,
        };
        if i == j {
            return;
        }
        st.begin_change();
        let s = st.doc.shapes.remove(i);
        st.doc.shapes.insert(j, s);
        drop(st);
        self.changed();
    }

    pub fn apply_crop(self: &Rc<Self>) {
        let mut st = self.st.borrow_mut();
        let Some(c) = st.crop.take() else { return };
        st.abort_drag();
        let r = Rect::new(c.x.round(), c.y.round(), c.w.round(), c.h.round());
        st.begin_change();
        if !st.doc.crop(r) {
            st.cancel_change();
        }
        drop(st);
        self.after_canvas_change();
        self.set_tool(Tool::Select);
    }

    pub fn auto_crop(self: &Rc<Self>) {
        let r = self.st.borrow().doc.auto_crop_rect();
        let full = {
            let st = self.st.borrow();
            Rect::new(0.0, 0.0, st.doc.width() as f64, st.doc.height() as f64)
        };
        match r {
            Some(r) if r != full => {
                let mut st = self.st.borrow_mut();
                st.begin_change();
                st.doc.crop(r);
                drop(st);
                self.after_canvas_change();
                self.toast("Cropped to content");
            }
            _ => self.toast("Nothing to crop"),
        }
    }

    pub fn pad(self: &Rc<Self>, pad: u32, color: Color) {
        if pad == 0 {
            return;
        }
        let mut st = self.st.borrow_mut();
        st.cfg.padding = pad;
        st.cfg.padding_color = color;
        let grow = 2 * pad as u64;
        let (w, h) = (st.doc.width() as u64 + grow, st.doc.height() as u64 + grow);
        // Short-circuits before the casts can truncate.
        if w > render::MAX_DIM as u64
            || h > render::MAX_DIM as u64
            || !render::fits_surface(w as u32, h as u32)
        {
            drop(st);
            self.toast("The padded image would be too large");
            return;
        }
        st.abort_drag();
        st.begin_change();
        st.doc.pad(pad, image::Rgba(color.to_rgba8()));
        drop(st);
        self.after_canvas_change();
    }

    /// Merge annotations into the image and transform it.
    pub fn flatten(self: &Rc<Self>, what: &str, f: impl FnOnce(RgbaImage) -> RgbaImage) {
        let mut st = self.st.borrow_mut();
        let had_shapes = !st.doc.shapes.is_empty();
        st.abort_drag();
        st.begin_change();
        st.doc.flatten_with(f);
        st.selected = None;
        drop(st);
        self.after_canvas_change();
        if had_shapes {
            self.toast(&format!("{what}: annotations were merged into the image"));
        }
    }

    fn after_canvas_change(self: &Rc<Self>) {
        {
            let mut st = self.st.borrow_mut();
            // Crop coordinates refer to the old canvas.
            st.crop = None;
            if st.selected.is_some_and(|id| st.doc.get(id).is_none()) {
                st.selected = None;
            }
        }
        self.update_canvas_size();
        self.changed();
        sidebar::rebuild(self);
    }

    pub fn insert_image(self: &Rc<Self>, img: RgbaImage) {
        let (iw, ih) = (img.width() as f64, img.height() as f64);
        if iw < 1.0 || ih < 1.0 {
            return;
        }
        let Some(inserted) = InsertedImage::new(img) else {
            self.toast(&format!("The image is too large ({iw} × {ih})"));
            return;
        };
        let id = {
            let mut st = self.st.borrow_mut();
            st.abort_drag();
            let (cw, ch) = (st.doc.width() as f64, st.doc.height() as f64);
            let s = (cw * 0.8 / iw).min(ch * 0.8 / ih).min(1.0);
            let (w, h) = (iw * s, ih * s);
            let c = Point::new(cw / 2.0, ch / 2.0);
            st.begin_change();
            let id = st.new_id();
            let style = st.cfg.style(ShapeKind::Image).clone();
            let mut shape = Shape::new(
                id,
                ShapeKind::Image,
                Point::new(c.x - w / 2.0, c.y - h / 2.0),
                style,
            );
            shape.end = Point::new(c.x + w / 2.0, c.y + h / 2.0);
            shape.image = Some(inserted);
            st.doc.shapes.push(shape);
            id
        };
        self.set_tool(Tool::Select);
        self.changed();
        self.select(Some(id));
    }

    /// Open the inline text editor for a text shape. `record` pushes an undo step
    /// (false when the shape was just created, which already did).
    pub fn edit_text(self: Rc<Self>, id: u64, record: bool) {
        let (text, bounds) = {
            let mut st = self.st.borrow_mut();
            if st.editing_text.is_some() || !st.doc.get(id).is_some_and(|s| s.kind.is_text()) {
                return;
            }
            // A double click also started a move drag with its own undo step: drop it, so the
            // drag's end cannot discard the text edit's undo step.
            if let Drag::Move { .. } | Drag::Resize { .. } = st.drag {
                st.abort_drag();
                st.cancel_change();
            }
            let Some(s) = st.doc.get(id) else { return };
            let r = (s.text.clone(), s.bounds());
            if record {
                st.begin_change();
            }
            st.editing_text = Some(id);
            st.selected = Some(id);
            // Only the edited shape and those above it re-render while typing.
            if let Some(idx) = st.doc.index_of(id) {
                st.start_prefix(idx);
            }
            r
        };
        let original = text.clone();
        let view = gtk::TextView::new();
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_accepts_tab(false);
        view.set_top_margin(6);
        view.set_bottom_margin(6);
        view.set_left_margin(6);
        view.set_right_margin(6);
        view.buffer().set_text(&text);
        let sw = gtk::ScrolledWindow::builder()
            .min_content_width(300)
            .min_content_height(90)
            .max_content_height(300)
            .propagate_natural_height(true)
            .child(&view)
            .build();
        sw.add_css_class("card");
        let hint = gtk::Label::new(Some("Ctrl+Enter or Esc to finish"));
        hint.add_css_class("dim-label");
        hint.add_css_class("caption");
        hint.set_xalign(0.0);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 6);
        bx.append(&sw);
        bx.append(&hint);
        let pop = gtk::Popover::new();
        pop.set_child(Some(&bx));
        pop.set_parent(&self.canvas);
        pop.set_position(gtk::PositionType::Bottom);
        let tl = self.to_widget(bounds.tl());
        let s = self.view_scale();
        pop.set_pointing_to(Some(&gdk::Rectangle::new(
            tl.x as i32,
            tl.y as i32,
            (bounds.w * s).max(1.0) as i32,
            (bounds.h * s).max(1.0) as i32,
        )));

        let w = Rc::downgrade(&self);
        view.buffer().connect_changed(move |b| {
            let t = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
            with(&w, |ed| {
                let mut st = ed.st.borrow_mut();
                if let Some(s) = st.doc.get_mut(id) {
                    s.text = t;
                    s.fit_text();
                }
                st.cache = None;
                drop(st);
                ed.canvas.queue_draw();
            });
        });
        let key = gtk::EventControllerKey::new();
        // Weak: the popover owns the text view, which owns this controller.
        let p2 = pop.downgrade();
        key.connect_key_pressed(move |_, k, _, m| {
            if matches!(k, gdk::Key::Return | gdk::Key::KP_Enter)
                && m.contains(gdk::ModifierType::CONTROL_MASK)
            {
                if let Some(p) = p2.upgrade() {
                    p.popdown();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        view.add_controller(key);

        let w = Rc::downgrade(&self);
        pop.connect_closed(move |p| {
            with(&w, |ed| {
                ed.text_editor.borrow_mut().take();
                let mut st = ed.st.borrow_mut();
                st.editing_text = None;
                st.prefix = None;
                let text = st.doc.get(id).map(|s| s.text.clone()).unwrap_or_default();
                if text.trim().is_empty() {
                    if record {
                        // Existing shape emptied → delete it (undo step already recorded).
                        if let Some(i) = st.doc.index_of(id) {
                            st.doc.shapes.remove(i);
                        }
                    } else {
                        // Freshly created and left empty → drop it entirely.
                        st.cancel_change();
                    }
                    st.selected = None;
                } else if record && text == original {
                    st.cancel_change();
                }
                drop(st);
                ed.changed();
                sidebar::rebuild(ed);
                ed.canvas.grab_focus();
            });
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        *self.text_editor.borrow_mut() = Some((pop.clone(), view.clone()));
        self.canvas.queue_draw();
        pop.popup();
        view.grab_focus();
        let b = view.buffer();
        b.select_range(&b.start_iter(), &b.end_iter());
    }

    // ───────────────────────── closing ─────────────────────────

    pub fn request_close(self: &Rc<Self>) {
        if self.st.borrow().finished {
            return;
        }
        if !self.st.borrow().modified() {
            self.finish(Finish::Cancel);
            return;
        }
        let dialog = adw::AlertDialog::new(
            Some("Discard changes?"),
            Some("The annotated image has not been saved. Closing the editor cancels the task."),
        );
        dialog.add_responses(&[("cancel", "Keep editing"), ("discard", "Discard")]);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let w = Rc::downgrade(self);
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |r| {
            if r == "discard" {
                with(&w, |ed| ed.finish(Finish::Cancel));
            }
        });
    }

    pub fn finish(self: &Rc<Self>, how: Finish) {
        let outcome = {
            let mut st = self.st.borrow_mut();
            if st.finished || st.editing_text.is_some() {
                return;
            }
            st.finished = true;
            st.cfg.save();
            match how {
                Finish::Continue => EditorOutcome::Continue(st.doc.export()),
                Finish::Upload => EditorOutcome::Upload(st.doc.export()),
                Finish::Cancel => EditorOutcome::Cancel,
            }
        };
        let cb = self.callback.borrow_mut().take();
        self.window.close();
        if let Some(cb) = cb {
            cb(outcome);
        }
    }
}

#[derive(Clone, Copy)]
pub enum Finish {
    Continue,
    Upload,
    Cancel,
}

#[derive(Clone, Copy)]
enum Reorder {
    Front,
    Forward,
    Backward,
    Back,
}

/// `p` moved inside `r`.
fn clamp_to(p: Point, r: Rect) -> Point {
    Point::new(p.x.max(r.x).min(r.right()), p.y.max(r.y).min(r.bottom()))
}

/// Square crop from `anchor` towards `p`, kept inside `img` (`anchor` must lie inside it).
fn crop_square(anchor: Point, p: Point, img: Rect) -> Rect {
    let (sx, sy) = (
        if p.x >= anchor.x { 1.0 } else { -1.0 },
        if p.y >= anchor.y { 1.0 } else { -1.0 },
    );
    let room_x = if sx > 0.0 {
        img.right() - anchor.x
    } else {
        anchor.x - img.x
    };
    let room_y = if sy > 0.0 {
        img.bottom() - anchor.y
    } else {
        anchor.y - img.y
    };
    let d = (p.x - anchor.x)
        .abs()
        .max((p.y - anchor.y).abs())
        .min(room_x)
        .min(room_y)
        .max(0.0);
    Rect::from_points(anchor, Point::new(anchor.x + sx * d, anchor.y + sy * d))
}

/// `orig` moved by `d` but kept inside `img`; a rectangle larger than `img` is trimmed.
fn crop_moved(orig: Rect, d: Point, img: Rect) -> Rect {
    // `f64::clamp` panics when lo > hi (crop larger than the image).
    let shift = |v: f64, lo: f64, hi: f64| if lo > hi { lo } else { v.clamp(lo, hi) };
    let dx = shift(d.x, img.x - orig.x, img.right() - orig.right());
    let dy = shift(d.y, img.y - orig.y, img.bottom() - orig.bottom());
    let r = orig.translate(Point::new(dx, dy));
    r.intersect(&img).unwrap_or(r)
}

/// Accumulate a Ctrl+scroll delta (in wheel notches) and return the zoom steps to take:
/// +1 zooms in (scrolling up), -1 zooms out, 0 waits for more scrolling.
fn scroll_zoom_steps(acc: &mut f64, dy: f64) -> i32 {
    if dy == 0.0 || !dy.is_finite() {
        return 0;
    }
    if *acc != 0.0 && acc.signum() != dy.signum() {
        *acc = 0.0;
    }
    *acc += dy;
    if acc.abs() < 1.0 {
        return 0;
    }
    let steps = if *acc < 0.0 { 1 } else { -1 };
    *acc = 0.0;
    steps
}

fn checker_pattern() -> Option<cairo::SurfacePattern> {
    let tile = ImageSurface::create(cairo::Format::Rgb24, 16, 16).ok()?;
    {
        let tc = cairo::Context::new(&tile).ok()?;
        tc.set_source_rgb(0.95, 0.95, 0.95);
        let _ = tc.paint();
        tc.set_source_rgb(0.82, 0.82, 0.82);
        tc.rectangle(0.0, 0.0, 8.0, 8.0);
        tc.rectangle(8.0, 8.0, 8.0, 8.0);
        let _ = tc.fill();
    }
    let pat = cairo::SurfacePattern::create(&tile);
    pat.set_extend(cairo::Extend::Repeat);
    Some(pat)
}

/// Make the image usable as a canvas: empty images become 1×1 transparent, images too large
/// for a cairo surface are scaled down. Returns the image and whether it was scaled.
fn sanitize_image(image: RgbaImage) -> (RgbaImage, bool) {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return (RgbaImage::new(1, 1), false);
    }
    if render::fits_surface(w, h) {
        return (image, false);
    }
    let (nw, nh) = fit_dimensions(w, h);
    log::warn!("editor: {w}×{h} image too large, scaling to {nw}×{nh}");
    let scaled = image::imageops::resize(&image, nw, nh, image::imageops::FilterType::Triangle);
    (scaled, true)
}

/// Largest size with the aspect ratio of `w`×`h` that fits a cairo surface.
fn fit_dimensions(w: u32, h: u32) -> (u32, u32) {
    let (wf, hf) = (w as f64, h as f64);
    let max_pixels = (i32::MAX / 4) as f64;
    let max = render::MAX_DIM as f64;
    let s = (max / wf)
        .min(max / hf)
        .min((max_pixels / (wf * hf)).sqrt())
        .min(1.0);
    let nw = ((wf * s).floor() as u32).clamp(1, render::MAX_DIM);
    let nh = ((hf * s).floor() as u32).clamp(1, render::MAX_DIM);
    (nw, nh)
}

fn map_point(
    from: &impl IsA<gtk::Widget>,
    to: &impl IsA<gtk::Widget>,
    x: f64,
    y: f64,
) -> Option<(f64, f64)> {
    from.compute_point(to, &gtk::graphene::Point::new(x as f32, y as f32))
        .map(|p| (p.x() as f64, p.y() as f64))
}

fn draw_handle(cr: &cairo::Context, p: Point, h: Handle) {
    let (x, y) = (p.x.round(), p.y.round());
    match h {
        Handle::Start | Handle::End | Handle::Tail => {
            cr.arc(x, y, HANDLE + 0.5, 0.0, 2.0 * std::f64::consts::PI);
        }
        _ => cr.rectangle(x - HANDLE, y - HANDLE, 2.0 * HANDLE, 2.0 * HANDLE),
    }
    if h == Handle::Tail {
        cr.set_source_rgb(1.0, 0.75, 0.1);
    } else {
        cr.set_source_rgb(1.0, 1.0, 1.0);
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

fn draw_badge(cr: &cairo::Context, text: &str, x: f64, y: f64) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut fd = gtk::pango::FontDescription::from_string("Sans");
    fd.set_absolute_size(12.0 * gtk::pango::SCALE as f64);
    layout.set_font_description(Some(&fd));
    layout.set_text(text);
    let (w, h) = layout.pixel_size();
    super::shapes::rounded_rect(cr, Rect::new(x, y, w as f64 + 12.0, h as f64 + 6.0), 4.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
    let _ = cr.fill();
    cr.move_to(x + 6.0, y + 3.0);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    pangocairo::functions::show_layout(cr, &layout);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 50.0)
    }

    #[test]
    fn crop_move_stays_inside_without_panicking() {
        let r = crop_moved(
            Rect::new(10.0, 10.0, 20.0, 20.0),
            Point::new(500.0, -500.0),
            img(),
        );
        assert_eq!(r, Rect::new(80.0, 0.0, 20.0, 20.0));
        // Wider and taller than the image (min > max for f64::clamp): trimmed, no panic.
        let r = crop_moved(
            Rect::new(-5.0, -5.0, 200.0, 80.0),
            Point::new(3.0, 3.0),
            img(),
        );
        assert_eq!(r, img());
    }

    #[test]
    fn crop_square_is_clamped() {
        // Plenty of room: square of the larger side.
        let r = crop_square(Point::new(10.0, 10.0), Point::new(30.0, 20.0), img());
        assert_eq!(r, Rect::new(10.0, 10.0, 20.0, 20.0));
        // Limited by the bottom edge.
        let r = crop_square(Point::new(10.0, 30.0), Point::new(90.0, 40.0), img());
        assert_eq!(r, Rect::new(10.0, 30.0, 20.0, 20.0));
        // Towards the top-left.
        let r = crop_square(Point::new(20.0, 20.0), Point::new(0.0, 15.0), img());
        assert_eq!(r, Rect::new(0.0, 0.0, 20.0, 20.0));
        assert_eq!(
            clamp_to(Point::new(-5.0, 70.0), img()),
            Point::new(0.0, 50.0)
        );
    }

    #[test]
    fn scroll_accumulates_smooth_deltas() {
        let mut acc = 0.0;
        assert_eq!(scroll_zoom_steps(&mut acc, 0.0), 0);
        assert_eq!(scroll_zoom_steps(&mut acc, -0.4), 0);
        assert_eq!(scroll_zoom_steps(&mut acc, -0.4), 0);
        assert_eq!(scroll_zoom_steps(&mut acc, -0.4), 1);
        // A direction change starts over.
        assert_eq!(scroll_zoom_steps(&mut acc, -0.5), 0);
        assert_eq!(scroll_zoom_steps(&mut acc, 0.6), 0);
        assert_eq!(scroll_zoom_steps(&mut acc, 0.6), -1);
        // Discrete wheel notches step once each.
        assert_eq!(scroll_zoom_steps(&mut acc, 1.0), -1);
        assert_eq!(scroll_zoom_steps(&mut acc, -1.0), 1);
    }

    #[test]
    fn oversized_images_are_scaled_to_fit() {
        let (w, h) = fit_dimensions(40000, 20000);
        assert!(render::fits_surface(w, h), "{w}×{h}");
        assert!((w as f64 / h as f64 - 2.0).abs() < 0.01);
        let (w, h) = fit_dimensions(30000, 30000);
        assert!(render::fits_surface(w, h), "{w}×{h}");
        assert_eq!(fit_dimensions(100, 10), (100, 10));
        let (img, scaled) = sanitize_image(RgbaImage::new(0, 0));
        assert_eq!((img.dimensions(), scaled), ((1, 1), false));
    }
}
