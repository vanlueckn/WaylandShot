//! Tools, their keyboard shortcuts and options, remembered settings, and tool icons.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::PathBuf;

use gtk::cairo::Context;
use serde::{Deserialize, Serialize};

use super::shapes::{ShapeKind, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    Select,
    Crop,
    Draw(ShapeKind),
}

impl Tool {
    /// Toolbar order; `None` marks a separator.
    pub const TOOLBAR: &'static [Option<Tool>] = &[
        Some(Tool::Select),
        None,
        Some(Tool::Draw(ShapeKind::Rectangle)),
        Some(Tool::Draw(ShapeKind::Ellipse)),
        Some(Tool::Draw(ShapeKind::Freehand)),
        Some(Tool::Draw(ShapeKind::Line)),
        Some(Tool::Draw(ShapeKind::Arrow)),
        None,
        Some(Tool::Draw(ShapeKind::TextOutline)),
        Some(Tool::Draw(ShapeKind::TextBackground)),
        Some(Tool::Draw(ShapeKind::SpeechBalloon)),
        Some(Tool::Draw(ShapeKind::Step)),
        None,
        Some(Tool::Draw(ShapeKind::Magnify)),
        Some(Tool::Draw(ShapeKind::Sticker)),
        Some(Tool::Draw(ShapeKind::Cursor)),
        Some(Tool::Draw(ShapeKind::SmartEraser)),
        None,
        Some(Tool::Draw(ShapeKind::Blur)),
        Some(Tool::Draw(ShapeKind::Pixelate)),
        Some(Tool::Draw(ShapeKind::Highlight)),
        Some(Tool::Draw(ShapeKind::Spotlight)),
        None,
        Some(Tool::Crop),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select and move",
            Tool::Crop => "Crop",
            Tool::Draw(k) => k.label(),
        }
    }

    pub fn shortcut(self) -> Option<char> {
        Some(match self {
            Tool::Select => 'm',
            Tool::Crop => 'c',
            Tool::Draw(k) => match k {
                ShapeKind::Rectangle => 'r',
                ShapeKind::Ellipse => 'e',
                ShapeKind::Freehand => 'f',
                ShapeKind::Line => 'l',
                ShapeKind::Arrow => 'a',
                ShapeKind::TextOutline => 'o',
                ShapeKind::TextBackground => 't',
                ShapeKind::SpeechBalloon => 's',
                ShapeKind::Step => 'i',
                ShapeKind::Magnify => 'g',
                ShapeKind::Sticker => 'k',
                ShapeKind::Cursor => 'u',
                ShapeKind::SmartEraser => 'x',
                ShapeKind::Blur => 'b',
                ShapeKind::Pixelate => 'p',
                ShapeKind::Highlight => 'h',
                ShapeKind::Spotlight => 'w',
                ShapeKind::Image => return None,
            },
        })
    }

    pub fn from_shortcut(c: char) -> Option<Tool> {
        let c = c.to_ascii_lowercase();
        Tool::TOOLBAR
            .iter()
            .flatten()
            .copied()
            .find(|t| t.shortcut() == Some(c))
    }

    pub fn tooltip(self) -> String {
        match self.shortcut() {
            Some(c) => format!("{} ({})", self.label(), c.to_ascii_uppercase()),
            None => self.label().to_string(),
        }
    }
}

/// Options shown in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opt {
    BorderColor,
    FillColor,
    BorderSize,
    CornerRadius,
    ArrowHead,
    Font,
    FontSize,
    TextColor,
    BlurRadius,
    PixelSize,
    StepStyle,
    StepReset,
    Magnify,
    HighlightColor,
    SpotlightDim,
    SpotlightEllipse,
    Emoji,
    Shadow,
}

