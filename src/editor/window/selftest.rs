//! Scripted interaction test driving the real event handlers (`examples/editor.rs --selftest`).

use std::rc::Rc;

use gtk::gdk;
use gtk::prelude::*;

use super::{Drag, Editor};
use crate::editor::shapes::{Point, Rect, ShapeKind};
use crate::editor::tools::Tool;

impl Editor {
    fn sim_drag(self: &Rc<Self>, a: Point, b: Point) {
        let (wa, wb) = (self.to_widget(a), self.to_widget(b));
        let none = gdk::ModifierType::empty();
        self.drag_begin(wa.x, wa.y, none);
        self.drag_update((wa.x + wb.x) / 2.0, (wa.y + wb.y) / 2.0, none);
        self.drag_update(wb.x, wb.y, none);
        self.drag_end();
    }

    /// Returns a list of (check, passed) results.
    pub fn selftest(self: &Rc<Self>) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        let mut check = |name: &str, ok: bool| out.push((name.to_string(), ok));
        let near = |a: Rect, b: Rect| {
            (a.x - b.x).abs() < 1.0
                && (a.y - b.y).abs() < 1.0
                && (a.w - b.w).abs() < 1.0
                && (a.h - b.h).abs() < 1.0
        };
        let n0 = self.st.borrow().doc.shapes.len();
        let size0 = (self.st.borrow().doc.width(), self.st.borrow().doc.height());

        // Draw a rectangle.
        self.set_tool(Tool::Draw(ShapeKind::Rectangle));
        self.sim_drag(Point::new(100.0, 100.0), Point::new(300.0, 250.0));
        let r = self.st.borrow().selected_shape().map(|s| s.rect());
        check(
            "create rectangle",
            self.st.borrow().doc.shapes.len() == n0 + 1,
        );
        check(
            "rectangle geometry",
            r.is_some_and(|r| near(r, Rect::new(100.0, 100.0, 200.0, 150.0))),
        );
        check(
            "drag state cleared",
            matches!(self.st.borrow().drag, Drag::None),
        );

        // Undo / redo.
        self.undo();
        check("undo create", self.st.borrow().doc.shapes.len() == n0);
        self.redo();
        check("redo create", self.st.borrow().doc.shapes.len() == n0 + 1);
        let id = self.st.borrow().doc.shapes.last().map(|s| s.id).unwrap();

        // Click without drag discards (and leaves no undo step behind).
        let undo_before = self.st.borrow().doc.rev;
        self.sim_drag(Point::new(500.0, 500.0), Point::new(500.5, 500.5));
        check(
            "click discards rectangle",
            self.st.borrow().doc.shapes.len() == n0 + 1,
        );
        check(
            "discard keeps revision",
            self.st.borrow().doc.rev == undo_before,
        );

        // Move with the select tool.
        self.set_tool(Tool::Select);
        self.sim_drag(Point::new(150.0, 101.0), Point::new(170.0, 121.0));
        let r = self.st.borrow().doc.get(id).map(|s| s.rect());
        check(
            "move",
            r.is_some_and(|r| near(r, Rect::new(120.0, 120.0, 200.0, 150.0))),
        );
        check("selected after move", self.st.borrow().selected == Some(id));

        // Resize via bottom-right handle.
        self.sim_drag(Point::new(320.0, 270.0), Point::new(370.0, 290.0));
        let r = self.st.borrow().doc.get(id).map(|s| s.rect());
        check(
            "resize",
            r.is_some_and(|r| near(r, Rect::new(120.0, 120.0, 250.0, 170.0))),
        );

        // Duplicate + delete + z-order.
        self.duplicate();
        check("duplicate", self.st.borrow().doc.shapes.len() == n0 + 2);
        self.reorder(super::Reorder::Back);
        check(
            "send to back",
            self.st.borrow().doc.shapes.first().map(|s| s.id) == self.st.borrow().selected,
        );
        self.delete_selected();
        check("delete", self.st.borrow().doc.shapes.len() == n0 + 1);
        self.select(Some(id));
        self.nudge(Point::new(1.0, 0.0));
        check(
            "nudge",
            self.st
                .borrow()
                .doc
                .get(id)
                .is_some_and(|s| s.rect().x == 121.0),
        );

