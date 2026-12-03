//! Options sidebar: shows the options of the active tool or the selected shape.

use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;

use super::shapes::{ArrowHead, Color, ShapeKind, StepStyle, Style};
use super::tools::{EMOJIS, Opt, Tool, options_for};
use super::window::{Editor, with};

pub fn rebuild(ed: &Rc<Editor>) {
    while let Some(c) = ed.sidebar.first_child() {
        ed.sidebar.remove(&c);
    }
    let (tool, crop) = {
        let st = ed.st.borrow();
        (st.tool, st.crop)
    };
    match (ed.options_kind(), ed.current_style()) {
        (Some((kind, selected)), Some(style)) => {
            let group = adw::PreferencesGroup::new();
            group.set_title(kind.label());
            group.set_description(Some(if selected {
                "Selected shape"
            } else {
                "Options for new shapes"
            }));
            let opts = options_for(kind);
            if opts.is_empty() {
                let row = adw::ActionRow::builder()
                    .title("No options")
                    .subtitle(match kind {
                        ShapeKind::SmartEraser => {
                            "Covers the area with the image color under the starting point."
                        }
                        _ => "This tool has no options.",
                    })
                    .build();
                group.add(&row);
            }
            for &opt in opts {
                if let Some(row) = option_row(ed, opt, &style) {
                    group.add(&row);
                }
            }
            ed.sidebar.append(&group);
            if selected {
                ed.sidebar.append(&shape_actions(ed, kind));
            }
        }
        _ => match tool {
            Tool::Crop => ed.sidebar.append(&crop_group(ed, crop.is_some())),
            _ => ed.sidebar.append(&help_group()),
        },
    }
}

/// What the sidebar edits: the selected shape, or the tool's style for new shapes. The colour
/// and font dialogs answer asynchronously; their result is dropped if this changed meanwhile.
fn style_target(ed: &Editor) -> (Option<u64>, Option<ShapeKind>) {
    let selected = ed.st.borrow().selected;
    (selected, ed.options_kind().map(|(k, _)| k))
}

fn option_row(ed: &Rc<Editor>, opt: Opt, s: &Style) -> Option<gtk::Widget> {
    Some(match opt {
        Opt::BorderColor => color_row(ed, "Border color", s.border_color, |s, c| {
            s.border_color = c
        }),
        Opt::FillColor => color_row(ed, "Fill color", s.fill_color, |s, c| s.fill_color = c),
        Opt::TextColor => color_row(ed, "Text color", s.text_color, |s, c| s.text_color = c),
        Opt::HighlightColor => color_row(ed, "Highlight color", s.highlight_color, |s, c| {
            s.highlight_color = c
        }),
        Opt::BorderSize => spin_row(
            ed,
            "Border size",
            s.border_size,
            0.0,
            100.0,
            1.0,
            0,
            |s, v| s.border_size = v,
        ),
        Opt::CornerRadius => spin_row(
            ed,
            "Corner radius",
            s.corner_radius,
            0.0,
            200.0,
            1.0,
            0,
            |s, v| s.corner_radius = v,
        ),
        Opt::FontSize => spin_row(ed, "Text size", s.font_size, 4.0, 400.0, 1.0, 0, |s, v| {
            s.font_size = v
        }),
        Opt::BlurRadius => spin_row(
            ed,
            "Blur radius",
            s.blur_radius,
            1.0,
            200.0,
            1.0,
            0,
            |s, v| s.blur_radius = v,
        ),
        Opt::PixelSize => spin_row(
            ed,
            "Pixel size",
            s.pixel_size,
            2.0,
            200.0,
            1.0,
            0,
            |s, v| s.pixel_size = v,
        ),
        Opt::Magnify => spin_row(
            ed,
            "Magnification",
            s.magnify,
            1.0,
            10.0,
            0.25,
            2,
            |s, v| s.magnify = v,
        ),
        Opt::SpotlightDim => spin_row(
            ed,
            "Dim (%)",
            (s.spotlight_dim * 100.0).round(),
            0.0,
            100.0,
            5.0,
            0,
            |s, v| s.spotlight_dim = v / 100.0,
        ),
        Opt::Shadow => switch_row(ed, "Shadow", s.shadow, |s, v| s.shadow = v),
        Opt::SpotlightEllipse => switch_row(ed, "Ellipse", s.spotlight_ellipse, |s, v| {
            s.spotlight_ellipse = v
        }),
        Opt::ArrowHead => {
            let labels: Vec<&str> = ArrowHead::ALL.iter().map(|a| a.label()).collect();
            let idx = ArrowHead::ALL
                .iter()
                .position(|a| *a == s.arrow_head)
                .unwrap_or(0);
            combo_row(ed, "Arrow head", &labels, idx, |s, i| {
                s.arrow_head = ArrowHead::ALL[i]
            })
        }
        Opt::StepStyle => {
            let labels: Vec<&str> = StepStyle::ALL.iter().map(|a| a.label()).collect();
            let idx = StepStyle::ALL
                .iter()
                .position(|a| *a == s.step_style)
                .unwrap_or(0);
            combo_row(ed, "Numbering", &labels, idx, |s, i| {
                s.step_style = StepStyle::ALL[i]
            })
        }
        Opt::StepReset => {
            let next = ed.st.borrow().doc.next_step;
            let row = adw::ActionRow::builder()
                .title("Next number")
                .subtitle(next.to_string())
                .build();
            let btn = gtk::Button::builder()
                .label("Reset")
                .valign(gtk::Align::Center)
                .focus_on_click(false)
                .build();
            let w = Rc::downgrade(ed);
            // Weak: the row owns the button, which owns this closure.
            let r = row.downgrade();
            btn.connect_clicked(move |_| {
                with(&w, |ed| ed.reset_steps());
                if let Some(r) = r.upgrade() {
                    r.set_subtitle("1");
                }
            });
            row.add_suffix(&btn);
            row.upcast()
        }
        Opt::Font => {
            let row = adw::ActionRow::builder().title("Font").build();
            let btn = gtk::FontDialogButton::new(Some(gtk::FontDialog::new()));
            btn.set_level(gtk::FontLevel::Face);
            btn.set_use_size(false);
            btn.set_valign(gtk::Align::Center);
            btn.set_font_desc(&pango::FontDescription::from_string(&s.font));
            let w = Rc::downgrade(ed);
            let target = style_target(ed);
            btn.connect_font_desc_notify(move |b| {
                let Some(mut d) = b.font_desc() else { return };
                d.unset_fields(pango::FontMask::SIZE);
                let name = d.to_string();
                with(&w, |ed| {
                    if style_target(ed) == target {
                        ed.set_style(|s| s.font = name.clone());
                    }
                });
            });
            row.add_suffix(&btn);
            row.upcast()
        }
        Opt::Emoji => emoji_row(ed),
    })
}