pub fn options_for(kind: ShapeKind) -> &'static [Opt] {
    use Opt::*;
    match kind {
        ShapeKind::Rectangle => &[BorderColor, FillColor, BorderSize, CornerRadius, Shadow],
        ShapeKind::Ellipse => &[BorderColor, FillColor, BorderSize, Shadow],
        ShapeKind::Freehand | ShapeKind::Line => &[BorderColor, BorderSize, Shadow],
        ShapeKind::Arrow => &[BorderColor, BorderSize, ArrowHead, Shadow],
        ShapeKind::TextOutline => &[Font, FontSize, TextColor, BorderColor, BorderSize, Shadow],
        ShapeKind::TextBackground | ShapeKind::SpeechBalloon => &[
            Font,
            FontSize,
            TextColor,
            FillColor,
            BorderColor,
            BorderSize,
            CornerRadius,
            Shadow,
        ],
        ShapeKind::Step => &[
            StepStyle,
            StepReset,
            FontSize,
            TextColor,
            FillColor,
            BorderColor,
            BorderSize,
            Shadow,
        ],
        ShapeKind::Magnify => &[Magnify, BorderColor, BorderSize, CornerRadius, Shadow],
        ShapeKind::Sticker => &[Emoji, Shadow],
        ShapeKind::Cursor => &[Shadow],
        ShapeKind::SmartEraser => &[],
        ShapeKind::Blur => &[BlurRadius],
        ShapeKind::Pixelate => &[PixelSize],
        ShapeKind::Highlight => &[HighlightColor],
        ShapeKind::Spotlight => &[SpotlightDim, SpotlightEllipse, CornerRadius],
        ShapeKind::Image => &[BorderColor, BorderSize, CornerRadius, Shadow],
    }
}

pub const EMOJIS: &[&str] = &[
    "😀", "😂", "😍", "😎", "🤔", "😮", "😢", "😡", "👍", "👎", "👏", "🙏", "👉", "👈", "👆", "👇",
    "✅", "❌", "⚠️", "❗", "❓", "💡", "🔥", "⭐", "❤️", "💯", "🎉", "🚀", "🐛", "🔒", "📌", "📎",
];

/// Persisted editor settings (`~/.config/waylandshot/editor.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    pub tool: Tool,
    pub styles: BTreeMap<ShapeKind, Style>,
    pub sticker: String,
    pub padding: u32,
    pub padding_color: super::shapes::Color,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            tool: Tool::Draw(ShapeKind::Rectangle),
            styles: BTreeMap::new(),
            sticker: "👍".into(),
            padding: 20,
            padding_color: super::shapes::Color::WHITE,
        }
    }
}

