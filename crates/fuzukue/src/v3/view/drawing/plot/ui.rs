use super::*;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{canvas, fill, point, CursorStyle, PathBuilder, PinchEvent, ScrollEvent};

const COEFFICIENTS: [&str; 3] = ["a", "b", "c"];

fn short_value(v: f64) -> String {
    if v != 0. && v.abs() < 0.0001 {
        format!("{v:.4e}")
    } else {
        format!("{v:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

// Keep the preview, coefficients and ranges mounted while typing. All
// in-progress edits (including invalid ones) stay inside the sheet.
impl Sheet {
    fn button(&self, title: &'static str, action: Action, cx: &Context<Board>) -> AnyElement {
        let on = match action {
            Action::Axes => self.graph.axes,
            Action::Grid => self.graph.grid,
            Action::Crossings => self.intersections,
            Action::Arm(i) => self.drag_field == Some(i),
            _ => false,
        };
        let enabled = match action {
            Action::Save | Action::Code => self.error.is_none() && self.visible,
            Action::Add => self.graph.rows.len() < COLORS.len(),
            Action::Remove => self.graph.rows.len() > 1 && self.error.is_none(),
            Action::History(redo) => self.history.available(redo),
            Action::Fit | Action::EqualScale | Action::Bind => self.error.is_none(),
            Action::Fix | Action::Compare => {
                self.error.is_none()
                    && (!matches!(action, Action::Compare) || self.graph.rows.len() < COLORS.len())
                    && self
                        .drag_field
                        .is_some_and(|i| self.graph.uses_field(self.active, i))
            }
            _ => true,
        };
        let primary = matches!(action, Action::Save);
        h_flex()
            .id(if matches!(action, Action::Arm(_)) {
                format!("plot-arm-{title}")
            } else {
                title.to_owned()
            })
            .h(px(30.))
            .px(px(if matches!(action, Action::Key(_) | Action::Bind) {
                4.5
            } else {
                8.
            }))
            .flex_none()
            .rounded_md()
            .whitespace_nowrap()
            .text_size(px(13.))
            .text_color(rgb(INK))
            .when(on, |v| {
                v.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
            })
            .when(matches!(action, Action::Arm(_)), |v| {
                v.w(px(30.))
                    .h(px(26.))
                    .justify_center()
                    .text_size(px(15.))
                    .font_semibold()
                    .when(on, |v| {
                        v.bg(gpui_kit::rgb(GREEN))
                            .text_color(gpui_kit::rgb(0xffffff))
                    })
                    .when(!on, |v| {
                        v.border_1().border_color(rgb(LINE)).text_color(rgb(GREEN))
                    })
                    .tooltip(move |w, cx| {
                        Tooltip::new(tr!("v3-draw-plot-pull-tip", name = title)).build(w, cx)
                    })
            })
            .when(matches!(action, Action::Bind), |v| {
                v.text_color(rgb(GREEN))
                    .border_1()
                    .border_color(rgb(LINE))
                    .h(px(25.))
                    .tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-bind-tip")).build(w, cx))
            })
            .when(matches!(action, Action::Fix), |v| {
                v.tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-fix-tip")).build(w, cx))
            })
            .when(matches!(action, Action::Compare), |v| {
                v.tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-compare-tip")).build(w, cx))
            })
            .when(primary, |v| {
                v.bg(gpui_kit::rgb(0x126759))
                    .text_color(gpui_kit::rgb(0xffffff))
                    .px_4()
            })
            .child(title)
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .when(matches!(action, Action::Crossings), |v| {
                v.tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-crossings-tip")).build(w, cx))
            })
            .when(matches!(action, Action::EqualScale), |v| {
                v.tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-equal-tip")).build(w, cx))
            })
            .when(!enabled, |v| v.opacity(0.4))
            .when(enabled, |v| {
                v.cursor_pointer()
                    .when(!on && !primary, |v| v.hover(|s| s.bg(rgb(SOFT))))
                    .on_click(cx.listener(move |s, _, w, cx| s.plot_action(action, w, cx)))
            })
            .into_any_element()
    }

    fn toolbar(&self, cx: &Context<Board>) -> impl IntoElement {
        let mut row = h_flex()
            .id("graph-toolbar")
            .h(px(32.))
            .w_full()
            .gap_1()
            .overflow_x_scroll()
            .child(
                label(tr!("v3-draw-plot-title"))
                    .text_color(rgb(INK))
                    .font_semibold()
                    .mr_2()
                    .flex_none(),
            );
        for (name, eq) in [
            (tr!("v3-draw-plot-wave"), DEFAULT_FORMULA),
            (tr!("v3-draw-plot-parabola"), "y = a (x - b)^2 + c"),
            (tr!("v3-draw-plot-reciprocal"), "y = a / (x - b) + c"),
            (tr!("v3-draw-plot-circle"), "(a cos(t) + b, a sin(t) + c)"),
            (tr!("v3-draw-plot-orbit"), "(a cos(3t), 2 sin(2t))"),
        ] {
            row = row.child(self.button(name, Action::Example(eq), cx));
        }
        row.child(div().flex_1())
            .child(self.button(tr!("v3-undo"), Action::History(false), cx))
            .child(self.button(tr!("v3-draw-redo"), Action::History(true), cx))
            .child(self.button(tr!("v3-draw-plot-axes"), Action::Axes, cx))
            .child(self.button(tr!("v3-draw-plot-grid"), Action::Grid, cx))
            .child(self.button("−", Action::Zoom(1.25), cx))
            .child(self.button("+", Action::Zoom(0.8), cx))
            .child(self.button(tr!("v3-draw-plot-range"), Action::Reset, cx))
    }

    fn coefficient(&self, i: usize, cx: &Context<Board>) -> impl IntoElement {
        let name = COEFFICIENTS[i];
        let r = self.coefficient_range(i);
        let t = (0.5 + 0.5 * self.graph.params[i] / r) as f32;
        let track = self.tracks[i].clone();
        h_flex()
            .w_full()
            .h(px(31.))
            .gap_2()
            .child(self.button(name, Action::Arm(i), cx))
            .child(
                div()
                    .relative()
                    .id(format!("coef-{name}"))
                    .flex_1()
                    .h(px(26.))
                    .mx_1()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_prepaint(move |bounds, _, _| track.set(Some(bounds)))
                    .child(
                        div()
                            .absolute()
                            .top(px(11.))
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(LINE)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(11.))
                            .w(relative(t))
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(GREEN)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(t))
                            .ml(-px(7.))
                            .top(px(6.))
                            .size(px(14.))
                            .rounded_full()
                            .bg(rgb(PAPER))
                            .border_2()
                            .border_color(rgb(GREEN)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |board, e: &MouseDownEvent, w, cx| {
                            if w.has_marked_text(cx) {
                                return;
                            }
                            w.prevent_default();
                            if let Some(sheet) = board.plot.as_mut() {
                                sheet.drag = Some(Drag::Coefficient(i, r));
                                sheet.motion(e.position, false, w, cx);
                            }
                        }),
                    ),
            )
            .child(
                div().w(px(82.)).child(
                    Field::new(&self.fields[i])
                        .small()
                        .id(name)
                        .aria_label(name),
                ),
            )
    }

    fn sidebar(&self, cx: &Context<Board>) -> impl IntoElement {
        let mut rows = h_flex().w_full().gap_1().h(px(31.));
        for i in 0..self.graph.rows.len() {
            rows = rows.child(
                h_flex()
                    .id(format!("equation-row-{i}"))
                    .w(px(25.))
                    .h(px(25.))
                    .justify_center()
                    .text_size(px(12.))
                    .rounded_md()
                    .cursor_pointer()
                    .border_1()
                    .border_color(gpui_kit::rgb(self.styles[i].color))
                    .when(i == self.active, |v| {
                        v.bg(gpui_kit::rgb(self.styles[i].color))
                            .text_color(gpui_kit::rgb(0xffffff))
                    })
                    .when(i != self.active, |v| v.text_color(rgb(INK)))
                    .child((i + 1).to_string())
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.plot_action(Action::Select(i), w, cx)),
                    ),
            );
        }
        if self.graph.rows.len() == 1 {
            rows = rows.child(label(tr!("v3-draw-plot-lines")).truncate().ml_1());
        }
        rows = rows
            .child(div().flex_1())
            .when(self.graph.rows.len() > 1, |v| {
                v.child(self.button(tr!("v3-delete"), Action::Remove, cx))
            })
            .child(self.button(tr!("v3-draw-plot-add"), Action::Add, cx));
        let mut keys = h_flex()
            .w_full()
            .h(px(30.))
            .id("math-keys")
            .justify_between()
            .overflow_x_scroll();
        for key in ["π", "²", "√", "sin", "cos", "tan", "ln", "log"] {
            keys = keys.child(self.button(key, Action::Key(key), cx));
        }
        keys = keys.child(self.button(tr!("v3-draw-plot-bind"), Action::Bind, cx));
        let mut palette = h_flex().gap_1().h(px(28.));
        for color in COLORS {
            palette = palette.child(
                div()
                    .id(format!("plot-ink-{color:x}"))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .flex_none()
                    .size(px(22.))
                    .tooltip(|w, cx| Tooltip::new(tr!("v3-draw-plot-color")).build(w, cx))
                    .rounded_full()
                    .border_2()
                    .p(px(2.))
                    .cursor_pointer()
                    .border_color(rgb(if self.styles[self.active].color == color {
                        INK
                    } else {
                        PAPER
                    }))
                    .child(div().size_full().rounded_full().bg(gpui_kit::rgb(color)))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.plot_action(Action::Ink(color), w, cx)),
                    ),
            );
        }
        palette = palette.child(div().flex_1());
        for (width, label) in [
            (45, tr!("v3-draw-thin")),
            (80, tr!("v3-draw-normal")),
            (160, tr!("v3-draw-bold")),
        ] {
            let active = self.styles[self.active].width == width;
            palette = palette.child(
                h_flex()
                    .id(format!("plot-width-{width}"))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .flex_none()
                    .w(px(28.))
                    .h(px(24.))
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |v| v.bg(rgb(SOFT)))
                    .hover(|s| s.bg(rgb(SOFT)))
                    .child(
                        div()
                            .w(px(18.))
                            .h(px(width as f32 / 40.))
                            .rounded_full()
                            .bg(rgb(if active { GREEN } else { INK })),
                    )
                    .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.plot_action(Action::Width(width), w, cx)),
                    ),
            );
        }
        v_flex()
            .h_full()
            .w(px(273.))
            .flex_none()
            .gap_1()
            .child(rows)
            .child(
                div().min_h_0().flex_1().w_full().child(
                    Editor::new(&self.editor)
                        .h_full()
                        .w_full()
                        .font_family(self.font.clone())
                        .aria_label(tr!("v3-draw-plot-formula")),
                ),
            )
            .child(keys)
            .child(palette)
            .child(line())
            .child(self.coefficient(0, cx))
            .child(self.coefficient(1, cx))
            .child(self.coefficient(2, cx))
    }

    fn ranges(&self) -> impl IntoElement {
        let mut row = h_flex()
            .id("plot-bounds")
            .w_full()
            .h(px(34.))
            .gap_1()
            .overflow_x_scroll();
        for (i, name) in ["x min", "x max", "y min", "y max"].into_iter().enumerate() {
            if i % 2 == 0 {
                row = row.child(
                    label(if i == 0 { "x" } else { "y" })
                        .text_color(rgb(INK))
                        .font_semibold()
                        .mx_1(),
                );
            } else {
                row = row.child(label("…"));
            }
            row = row.child(
                div().flex_1().min_w(px(65.)).child(
                    Field::new(&self.fields[3 + i])
                        .small()
                        .id(name)
                        .aria_label(name),
                ),
            );
        }
        row
    }

    fn preview(&self, tone: Tone, cx: &Context<Board>) -> impl IntoElement {
        let size = self.end - self.start;
        let object = self.graph.clone().object(Pt(0, 0), size, self.styles[0]);
        let scene = Drawing {
            size,
            objects: vec![object],
        };
        let marks = self.marks.clone();
        let grip = match self.drag {
            Some(Drag::Pull { grip, .. }) => Some(grip),
            None => self.cursor.and_then(|at| self.grip_at(at)),
            _ => None,
        };
        let armed = self.drag_field.filter(|_| self.error.is_none());
        let nearby = self.nearby_mark().filter(|_| armed.is_none());
        let trace = nearby.map(|p| self.graph.limits.world(p)).or_else(|| {
            self.cursor
                .filter(|_| armed.is_none())
                .and_then(|p| self.graph.trace(self.active, p))
        });
        let marker = nearby.or_else(|| trace.and_then(|p| self.graph.position(p)));
        let color = tone.display_rgb(self.styles[self.active].color);
        let handle = grip.map(|g| (g, self.graph.params[g.field], self.styles[g.row].color));
        let readout = if let Some((g, value, _)) = handle {
            let name = COEFFICIENTS[g.field];
            if !g.used {
                tr!("v3-draw-plot-pull-unused", name = name).to_string()
            } else if g.direction().is_none() {
                tr!("v3-draw-plot-pull-static").to_string()
            } else if matches!(self.drag, Some(Drag::Pull { blocked: true, .. })) {
                tr!("v3-draw-plot-pull-end").to_string()
            } else if value == g.origin {
                format!("#{}     {name} = {}", g.row + 1, short_value(value))
            } else {
                format!(
                    "#{}     {name}    {}  →  {}",
                    g.row + 1,
                    short_value(g.origin),
                    short_value(value)
                )
            }
        } else if let Some(i) = armed {
            tr!("v3-draw-plot-pull-ready", name = COEFFICIENTS[i]).to_string()
        } else {
            trace
                .map(|[x, y]| {
                    if nearby.is_some() {
                        format!(
                            "{}   x ≈ {x:.4}    y ≈ {y:.4}",
                            tr!("v3-draw-plot-crossings")
                        )
                    } else {
                        format!("#{}     x = {x:.4}      y = {y:.4}", self.active + 1)
                    }
                })
                .unwrap_or_else(|| tr!("v3-draw-plot-read").to_string())
        };
        let bounds = self.bounds.clone();
        let owner = cx.weak_entity();
        v_flex()
            .h_full()
            .min_w(px(300.))
            .flex_1()
            .gap_1()
            .child(
                h_flex()
                    .h(px(31.))
                    .gap_1()
                    .child(label(readout).flex_1().min_w_0().truncate())
                    .child(self.button(tr!("v3-draw-plot-crossings"), Action::Crossings, cx))
                    .child(self.button(tr!("v3-draw-plot-fit"), Action::Fit, cx))
                    .child(self.button("1∶1", Action::EqualScale, cx)),
            )
            .child(
                div()
                    .id("graph-view")
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .bg(rgb(0xf3f6f5))
                    .cursor(if self.drag.is_some() {
                        CursorStyle::ClosedHand
                    } else if grip.and_then(Grip::direction).is_some() {
                        CursorStyle::OpenHand
                    } else {
                        CursorStyle::Crosshair
                    })
                    .on_scroll(cx.listener(|s, e: &ScrollEvent, w, cx| {
                        let delta = f32::from(e.delta.pixel_delta(px(16.)).y);
                        if delta != 0. {
                            s.plot_zoom(
                                e.position,
                                2f64.powf((-delta as f64 / 160.).clamp(-1., 1.)),
                                w,
                                cx,
                            );
                        }
                    }))
                    .on_pinch(cx.listener(|s, e: &PinchEvent, w, cx| {
                        s.plot_zoom(e.position, 1. / (1. + e.delta as f64).max(0.1), w, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, w, cx| {
                            if w.has_marked_text(cx) {
                                return;
                            }
                            if let Some(sheet) = s.plot.as_mut() {
                                if let Some(at) = sheet.relative(e.position) {
                                    w.prevent_default();
                                    sheet.press(at, w, cx);
                                }
                            }
                        }),
                    )
                    .child(scene.preview(tone, None, self.bounds.clone()))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_, (), w, _| {
                                if let Some(b) = bounds.get() {
                                    let mut dot = |[u, v]: [f64; 2], r: f32, ink| {
                                        let center = b.origin
                                            + point(
                                                b.size.width * u as f32,
                                                b.size.height * v as f32,
                                            );
                                        let pad = point(px(r), px(r));
                                        w.paint_quad(
                                            fill(
                                                Bounds::from_corners(center - pad, center + pad),
                                                ink,
                                            )
                                            .corner_radii(px(r)),
                                        );
                                    };
                                    let ink = gpui_kit::rgb(tone.display_rgb(INK));
                                    for p in marks {
                                        dot(p, 4.5, tone.background());
                                        dot(p, 3.5, ink);
                                        dot(p, 2., tone.background());
                                    }
                                    if let Some(p) = marker {
                                        dot(p, 6., tone.background());
                                        dot(
                                            p,
                                            4.,
                                            if nearby.is_some() {
                                                ink
                                            } else {
                                                gpui_kit::rgb(color)
                                            },
                                        );
                                    }
                                    if let Some((grip, value, color)) = handle {
                                        paint_grip(w, b, tone, grip, value, color);
                                    }
                                }
                                let moving = owner.clone();
                                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                                    if phase.capture() {
                                        let _ = moving.update(cx, |s, cx| {
                                            if let Some(sheet) = s.plot.as_mut() {
                                                sheet.motion(
                                                    e.position,
                                                    e.pressed_button != Some(MouseButton::Left),
                                                    w,
                                                    cx,
                                                );
                                            }
                                        });
                                    }
                                });
                                w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                                    if phase.capture() && e.button == MouseButton::Left {
                                        let _ = owner.update(cx, |s, cx| {
                                            if let Some(sheet) =
                                                s.plot.as_mut().filter(|p| p.drag.is_some())
                                            {
                                                sheet.motion(e.position, true, w, cx);
                                            }
                                        });
                                    }
                                });
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    ),
            )
            .child(self.ranges())
    }

    pub(in super::super) fn render(
        &self,
        board: &Board,
        w: &Window,
        cx: &Context<Board>,
    ) -> AnyElement {
        let ready = self.error.is_none() && self.visible;
        let hint = if !board.error.is_empty() {
            board.error.clone()
        } else if let Some(error) = self.error {
            message(error)
        } else if !self.visible {
            tr!("v3-draw-plot-outside").to_string()
        } else if self.drag_field.is_some() {
            tr!("v3-draw-plot-pull-hint").to_string()
        } else {
            tr!("v3-draw-plot-edit-hint").to_string()
        };
        let height = (w.viewport_size().height - px(269.)).clamp(px(282.), px(383.));
        v_flex()
            .w_full()
            .gap_2()
            .track_focus(&board.focus)
            .child(self.toolbar(cx))
            .child(
                h_flex()
                    .id("plot-body")
                    .w_full()
                    .h(height)
                    .gap_3()
                    .overflow_x_scroll()
                    .child(self.sidebar(cx))
                    .child(div().h_full().w(px(1.)).bg(rgb(LINE)))
                    .child(self.preview(board.tone(cx), cx)),
            )
            .child(line())
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        label(hint.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(!ready || !board.error.is_empty(), |s| {
                                s.text_color(rgb(0xb42318))
                            })
                            .id("plot-hint")
                            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
                    )
                    .when(self.drag_field.is_some(), |v| {
                        v.child(self.button(tr!("v3-draw-plot-compare"), Action::Compare, cx))
                            .child(self.button(tr!("v3-draw-plot-fix"), Action::Fix, cx))
                    })
                    .child(self.button(tr!("v3-draw-plot-code"), Action::Code, cx))
                    .child(self.button(tr!("v3-draw-revert"), Action::Discard, cx))
                    .child(self.button(tr!("v3-draw-plot-done"), Action::Save, cx)),
            )
            .into_any_element()
    }
}