fn color_row(
    ed: &Rc<Editor>,
    title: &str,
    color: Color,
    set: fn(&mut Style, Color),
) -> gtk::Widget {
    let row = adw::ActionRow::builder().title(title).build();
    let dialog = gtk::ColorDialog::builder()
        .with_alpha(true)
        .modal(true)
        .build();
    let btn = gtk::ColorDialogButton::new(Some(dialog));
    btn.set_rgba(&color.to_gdk());
    btn.set_valign(gtk::Align::Center);
    let w = Rc::downgrade(ed);
    let target = style_target(ed);
    btn.connect_rgba_notify(move |b| {
        let c = Color::from_gdk(&b.rgba());
        with(&w, |ed| {
            if style_target(ed) == target {
                ed.set_style(|s| set(s, c));
            }
        });
    });
    row.add_suffix(&btn);
    row.set_activatable_widget(Some(&btn));
    row.upcast()
}

#[allow(clippy::too_many_arguments)]
fn spin_row(
    ed: &Rc<Editor>,
    title: &str,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    digits: u32,
    set: fn(&mut Style, f64),
) -> gtk::Widget {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_digits(digits);
    row.set_value(value);
    let w = Rc::downgrade(ed);
    row.connect_value_notify(move |r| {
        let v = r.value();
        with(&w, |ed| ed.set_style(|s| set(s, v)));
    });
    row.upcast()
}

fn switch_row(ed: &Rc<Editor>, title: &str, value: bool, set: fn(&mut Style, bool)) -> gtk::Widget {
    let row = adw::SwitchRow::builder().title(title).active(value).build();
    let w = Rc::downgrade(ed);
    row.connect_active_notify(move |r| {
        let v = r.is_active();
        with(&w, |ed| ed.set_style(|s| set(s, v)));
    });
    row.upcast()
}

fn combo_row(
    ed: &Rc<Editor>,
    title: &str,
    labels: &[&str],
    selected: usize,
    set: fn(&mut Style, usize),
) -> gtk::Widget {
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(labels))
        .selected(selected as u32)
        .build();
    let w = Rc::downgrade(ed);
    let n = labels.len();
    row.connect_selected_notify(move |r| {
        let i = r.selected() as usize;
        if i < n {
            with(&w, |ed| ed.set_style(|s| set(s, i)));
        }
    });
    row.upcast()
}