        // Style change applies to the selected shape and is one undo step.
        let rev = self.st.borrow().doc.rev;
        self.set_style(|s| s.border_size = 9.0);
        self.set_style(|s| s.border_size = 10.0);
        check(
            "style applied",
            self.st
                .borrow()
                .doc
                .get(id)
                .is_some_and(|s| s.style.border_size == 10.0),
        );
        self.undo();
        check(
            "style undo is one step",
            self.st
                .borrow()
                .doc
                .get(id)
                .is_some_and(|s| s.style.border_size != 10.0 && s.style.border_size != 9.0)
                && self.st.borrow().doc.rev == rev,
        );

        // Steps auto-increment.
        self.set_tool(Tool::Draw(ShapeKind::Step));
        let first = self.st.borrow().doc.next_step;
        self.sim_drag(Point::new(600.0, 100.0), Point::new(600.0, 100.0));
        self.sim_drag(Point::new(650.0, 100.0), Point::new(650.0, 100.0));
        let nums: Vec<u32> = self
            .st
            .borrow()
            .doc
            .shapes
            .iter()
            .rev()
            .take(2)
            .map(|s| s.number)
            .collect();
        check("step numbers", nums == vec![first + 1, first]);

        // Blur region.
        self.set_tool(Tool::Draw(ShapeKind::Pixelate));
        self.sim_drag(Point::new(700.0, 300.0), Point::new(800.0, 380.0));
        check(
            "pixelate created",
            self.st
                .borrow()
                .doc
                .shapes
                .last()
                .is_some_and(|s| s.kind == ShapeKind::Pixelate),
        );

        // Text: click creates and opens the editor; typing updates the shape.
        self.set_tool(Tool::Draw(ShapeKind::TextBackground));
        self.sim_drag(Point::new(400.0, 600.0), Point::new(400.0, 600.0));
        let editor = self.text_editor.borrow().clone();
        check(
            "text editor opened",
            editor.is_some() && self.st.borrow().editing_text.is_some(),
        );
        if let Some((pop, view)) = editor {
            view.buffer().set_text("Hello editor");
            let tid = self.st.borrow().editing_text.unwrap();
            let fits = self
                .st
                .borrow()
                .doc
                .get(tid)
                .is_some_and(|s| s.text == "Hello editor" && s.rect().w > 40.0);
            check("text typed + auto size", fits);
            pop.popdown();
            check(
                "text editor closed",
                self.st.borrow().editing_text.is_none(),
            );
            check("text kept", self.st.borrow().doc.get(tid).is_some());
        }
        // Empty text box is dropped.
        let n = self.st.borrow().doc.shapes.len();
        self.sim_drag(Point::new(100.0, 650.0), Point::new(100.0, 650.0));
        let editor = self.text_editor.borrow().clone();
        if let Some((pop, _)) = editor {
            pop.popdown();
        }
        check("empty text dropped", self.st.borrow().doc.shapes.len() == n);

        // Crop and undo.
        self.set_tool(Tool::Crop);
        self.sim_drag(Point::new(50.0, 50.0), Point::new(650.0, 450.0));
        check(
            "crop rect",
            self.st
                .borrow()
                .crop
                .is_some_and(|c| near(c, Rect::new(50.0, 50.0, 600.0, 400.0))),
        );
        let pos = self.st.borrow().doc.get(id).map(|s| s.rect().tl());
        self.apply_crop();
        let st = self.st.borrow();
        check("crop size", (st.doc.width(), st.doc.height()) == (600, 400));
        check(
            "crop shifts shapes",
            st.doc.get(id).map(|s| s.rect().tl()) == pos.map(|p| p.sub(Point::new(50.0, 50.0))),
        );
        check(
            "export size after crop",
            st.doc.export().dimensions() == (600, 400),
        );
        drop(st);
        self.undo();
        check(
            "undo crop",
            (self.st.borrow().doc.width(), self.st.borrow().doc.height()) == size0,
        );

        // Canvas ops.
        self.pad(10, crate::editor::shapes::Color::WHITE);
        check("padding", self.st.borrow().doc.width() == size0.0 + 20);
        self.undo();
        self.flatten("Rotate", |i| image::imageops::rotate90(&i));
        check(
            "rotate flattens",
            (self.st.borrow().doc.width(), self.st.borrow().doc.height()) == (size0.1, size0.0)
                && self.st.borrow().doc.shapes.is_empty(),
        );
        self.undo();
        check("undo rotate", self.st.borrow().doc.shapes.len() > n0);