impl EditorConfig {
    fn path() -> Option<PathBuf> {
        Some(crate::config::config_file("editor.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match serde_json::to_string_pretty(self) {
            // Temp file + rename, so a crash mid-write never leaves a truncated editor.json.
            Ok(s) => {
                if let Err(e) = super::io::write_atomic(&path, s.as_bytes()) {
                    log::warn!("editor: could not save {}: {e}", path.display());
                }
            }
            Err(e) => log::warn!("editor: could not serialize settings: {e}"),
        }
    }

    pub fn style(&mut self, kind: ShapeKind) -> &mut Style {
        self.styles
            .entry(kind)
            .or_insert_with(|| Style::default_for(kind))
    }
}

/// Draw a 16×16 tool icon in the current source color (the widget's foreground color).
pub fn draw_icon(cr: &Context, tool: Tool) {
    cr.set_line_width(1.6);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let stroke = |cr: &Context| {
        let _ = cr.stroke();
    };
    let fill = |cr: &Context| {
        let _ = cr.fill();
    };
    let text = |cr: &Context, s: &str, size: f64, bold: bool| {
        let layout = pangocairo::functions::create_layout(cr);
        let mut fd =
            gtk::pango::FontDescription::from_string(if bold { "Sans Bold" } else { "Sans" });
        fd.set_absolute_size(size * gtk::pango::SCALE as f64);
        layout.set_font_description(Some(&fd));
        layout.set_text(s);
        let (ink, _) = layout.pixel_extents();
        cr.move_to(
            8.0 - ink.width() as f64 / 2.0 - ink.x() as f64,
            8.0 - ink.height() as f64 / 2.0 - ink.y() as f64,
        );
        layout
    };
    match tool {
        Tool::Select => {
            // Pointer arrow.
            cr.move_to(4.0, 2.0);
            cr.line_to(4.0, 13.5);
            cr.line_to(6.8, 10.8);
            cr.line_to(8.8, 14.8);
            cr.line_to(10.6, 13.9);
            cr.line_to(8.6, 10.0);
            cr.line_to(12.2, 10.0);
            cr.close_path();
            fill(cr);
        }
        Tool::Crop => {
            cr.move_to(4.5, 1.5);
            cr.line_to(4.5, 11.5);
            cr.line_to(14.5, 11.5);
            cr.move_to(1.5, 4.5);
            cr.line_to(11.5, 4.5);
            cr.line_to(11.5, 14.5);
            stroke(cr);
        }
        Tool::Draw(kind) => match kind {
            ShapeKind::Rectangle => {
                cr.rectangle(2.5, 3.5, 11.0, 9.0);
                stroke(cr);
            }
            ShapeKind::Ellipse => {
                let _ = cr.save();
                cr.translate(8.0, 8.0);
                cr.scale(6.0, 4.8);
                cr.arc(0.0, 0.0, 1.0, 0.0, 2.0 * PI);
                let _ = cr.restore();
                stroke(cr);
            }
            ShapeKind::Freehand => {
                cr.move_to(2.0, 12.0);
                cr.curve_to(4.0, 4.0, 7.0, 4.0, 8.0, 8.0);
                cr.curve_to(9.0, 12.0, 12.0, 12.0, 14.0, 4.0);
                stroke(cr);
            }
            ShapeKind::Line => {
                cr.move_to(2.5, 13.5);
                cr.line_to(13.5, 2.5);
                stroke(cr);
            }
            ShapeKind::Arrow => {
                cr.move_to(2.5, 13.5);
                cr.line_to(11.0, 5.0);
                stroke(cr);
                cr.move_to(14.0, 2.0);
                cr.line_to(7.5, 3.8);
                cr.line_to(12.2, 8.5);
                cr.close_path();
                fill(cr);
            }
            ShapeKind::TextOutline => {
                let l = text(cr, "A", 15.0, true);
                pangocairo::functions::layout_path(cr, &l);
                cr.set_line_width(1.2);
                stroke(cr);
            }
            ShapeKind::TextBackground => {
                cr.rectangle(1.0, 1.0, 14.0, 14.0);
                fill(cr);
                cr.set_operator(gtk::cairo::Operator::Clear);
                let l = text(cr, "T", 12.0, true);
                pangocairo::functions::show_layout(cr, &l);
            }
            ShapeKind::SpeechBalloon => {
                super::shapes::rounded_rect(cr, super::shapes::Rect::new(1.5, 2.0, 13.0, 9.0), 2.5);
                stroke(cr);
                cr.move_to(4.5, 11.0);
                cr.line_to(3.5, 14.5);
                cr.line_to(8.0, 11.0);
                stroke(cr);
            }
            ShapeKind::Step => {
                cr.arc(8.0, 8.0, 7.0, 0.0, 2.0 * PI);
                fill(cr);
                cr.set_operator(gtk::cairo::Operator::Clear);
                let l = text(cr, "1", 10.0, true);
                pangocairo::functions::show_layout(cr, &l);
            }
            ShapeKind::Magnify => {
                cr.arc(6.5, 6.5, 4.5, 0.0, 2.0 * PI);
                stroke(cr);
                cr.set_line_width(2.4);
                cr.move_to(10.0, 10.0);
                cr.line_to(14.0, 14.0);
                stroke(cr);
            }
            ShapeKind::Sticker => {
                cr.arc(8.0, 8.0, 6.5, 0.0, 2.0 * PI);
                stroke(cr);
                cr.arc(5.8, 6.4, 0.9, 0.0, 2.0 * PI);
                fill(cr);
                cr.arc(10.2, 6.4, 0.9, 0.0, 2.0 * PI);
                fill(cr);
                cr.arc(8.0, 8.5, 3.5, 0.2 * PI, 0.8 * PI);
                stroke(cr);
            }
            ShapeKind::Cursor => {
                cr.move_to(4.0, 2.0);
                cr.line_to(4.0, 13.5);
                cr.line_to(6.8, 10.8);
                cr.line_to(8.8, 14.8);
                cr.line_to(10.6, 13.9);
                cr.line_to(8.6, 10.0);
                cr.line_to(12.2, 10.0);
                cr.close_path();
                cr.set_line_width(1.2);
                stroke(cr);
            }
            ShapeKind::SmartEraser => {
                let _ = cr.save();
                cr.translate(8.0, 8.0);
                cr.rotate(-PI / 4.0);
                cr.rectangle(-6.5, -3.5, 13.0, 7.0);
                stroke(cr);
                cr.rectangle(-6.5, -3.5, 5.0, 7.0);
                fill(cr);
                let _ = cr.restore();
            }
            ShapeKind::Blur => {
                // Drop.
                cr.move_to(8.0, 1.5);
                cr.curve_to(8.0, 1.5, 3.0, 7.5, 3.0, 10.0);
                cr.arc_negative(8.0, 10.0, 5.0, PI, 0.0);
                cr.curve_to(13.0, 7.5, 8.0, 1.5, 8.0, 1.5);
                cr.close_path();
                stroke(cr);
            }
            ShapeKind::Pixelate => {
                for (x, y) in [
                    (1.0, 1.0),
                    (8.0, 1.0),
                    (4.5, 4.5),
                    (11.5, 4.5),
                    (1.0, 8.0),
                    (8.0, 8.0),
                    (4.5, 11.5),
                    (11.5, 11.5),
                ] {
                    cr.rectangle(x, y, 3.5, 3.5);
                }
                fill(cr);
            }
            ShapeKind::Highlight => {
                let _ = cr.save();
                cr.translate(8.0, 8.0);
                cr.rotate(PI / 4.0);
                cr.rectangle(-2.5, -7.0, 5.0, 9.0);
                stroke(cr);
                cr.move_to(-2.5, 2.0);
                cr.line_to(0.0, 6.5);
                cr.line_to(2.5, 2.0);
                fill(cr);
                let _ = cr.restore();
                cr.move_to(1.0, 15.0);
                cr.line_to(7.0, 15.0);
                stroke(cr);
            }
            ShapeKind::Spotlight => {
                cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
                cr.rectangle(1.0, 1.0, 14.0, 14.0);
                cr.arc(8.0, 8.0, 4.0, 0.0, 2.0 * PI);
                fill(cr);
            }
            ShapeKind::Image => {
                cr.rectangle(1.5, 2.5, 13.0, 11.0);
                stroke(cr);
                cr.move_to(3.0, 12.0);
                cr.line_to(6.5, 7.5);
                cr.line_to(9.0, 10.0);
                cr.line_to(10.5, 8.5);
                cr.line_to(13.0, 12.0);
                cr.close_path();
                fill(cr);
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_unique_and_resolvable() {
        let tools: Vec<Tool> = Tool::TOOLBAR.iter().flatten().copied().collect();
        let mut keys: Vec<char> = tools.iter().filter_map(|t| t.shortcut()).collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n, "duplicate shortcut");
        for t in tools {
            if let Some(c) = t.shortcut() {
                assert_eq!(Tool::from_shortcut(c.to_ascii_uppercase()), Some(t));
            }
        }
        assert_eq!(
            Tool::from_shortcut('r'),
            Some(Tool::Draw(ShapeKind::Rectangle))
        );
        assert_eq!(Tool::from_shortcut('c'), Some(Tool::Crop));
    }

    #[test]
    fn config_roundtrip() {
        let mut c = EditorConfig::default();
        c.style(ShapeKind::Arrow).border_size = 9.0;
        c.tool = Tool::Draw(ShapeKind::Step);
        let s = serde_json::to_string(&c).unwrap();
        let mut back: EditorConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(back.tool, Tool::Draw(ShapeKind::Step));
        assert_eq!(back.style(ShapeKind::Arrow).border_size, 9.0);
        // Missing fields fall back to defaults.
        let partial: EditorConfig = serde_json::from_str(r#"{"sticker":"🔥"}"#).unwrap();
        assert_eq!(partial.sticker, "🔥");
        assert_eq!(partial.padding, 20);
    }
}
