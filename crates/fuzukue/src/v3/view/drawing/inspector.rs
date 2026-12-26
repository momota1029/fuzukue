//! One compact inspector for point edits. Use a single text field, created
//! once, so that live pointer previews do not overwrite in-flight input.
use super::tools::Command;
use super::*;
use gpui_kit::{component::tooltip::Tooltip, Keystroke};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Number {
    X,
    Y,
    Tension,
}

impl Number {
    fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Tension => tr!("v3-draw-tension-label"),
        }
    }

    fn value(self, object: &Object, active: Option<usize>) -> Option<i32> {
        match self {
            Self::X => Some(object.points.get(active?)?.0),
            Self::Y => Some(object.points.get(active?)?.1),
            Self::Tension => match object.tool {
                Tool::Through { tension, .. } => Some(tension as i32),
                _ => None,
            },
        }
    }
}

// Coordinates share the page jump field's support for Japanese digits.
fn integer(text: &str) -> Option<i32> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 6 {
        return None;
    }
    text.chars().try_fold(0, |n, c| {
        let digit = match c {
            '0'..='9' => c as i32 - '0' as i32,
            '０'..='９' => c as i32 - '０' as i32,
            _ => return None,
        };
        Some(n * 10 + digit)
    })
}

impl Board {
    pub(super) fn number_field(w: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| {
            InputState::new(w, cx).validate(|text, _| {
                text.len() <= 32 && (text.trim().is_empty() || integer(text).is_some())
            })
        })
    }

    pub(super) fn start_number(&mut self, which: Number, w: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_number(w, cx) {
            return;
        }
        let Some(value) = self
            .curve()
            .and_then(|o| which.value(o, self.pick.active()))
        else {
            return;
        };
        self.entry = Some(which);
        self.error.clear();
        self.hover = None;
        self.number.update(cx, |field, cx| {
            field.set_value(value.to_string(), w, cx);
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn finish_number(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(which) = self.entry.take() else {
            return true;
        };
        let (Some(i), Some(o)) = (self.pick.object, self.curve()) else {
            return true;
        };
        let limit = match which {
            Number::X => self.drawing.size.0,
            Number::Y => self.drawing.size.1,
            Number::Tension => 100,
        };
        let value = integer(&self.number.read(cx).value()).filter(|v| (0..=limit).contains(v));
        if let Some(v) = value {
            let mut next = o.clone();
            if which == Number::Tension {
                if let Tool::Through { tension, .. } = &mut next.tool {
                    *tension = v as u8;
                }
            } else if let Some(p) = self.active_point() {
                let by = if which == Number::X {
                    Pt(v - p.0, 0)
                } else {
                    Pt(0, v - p.1)
                };
                next = o.moved_knots(&self.pick.knots, by);
            }
            if self.edit_curve(i, next, self.pick.clone()) {
                self.error.clear();
                self.reveal();
                return true;
            }
        } else {
            self.error = tr!("v3-draw-number-range", n = limit);
        }
        // A rejected value must not silently apply the old coordinates.
        self.entry = Some(which);
        self.number.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
        false
    }

    pub(super) fn number_key(
        &mut self,
        field: Number,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key.key.as_str() {
            "escape" => {
                self.entry = None;
                self.error.clear();
                self.focus.focus(w, cx);
            }
            "enter" | "tab" => {
                if self.finish_number(w, cx) {
                    if key.key == "tab" && field != Number::Tension {
                        self.start_number(
                            if field == Number::X {
                                Number::Y
                            } else {
                                Number::X
                            },
                            w,
                            cx,
                        );
                    } else {
                        self.focus.focus(w, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn tension_press(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() || w.has_marked_text(cx) || !self.finish_number(w, cx) {
            return;
        }
        if let (Some(index), Some(o)) = (self.pick.object, self.curve()) {
            self.drag = Some(Gesture::Tension {
                index,
                x: e.position.x,
                moved: false,
                object: o.clone(),
            });
            self.hover = None;
            self.error.clear();
            self.focus.focus(w, cx);
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn displayed_curve(&self) -> Option<&Object> {
        match &self.drag {
            Some(
                Gesture::Knots { object, .. }
                | Gesture::Insert { object, .. }
                | Gesture::Transform { object, .. }
                | Gesture::Tension { object, .. },
            ) => Some(object),
            _ => self.curve(),
        }
    }

    fn displayed_point(&self) -> Option<usize> {
        match self.drag.as_ref() {
            Some(Gesture::Insert { knot, .. }) => Some(*knot),
            _ => self.pick.active(),
        }
    }

    pub(super) fn numeric(&self, which: Number, cx: &Context<Self>) -> AnyElement {
        let tension = which == Number::Tension;
        let name = which.label();
        let value = self
            .displayed_curve()
            .and_then(|o| which.value(o, self.displayed_point()))
            .unwrap_or_default();
        let row = h_flex()
            .id(name)
            .flex_none()
            .w(px(if tension { 90. } else { 85. }))
            .h(px(30.))
            .gap_1();
        if self.entry == Some(which) {
            return row
                .child(label(name))
                .child(
                    div().flex_1().min_w_0().child(
                        Field::new(&self.number)
                            .small()
                            .id("curve-value")
                            .aria_label(name),
                    ),
                )
                .into_any_element();
        }
        let row = row
            .rounded_md()
            .justify_center()
            .text_size(px(13.))
            .whitespace_nowrap()
            .hover(|v| v.bg(rgb(SOFT)));
        if tension {
            row.relative()
                .cursor(gpui_kit::CursorStyle::ResizeLeftRight)
                .tooltip(|w, cx| Tooltip::new(tr!("v3-draw-tension-tip")).build(w, cx))
                .child(tr!("v3-draw-tension", n = value))
                .child(
                    div()
                        .absolute()
                        .bottom(px(1.))
                        .left(px(5.))
                        .w(px(80.))
                        .h(px(2.))
                        .bg(rgb(LINE))
                        .child(div().h_full().w(px(0.8 * value as f32)).bg(rgb(GREEN))),
                )
                .on_mouse_down(MouseButton::Left, cx.listener(Self::tension_press))
                .into_any_element()
        } else {
            row.cursor_pointer()
                .bg(rgb(0xf3f6f5))
                .child(label(name))
                .child(div().text_color(rgb(INK)).child(value.to_string()))
                .on_click(cx.listener(move |s, _, w, cx| s.start_number(which, w, cx)))
                .into_any_element()
        }
    }

    fn zoom_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .id("drawing-zoom")
            .flex_none()
            .gap_1()
            .tooltip(|w, cx| Tooltip::new(tr!("v3-draw-zoom-tip")).build(w, cx))
            .child(self.button("−", Command::Zoom(-1), cx))
            .child(
                h_flex()
                    .w(px(48.))
                    .justify_center()
                    .child(label(format!("{:.0}%", self.view.zoom * 100.))),
            )
            .child(self.button("+", Command::Zoom(1), cx))
            .child(self.button(tr!("v3-draw-fit"), Command::Zoom(0), cx))
    }

    pub(super) fn inspector(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut row = h_flex()
            .id("drawing-inspector")
            .w_full()
            .h(px(32.))
            .gap_1()
            .overflow_x_scroll()
            .whitespace_nowrap();
        if let Some(path) = &self.pending {
            let n = path.object.points.len();
            row = row
                .child(label(tr!("v3-draw-vertices", n = n)))
                .child(self.button(tr!("v3-draw-finish"), Command::Finish, cx))
                .child(self.button(tr!("v3-draw-stop"), Command::Stop, cx));
            if path.object.tool.through() {
                row = row.child(self.button(tr!("v3-draw-comb"), Command::Comb, cx));
            }
        } else if let Some(o) = self.displayed_curve() {
            let n = o.points.len();
            let selected = if matches!(self.drag, Some(Gesture::Insert { .. })) {
                1
            } else {
                self.pick.knots.len()
            };
            if let Some(original) = self.frame() {
                let frame = Frame::new(o, &self.pick.knots).unwrap_or(original);
                let Pt(width, height) = frame.hi - frame.lo;
                let info = if let Some(Gesture::Transform {
                    angle: Some(deg), ..
                }) = &self.drag
                {
                    format!("{deg:.1}°")
                } else {
                    format!("{width} × {height}")
                };
                return row
                    .child(self.button(tr!("v3-draw-transform-back"), Command::TransformMode, cx))
                    .child(
                        h_flex()
                            .w(px(118.))
                            .flex_none()
                            .justify_center()
                            .child(label(info)),
                    )
                    .child(self.button(
                        tr!("v3-draw-mirror-x"),
                        Command::ChangeShape(Transform::Mirror(true)),
                        cx,
                    ))
                    .child(self.button(
                        tr!("v3-draw-mirror-y"),
                        Command::ChangeShape(Transform::Mirror(false)),
                        cx,
                    ))
                    .child(self.button(
                        tr!("v3-draw-turn-left"),
                        Command::ChangeShape(Transform::Rotate(-90.)),
                        cx,
                    ))
                    .child(self.button(
                        tr!("v3-draw-turn-right"),
                        Command::ChangeShape(Transform::Rotate(90.)),
                        cx,
                    ))
                    .child(self.button(tr!("v3-draw-comb"), Command::Comb, cx))
                    .child(div().flex_1())
                    .child(self.zoom_controls(cx));
            }
            let number = self
                .displayed_point()
                .map_or_else(|| "–".to_owned(), |k| (k + 1).to_string());
            row = row
                .child(self.button("‹", Command::Step(-1), cx))
                .child(
                    h_flex()
                        .flex_none()
                        .w(px(68.))
                        .justify_center()
                        .child(label(format!("{number} / {n}"))),
                )
                .child(self.button("›", Command::Step(1), cx));
            if let Some(k) = self.displayed_point() {
                row = row
                    .child(self.numeric(Number::X, cx))
                    .child(self.numeric(Number::Y, cx));
                if selected > 1 {
                    row = row
                        .child(label(tr!("v3-draw-vertices", n = selected)))
                        .child(self.button(tr!("v3-draw-align-x"), Command::Align(true), cx))
                        .child(self.button(tr!("v3-draw-align-y"), Command::Align(false), cx));
                } else if o.endpoint(k) {
                    row = row.child(self.button(tr!("v3-draw-extend"), Command::Extend, cx));
                } else if o.closed() {
                    row = row.child(self.button(tr!("v3-draw-cut"), Command::ToggleClosed, cx));
                } else {
                    row = row.child(self.button(tr!("v3-draw-split"), Command::Split, cx));
                }
                row = row.child(self.button(tr!("v3-draw-whole"), Command::Whole, cx));
            } else {
                row = row
                    .child(self.button(tr!("v3-draw-all-knots"), Command::All, cx))
                    .child(self.button(tr!("v3-draw-reverse"), Command::Reverse, cx));
            }
            row = row.child(self.button(tr!("v3-draw-comb"), Command::Comb, cx));
            if self.pick.knots.iter().any(|&k| !o.endpoint(k)) {
                row = row.child(self.button(tr!("v3-draw-corner"), Command::Corner, cx));
            }
            if selected != 1 && Frame::new(o, &self.pick.knots).is_some() {
                row = row.child(self.button(tr!("v3-draw-transform"), Command::TransformMode, cx));
            }
        } else if let Some(graph) = self.selected().and_then(|o| o.graph.as_ref()) {
            row = row
                .child(self.button(tr!("v3-draw-edit-plot"), Command::Plot, cx))
                .child(
                    label(graph.text().lines().next().unwrap_or_default().to_string())
                        .ml_2()
                        .max_w(px(235.))
                        .truncate(),
                );
        } else {
            let Pt(width, height) = self.drawing.size;
            row = row.child(label(format!("{width} × {height}   ·   1000 = 1 em")).ml_2());
            if self.selected().is_none() {
                if !self.drawing.objects.is_empty() {
                    row = row.child(self.button(tr!("v3-draw-copy"), Command::Copy, cx));
                }
                row = row.child(self.button(tr!("v3-draw-paste"), Command::Paste, cx));
            }
            if self
                .selected()
                .is_some_and(|o| matches!(o.tool, Tool::Line | Tool::Pen | Tool::Polygon))
            {
                row = row.child(self.button(tr!("v3-draw-smooth"), Command::Smooth, cx));
            }
        }
        if self.pending.is_none() && self.pick.knots.is_empty() && self.drawing.objects.len() > 1 {
            row = row.child(self.button(tr!("v3-draw-cycle"), Command::Cycle(true), cx));
            if self.pick.object.is_some() {
                row = row
                    .child(self.button(tr!("v3-draw-lower"), Command::Restack(false), cx))
                    .child(self.button(tr!("v3-draw-raise"), Command::Restack(true), cx));
            }
        }
        row.child(div().flex_1()).child(self.zoom_controls(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_accept_full_width_digits_without_truncating() {
        assert_eq!(integer("　９9００１ "), Some(99001));
        assert_eq!(integer("0"), Some(0));
        for s in ["", " ", "-1", "2.3", "1 2", "1e3", "1234567", "一"] {
            assert_eq!(integer(s), None);
        }
    }
}