fn emoji_row(ed: &Rc<Editor>) -> gtk::Widget {
    let current = {
        let st = ed.st.borrow();
        st.selected_shape()
            .filter(|s| s.kind == ShapeKind::Sticker)
            .map(|s| s.text.clone())
            .unwrap_or_else(|| st.cfg.sticker.clone())
    };
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bx.set_margin_top(8);
    bx.set_margin_bottom(8);
    bx.set_margin_start(8);
    bx.set_margin_end(8);
    let entry = gtk::Entry::builder()
        .text(&current)
        .placeholder_text("Type or paste an emoji")
        .build();
    let flow = gtk::FlowBox::builder()
        .max_children_per_line(8)
        .min_children_per_line(6)
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .build();
    for e in EMOJIS {
        let b = gtk::Button::builder()
            .label(*e)
            .css_classes(["flat"])
            .focus_on_click(false)
            .tooltip_text(*e)
            .build();
        let en = entry.clone();
        b.connect_clicked(move |_| en.set_text(e));
        flow.insert(&b, -1);
    }
    let w = Rc::downgrade(ed);
    entry.connect_changed(move |e| {
        let t = e.text().trim().to_string();
        if !t.is_empty() {
            with(&w, |ed| ed.set_sticker(&t));
        }
    });
    bx.append(&flow);
    bx.append(&entry);
    let row = gtk::ListBoxRow::builder()
        .activatable(false)
        .child(&bx)
        .build();
    row.upcast()
}

fn shape_actions(ed: &Rc<Editor>, kind: ShapeKind) -> gtk::Widget {
    let _ = ed;
    let group = adw::PreferencesGroup::new();
    group.set_title("Arrange");
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let mk = |icon: &str, action: &str, tip: &str| {
        let b = gtk::Button::from_icon_name(icon);
        b.set_action_name(Some(action));
        b.set_tooltip_text(Some(tip));
        b.set_focus_on_click(false);
        b
    };
    let order = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    order.add_css_class("linked");
    order.append(&mk(
        "go-top-symbolic",
        "ed.to-front",
        "Bring to front (Home)",
    ));
    order.append(&mk(
        "go-up-symbolic",
        "ed.forward",
        "Bring forward (Page Up)",
    ));
    order.append(&mk(
        "go-down-symbolic",
        "ed.backward",
        "Send backward (Page Down)",
    ));
    order.append(&mk(
        "go-bottom-symbolic",
        "ed.to-back",
        "Send to back (End)",
    ));
    bx.append(&order);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bx.append(&spacer);
    if kind.is_text() {
        bx.append(&mk(
            "document-edit-symbolic",
            "ed.edit-text",
            "Edit text (double click, F2)",
        ));
    }
    bx.append(&mk(
        "edit-copy-symbolic",
        "ed.duplicate",
        "Duplicate (Ctrl+D)",
    ));
    let del = mk("user-trash-symbolic", "ed.delete", "Delete (Del)");
    del.add_css_class("destructive-action");
    bx.append(&del);
    group.add(&bx);
    group.upcast()
}

fn crop_group(ed: &Rc<Editor>, has_rect: bool) -> gtk::Widget {
    let group = adw::PreferencesGroup::new();
    group.set_title("Crop");
    group.set_description(Some(
        "Drag over the image to choose the area to keep. Drag the handles to adjust, \
         hold Shift for a square. Press Enter or double click to apply, Esc to cancel.",
    ));
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bx.set_margin_top(6);
    let apply = gtk::Button::builder()
        .label("Apply crop")
        .sensitive(has_rect)
        .hexpand(true)
        .css_classes(["suggested-action", "pill"])
        .build();
    let w = Rc::downgrade(ed);
    apply.connect_clicked(move |_| with(&w, |ed| ed.apply_crop()));
    let auto = gtk::Button::builder()
        .label("Auto crop")
        .hexpand(true)
        .css_classes(["pill"])
        .action_name("ed.auto-crop")
        .build();
    bx.append(&apply);
    bx.append(&auto);
    group.add(&bx);
    group.upcast()
}

fn help_group() -> gtk::Widget {
    let group = adw::PreferencesGroup::new();
    group.set_title("Select and move");
    group.set_description(Some(
        "Click a shape to select it, drag to move, drag handles to resize.",
    ));
    let rows = [
        ("Delete", "Remove the selected shape"),
        ("Ctrl+D", "Duplicate"),
        ("Arrow keys", "Nudge (Shift: 10 px)"),
        ("Page Up / Down", "Bring forward / send backward"),
        ("Home / End", "Bring to front / send to back"),
        ("Double click", "Edit text"),
        ("Ctrl+wheel", "Zoom · Ctrl+0 fit · Ctrl+1 100%"),
        ("Middle drag", "Pan"),
    ];
    for (k, v) in rows {
        let row = adw::ActionRow::builder().title(v).build();
        let l = gtk::Label::new(Some(k));
        l.add_css_class("dim-label");
        row.add_suffix(&l);
        group.add(&row);
    }
    group.upcast()
}