        // Edit-text action (F2 / context menu) must not hold a state borrow across the editor.
        self.set_tool(Tool::Select);
        let tid = self
            .st
            .borrow()
            .doc
            .shapes
            .iter()
            .find(|s| s.kind.is_text() && !s.text.is_empty())
            .map(|s| s.id);
        if let Some(tid) = tid {
            self.select(Some(tid));
            self.actions.activate_action("edit-text", None);
            check(
                "edit-text action",
                self.st.borrow().editing_text == Some(tid),
            );
            let editor = self.text_editor.borrow().clone();
            if let Some((pop, _)) = editor {
                pop.popdown();
            }

            // Double click on text: the move drag started by the second press is dropped and
            // the text edit stays one undo step.
            let (orig_text, c) = {
                let st = self.st.borrow();
                let s = st.doc.get(tid).unwrap();
                (s.text.clone(), s.bounds().center())
            };
            let wc = self.to_widget(c);
            self.drag_begin(wc.x, wc.y, gdk::ModifierType::empty());
            self.clicked(gdk::BUTTON_PRIMARY, 2, wc.x, wc.y);
            check(
                "double click cancels move",
                matches!(self.st.borrow().drag, Drag::None),
            );
            self.drag_end();
            let editor = self.text_editor.borrow().clone();
            if let Some((pop, view)) = editor {
                view.buffer().set_text("Changed");
                pop.popdown();
            }
            self.undo();
            check(
                "text edit undo",
                self.st
                    .borrow()
                    .doc
                    .get(tid)
                    .is_some_and(|s| s.text == orig_text),
            );
        }

        // Crop: starting in the margin clamps to the image; a double click applies the crop
        // and the still running drag must not bring the crop rectangle back.
        self.set_tool(Tool::Crop);
        self.sim_drag(Point::new(-20.0, -20.0), Point::new(100.0, 80.0));
        check(
            "crop from margin",
            self.st
                .borrow()
                .crop
                .is_some_and(|c| near(c, Rect::new(0.0, 0.0, 100.0, 80.0))),
        );
        let wc = self.to_widget(Point::new(50.0, 40.0));
        let none = gdk::ModifierType::empty();
        self.drag_begin(wc.x, wc.y, none);
        self.clicked(gdk::BUTTON_PRIMARY, 2, wc.x, wc.y);
        self.drag_update(wc.x + 30.0, wc.y + 30.0, none);
        self.drag_end();
        check(
            "double click crop",
            self.st.borrow().crop.is_none()
                && matches!(self.st.borrow().drag, Drag::None)
                && self.st.borrow().doc.width() == 100,
        );
        self.undo();

        // After saving, further style edits mark the document modified again.
        self.set_tool(Tool::Select);
        self.select(Some(id));
        self.set_style(|s| s.border_size = 3.0);
        self.st
            .borrow_mut()
            .mark_saved(std::env::temp_dir().join("waylandshot-selftest.png"));
        self.set_style(|s| s.border_size = 4.0);
        check("modified after save", self.st.borrow().modified());

        // Zoom.
        self.set_zoom(2.0, None);
        check("zoom 200%", (self.st.borrow().zoom - 2.0).abs() < 1e-9);
        self.zoom_step(-1, None);
        check("zoom step", (self.st.borrow().zoom - 1.5).abs() < 1e-9);
        self.zoom_fit(false);
        check("modified flag", self.st.borrow().modified());

        // Leave a selected speech balloon on screen for visual inspection.
        self.set_tool(Tool::Select);
        let mut b = crate::editor::shapes::Shape::new(
            0,
            ShapeKind::SpeechBalloon,
            Point::new(700.0, 150.0),
            crate::editor::shapes::Style::default_for(ShapeKind::SpeechBalloon),
        );
        b.text = "Selected balloon".into();
        b.auto_size = true;
        b.fit_text();
        self.add_shapes(vec![b]);
        let bid = self.st.borrow().doc.shapes.last().map(|s| s.id);
        self.select(bid);
        out
    }
}