impl Board {
    fn plot_zoom(
        &mut self,
        at: Point<Pixels>,
        factor: f64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_marked_text(cx) {
            return;
        }
        if let Some(sheet) = self.plot.as_mut().filter(|s| s.drag.is_none()) {
            if let Some(anchor) = sheet.relative(at) {
                sheet.view(sheet.graph.limits.zoom(factor, anchor), Edit::Zoom, w, cx);
                cx.stop_propagation();
                cx.notify();
            }
        }
    }
}

// Screen-space guides are only drawn in the sheet. The drawing itself
// contains just the new coefficient, so nothing extra reaches the page.
fn paint_grip(w: &mut Window, bounds: Bounds<Pixels>, tone: Tone, g: Grip, value: f64, color: u32) {
    let pos = |[x, y]: [f64; 2]| {
        bounds.origin + point(bounds.size.width * x as f32, bounds.size.height * y as f32)
    };
    let center = pos(g.position(value));
    let start = pos(g.at);
    let direction = g.direction();
    let color = gpui_kit::rgb(tone.display_rgb(if direction.is_some() { color } else { 0x60757a }));
    let paper = tone.background();
    let dot = |w: &mut Window, p: Point<Pixels>, r: f32, ink| {
        let pad = point(px(r), px(r));
        w.paint_quad(fill(Bounds::from_corners(p - pad, p + pad), ink).corner_radii(px(r)));
    };
    let span = start - center;
    let distance = f32::from(span.x).hypot(f32::from(span.y));
    if distance > 9. {
        let mut path = PathBuilder::stroke(px(1.5));
        let mut offset = 0.;
        while offset < distance {
            path.move_to(center + span * (offset / distance));
            path.line_to(center + span * ((offset + 3.).min(distance) / distance));
            offset += 7.;
        }
        if let Ok(line) = path.build() {
            w.paint_path(line, color);
        }
        dot(w, start, 4.5, color);
        dot(w, start, 2.5, paper);
    }
    if let Some([dx, dy]) = direction {
        let d = point(px(dx as f32), px(dy as f32));
        let normal = point(-d.y, d.x);
        for (width, ink) in [(4., paper), (1.8, color)] {
            let mut path = PathBuilder::stroke(px(width));
            for sign in [-1., 1.] {
                let v = d * sign;
                path.move_to(center + v * 9.);
                path.line_to(center + v * 20.);
                path.move_to(center + v * 15. + normal * 5.);
                path.line_to(center + v * 20.);
                path.line_to(center + v * 15. - normal * 5.);
            }
            if let Ok(line) = path.build() {
                w.paint_path(line, ink);
            }
        }
    }
    dot(w, center, 8., paper);
    dot(w, center, 7., color);
    dot(w, center, 5., paper);
    dot(w, center, 3., color);
}
