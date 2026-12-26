use super::editing::PasteError;
use super::*;
use gpui_kit::component::tooltip::Tooltip;

const PALETTE: [u32; 6] = [0x203138, 0x126759, 0x246ac0, 0x824cb7, 0xc34245, 0xd48220];

#[derive(Clone, Copy)]
pub(super) enum Command {
    Step(i32),
    Cycle(bool),
    Restack(bool),
    Whole,
    TransformMode,
    ChangeShape(Transform),
    All,
    Align(bool),
    Split,
    Corner,
    Extend,
    Reverse,
    Smooth,
    Stop,
    Finish,
    Comb,
    Zoom(i32),
    Tool(Tool),
    Color(u32),
    Width(i32),
    Tension(i8),
    ToggleClosed,
    Fill,
    Grid,
    OriginalColors,
    Undo,
    Redo,
    Delete,
    Duplicate,
    Nudge(Pt),
    Code,
    Plot,
    Part(bool),
    Copy,
    Paste,
    Revert,
    Example,
    Apply,
    Cancel,
}

impl Board {
    fn command(&mut self, command: Command, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || self.drag.is_some() {
            return;
        }
        if !matches!(command, Command::Cancel) && !self.finish_number(w, cx) {
            return;
        }
        self.focus.focus(w, cx);
        self.hover = None;
        if matches!(
            command,
            Command::Tool(_)
                | Command::Code
                | Command::Delete
                | Command::Duplicate
                | Command::Step(_)
                | Command::Whole
                | Command::All
                | Command::Extend
        ) {
            self.transforming = false;
        }
        self.error.clear();
        cx.notify();
        match command {
            Command::Tool(tool) => {
                if self.pending.as_ref().is_some_and(Placement::ready) {
                    self.finish_vertices(false, w, cx);
                    if self.pending.is_some() {
                        return;
                    }
                }
                self.pending = None;
                self.tool = tool;
                self.pick = Selection::default();
                if tool == Tool::Text {
                    self.label.update(cx, |e, cx| {
                        e.focus(w, cx);
                        e.select_all(w, cx);
                    });
                }
            }
            Command::Finish => self.finish_vertices(false, w, cx),
            Command::Stop => self.cancel_placement(w, cx),
            Command::Color(_) | Command::Width(_) | Command::Fill => {
                match command {
                    Command::Color(color) => {
                        self.style.color = color;
                        if self.style.fill.is_some() {
                            self.style.fill = Some(wash(color));
                        }
                    }
                    Command::Width(width) => self.style.width = width,
                    _ => {
                        self.style.fill = self.style.fill.is_none().then(|| wash(self.style.color))
                    }
                }
                if let Some(path) = &mut self.pending {
                    path.object.style = self.style;
                } else if let Some(i) = self.pick.object {
                    let mut o = self.drawing.objects[i].clone();
                    o.style.color = self.style.color;
                    if o.tool != Tool::Text {
                        o.style.width = self.style.width;
                    }
                    if o.closed() {
                        o.style.fill = self.style.fill;
                    }
                    o.translate(Pt(0, 0), self.drawing.size);
                    if o.tool.through() || o.graph.is_some() {
                        if !self.edit_curve(i, o, self.pick.clone()) {
                            self.sync_style(w, cx);
                        }
                    } else {
                        self.change(i, Some(o));
                    }
                }
            }
            Command::Undo | Command::Delete if self.pending.is_some() => {
                if !self.pending.as_mut().unwrap().back() {
                    self.cancel_placement(w, cx);
                }
            }
            Command::Redo if self.pending.is_some() => self.pending.as_mut().unwrap().redo(),
            Command::Undo | Command::Redo => self.history(matches!(command, Command::Undo), w, cx),
            Command::Grid => self.grid = !self.grid,
            Command::OriginalColors => self.original_colors = !self.original_colors,
            Command::Comb => self.comb = !self.comb,
            Command::Zoom(step) => {
                self.zoom(if step == 0 {
                    1.
                } else {
                    self.view.zoom * 2f32.powi(step)
                });
            }
            Command::Plot => self.open_plot(w, cx),
            Command::Code => {
                if self.draft.is_some() {
                    self.finish_draft(w, cx);
                } else {
                    self.open_draft(None, w, cx);
                }
            }
            Command::Part(whole) => {
                if let Some(i) = self.pick.object {
                    self.transforming = false;
                    let selection = if whole {
                        Selection::whole(i)
                    } else {
                        self.pick.clone()
                    };
                    self.open_draft(Some(selection), w, cx);
                }
            }
            Command::Revert => {
                self.draft = None;
                if let Some(sheet) = self.plot.as_ref() {
                    sheet.focus(w, cx);
                }
            }
            Command::Example => {
                if let Some(draft) = &self.draft {
                    let Pt(width, height) = draft.scene.size;
                    let center = Pt(width / 2, height / 2);
                    let radius = width.min(height) / 4;
                    let source = draft.scene.code("\n").replace(
                        "\n})",
                        &format!("\n    draw(circle({center}, {radius}))\n}})"),
                    );
                    draft.editor.update(cx, |editor, cx| {
                        let end = editor.text().len();
                        editor.replace_range_atomically(0..end, &source, w, cx);
                        editor.focus(w, cx);
                    });
                }
            }
            Command::Copy => {
                if let Some(draft) = &self.draft {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                        draft.editor.read(cx).text().to_string(),
                    ));
                    draft.editor.update(cx, |editor, cx| editor.focus(w, cx));
                } else if self.pending.is_none() && !self.drawing.objects.is_empty() {
                    let text = if let Some(object) =
                        self.selected().filter(|_| self.drawing.objects.len() > 1)
                    {
                        Drawing {
                            size: self.drawing.size,
                            objects: vec![object.clone()],
                        }
                        .code("\n")
                    } else {
                        self.target
                            .draft(&self.source, &self.drawing, self.template.as_deref())
                    };
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                }
            }
            Command::Apply => self.apply(w, cx),
            Command::Cancel => w.close_dialog(cx),
            _ if self.pending.is_some() => {}
            Command::Cycle(up) => {
                self.tool = Tool::Select;
                self.select(self.pick.adjacent(self.drawing.objects.len(), up), w, cx);
                self.view = Viewport::default();
            }
            Command::Restack(up) => {
                if let Some((swap, pick)) = self.pick.restack(self.drawing.objects.len(), up) {
                    self.record(swap, pick);
                }
            }
            Command::Paste => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                match self.drawing.paste(&text) {
                    Ok((change, pick)) => {
                        self.record(change, pick);
                        self.tool = Tool::Select;
                        self.transforming = false;
                        self.view = Viewport::default();
                        self.sync_style(w, cx);
                    }
                    Err(PasteError::Unsupported) => self.error = tr!("v3-draw-paste-bad").into(),
                    Err(PasteError::Limit) => self.error = tr!("v3-draw-limit", n = LIMIT),
                    Err(PasteError::Bounds) => self.error = tr!("v3-draw-paste-bounds").into(),
                }
            }
            _ => self.object_command(command),
        }
    }

    fn object_command(&mut self, command: Command) {
        let Some(i) = self.pick.object else { return };
        let mut o = self.drawing.objects[i].clone();
        let dim = self.drawing.size;
        match command {
            Command::Delete if !self.pick.knots.is_empty() => {
                self.remove_knots(&self.pick.knots.clone())
            }
            Command::Delete => self.change(i, None),
            Command::Duplicate => {
                if self.drawing.objects.len() < LIMIT {
                    o.translate(Pt(GRID, GRID), dim);
                    self.change(self.drawing.objects.len(), Some(o));
                } else {
                    self.error = tr!("v3-draw-limit", n = LIMIT);
                }
            }
            Command::Nudge(delta) if !self.pick.knots.is_empty() => {
                let next = o.moved_knots(&self.pick.knots, delta);
                if self.edit_curve(i, next, self.pick.clone()) {
                    self.reveal();
                }
            }
            Command::Nudge(delta) => {
                o.translate(delta, dim);
                self.change(i, Some(o));
            }
            Command::Smooth if matches!(o.tool, Tool::Pen | Tool::Polygon | Tool::Line) => {
                let closed = o.closed();
                o.points.dedup();
                if closed && o.points.first() == o.points.last() {
                    o.points.pop();
                }
                o.tool = Tool::Through { closed, tension: 0 };
                self.edit_curve(i, o, Selection::whole(i));
            }
            _ if !o.tool.through() => {}
            Command::Tension(delta) => {
                if let Tool::Through { tension, .. } = &mut o.tool {
                    *tension = tension.saturating_add_signed(delta).min(100);
                }
                self.edit_curve(i, o, self.pick.clone());
            }
            Command::ToggleClosed => {
                let start = self.pick.single().filter(|_| o.closed());
                o.toggle_closed(start, self.style.fill);
                let pick = if start.is_some() {
                    Selection::knot(i, 0)
                } else {
                    self.pick.clone()
                };
                self.edit_curve(i, o, pick);
            }
            Command::Step(step) => {
                let n = o.points.len() as i32;
                let k = self
                    .pick
                    .active()
                    .map_or(if step > 0 { -1 } else { 0 }, |k| k as i32);
                self.pick = Selection::knot(i, (k + step).rem_euclid(n) as usize);
                self.reveal();
            }
            Command::Whole => self.pick.knots.clear(),
            Command::TransformMode => {
                if Frame::new(&o, &self.pick.knots).is_some() {
                    self.transforming = !self.transforming;
                }
            }
            Command::ChangeShape(op) => {
                if let Some(frame) = self.frame() {
                    let next = frame.apply(&o, &self.pick.knots, op);
                    self.edit_curve(i, next, self.pick.clone());
                }
            }
            Command::All => self.pick.knots = (0..o.points.len()).collect(),
            Command::Align(x) => {
                let Some(p) = self.active_point() else { return };
                for &k in &self.pick.knots {
                    if x {
                        o.points[k].0 = p.0;
                    } else {
                        o.points[k].1 = p.1;
                    }
                }
                self.edit_curve(i, o, self.pick.clone());
            }
            Command::Extend => self.extend(),
            Command::Split => {
                let Some(k) = self.pick.single() else { return };
                let Some(parts) = o.split(k) else { return };
                if self.drawing.objects.len() >= LIMIT {
                    self.error = tr!("v3-draw-limit", n = LIMIT);
                } else if parts.iter().all(|part| part.valid(dim)) {
                    self.record(
                        Change::Objects {
                            index: i,
                            count: 1,
                            other: Vec::from(parts),
                        },
                        Selection::knot(i + 1, 0),
                    );
                } else {
                    self.error = tr!("v3-draw-bounds").into();
                }
            }
            Command::Corner => {
                o.toggle_corners(&self.pick.knots);
                self.edit_curve(i, o, self.pick.clone());
            }
            Command::Reverse => {
                o.reverse();
                self.edit_curve(i, o, Selection::whole(i));
            }
            _ => {}
        }
    }

    pub(super) fn key(
        &mut self,
        key: &gpui_kit::Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_marked_text(cx) {
            return;
        }
        if self.plot.is_some() && self.draft.is_none() {
            self.plot_key(key, w, cx);
            return;
        }
        if self.draft.is_some() {
            let cmd = match key.key.as_str() {
                "escape" => Command::Revert,
                "enter" if key.modifiers.control || key.modifiers.platform => Command::Code,
                _ => return,
            };
            self.command(cmd, w, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(field) = self.entry {
            if self.number.read(cx).focus_handle(cx).is_focused(w)
                || matches!(key.key.as_str(), "escape" | "enter" | "tab")
            {
                self.number_key(field, key, w, cx);
                return;
            }
        }
        if !self.focus.is_focused(w) {
            return;
        }
        if self.drag.is_some() {
            if key.key == "escape" {
                self.cancel_drag();
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        let mods = key.modifiers;
        let d = if mods.alt {
            1
        } else if mods.shift {
            GRID
        } else {
            50
        };
        let command = match (mods.control || mods.platform, key.key.as_str()) {
            (true, "z") if mods.shift => Command::Redo,
            (true, "z") => Command::Undo,
            (true, "y") => Command::Redo,
            (true, "d") => Command::Duplicate,
            (true, "e") if self.pick.object.is_some() && self.pending.is_none() => {
                Command::Part(mods.shift)
            }
            (true, "c") if self.pending.is_none() && !self.drawing.objects.is_empty() => {
                Command::Copy
            }
            (true, "v") if self.pending.is_none() => Command::Paste,
            (true, "a") if self.curve().is_some() => Command::All,
            (true, "0") => Command::Zoom(0),
            (true, "+" | "=") => Command::Zoom(1),
            (true, "-") => Command::Zoom(-1),
            (false, "delete" | "backspace") => Command::Delete,
            (false, "left") => Command::Nudge(Pt(-d, 0)),
            (false, "right") => Command::Nudge(Pt(d, 0)),
            (false, "up") => Command::Nudge(Pt(0, -d)),
            (false, "down") => Command::Nudge(Pt(0, d)),
            (false, "pageup" | "pagedown")
                if self.pending.is_none() && self.drawing.objects.len() > 1 =>
            {
                let up = key.key == "pageup";
                if mods.shift {
                    Command::Restack(up)
                } else {
                    Command::Cycle(up)
                }
            }
            (false, "t") if self.curve().is_some() && self.pick.single().is_none() => {
                Command::TransformMode
            }
            (false, "escape") if self.transforming => Command::TransformMode,
            (false, "c") if self.pick.active().is_some() => Command::Corner,
            (false, "g") if !mods.alt && self.pending.is_none() => Command::Plot,
            (false, "enter") if self.selected().is_some_and(|o| o.graph.is_some()) => Command::Plot,
            (false, "enter") if self.pending.is_some() => Command::Finish,
            (false, "enter") if self.pick.single().is_some() => Command::Extend,
            (false, "escape") if self.pending.is_some() => Command::Stop,
            (false, "escape") if self.pick.active().is_some() => Command::Whole,
            (false, "[" | "]" | "tab") if self.pending.is_none() && self.curve().is_some() => {
                Command::Step(if key.key == "[" || mods.shift { -1 } else { 1 })
            }
            _ => return,
        };
        self.command(command, w, cx);
        cx.stop_propagation();
    }

    pub(super) fn button(
        &self,
        name: &'static str,
        command: Command,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on = match command {
            Command::Tool(tool) => self.tool == tool,
            Command::Grid => self.grid,
            Command::OriginalColors => self.original_colors,
            Command::TransformMode => self.transforming,
            Command::Comb => self.comb,
            Command::Corner => self.curve().is_some_and(|o| {
                self.pick
                    .knots
                    .iter()
                    .all(|&k| o.endpoint(k) || o.sharp.contains(&k))
            }),
            Command::Width(n) => self.style.width == n,
            Command::Fill => self.style.fill.is_some(),
            Command::Code => self.draft.is_some(),
            _ => false,
        };
        let enabled = match command {
            Command::Restack(up) => self.pick.restack(self.drawing.objects.len(), up).is_some(),
            Command::Plot => self.pending.is_none(),
            Command::Undo | Command::Delete if self.pending.is_some() => true,
            Command::Apply | Command::Code | Command::Duplicate if self.pending.is_some() => false,
            Command::Redo if self.pending.is_some() => {
                self.pending.as_ref().is_some_and(Placement::can_redo)
            }
            Command::Finish => self.pending.as_ref().is_some_and(Placement::ready),
            Command::Zoom(step) => {
                if step == 1 {
                    self.view.zoom < viewport::MAX_ZOOM
                } else {
                    self.view.zoom > 1.
                }
            }
            Command::Undo => !self.undo.is_empty(),
            Command::Redo => !self.redo.is_empty(),
            Command::Delete | Command::Duplicate => self.pick.object.is_some(),
            Command::Fill => self
                .pick
                .object
                .map_or(self.tool.closed(), |i| self.drawing.objects[i].closed()),
            Command::Tension(delta) => self.pick.object.is_some_and(|i| {
                matches!(self.drawing.objects[i].tool, Tool::Through { tension, .. }
                    if (delta < 0 && tension > 0) || (delta > 0 && tension < 100))
            }),
            Command::ToggleClosed => self
                .pick
                .object
                .is_some_and(|i| self.drawing.objects[i].points.len() >= 3),
            Command::Apply => self
                .draft
                .as_ref()
                .map_or(!self.drawing.objects.is_empty(), |draft| {
                    draft.error.is_none() && !draft.scene.objects.is_empty()
                }),
            Command::Code => !self.draft.as_ref().is_some_and(|d| d.error.is_some()),
            _ => true,
        };
        let tip = match command {
            Command::Cycle(_) => Some(tr!("v3-draw-cycle-tip")),
            Command::Restack(_) => Some(tr!("v3-draw-order-tip")),
            Command::Paste => Some(tr!("v3-draw-paste-tip")),
            Command::TransformMode => Some(tr!("v3-draw-transform-tip")),
            Command::Comb => Some(tr!("v3-draw-comb-tip")),
            Command::Corner => Some(tr!("v3-draw-corner-tip")),
            Command::Split => Some(tr!("v3-draw-split-tip")),
            Command::Step(_) => Some(tr!("v3-draw-step-tip")),
            Command::Extend => Some(tr!("v3-draw-extend-tip")),
            Command::Duplicate if self.pick.active().is_some() => {
                Some(tr!("v3-draw-duplicate-tip"))
            }
            Command::Grid if self.has_graph() => Some(tr!("v3-draw-plot-snap-tip")),
            Command::Grid => Some(tr!("v3-draw-grid-tip")),
            Command::Part(_) => Some(tr!("v3-draw-part-tip")),
            Command::Plot => Some(tr!("v3-draw-plot-tip")),
            Command::OriginalColors => Some(tr!("v3-draw-original-tip")),
            _ => None,
        };
        let primary = matches!(command, Command::Apply);
        h_flex()
            .id(name)
            .flex_none()
            .px_2()
            .when(
                matches!(
                    command,
                    Command::Plot
                        | Command::Undo
                        | Command::Redo
                        | Command::Duplicate
                        | Command::Delete
                ),
                |b| b.px_1(),
            )
            .h(px(30.))
            .rounded_md()
            .text_size(px(13.))
            .whitespace_nowrap()
            .text_color(rgb(INK))
            .when(on, |v| {
                v.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
            })
            .when(primary, |v| {
                v.bg(gpui_kit::rgb(0x126759))
                    .text_color(gpui_kit::rgb(0xffffff))
                    .px_4()
            })
            .child(name)
            .when_some(tip, |v, title| {
                v.tooltip(move |w, cx| Tooltip::new(title).build(w, cx))
            })
            .when(!enabled, |v| v.opacity(0.43))
            .when(enabled, |v| {
                v.cursor_pointer()
                    .when(!on && !primary, |v| v.hover(|s| s.bg(rgb(0xedf3f0))))
                    .on_click(cx.listener(move |s, _, w, cx| s.command(command, w, cx)))
            })
            .into_any_element()
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut row = h_flex()
            .id("drawing-tools")
            .w_full()
            .overflow_x_scroll()
            .gap_1();
        for (tool, title) in [
            (Tool::Select, tr!("v3-draw-select")),
            (Tool::Rect, tr!("v3-rect")),
            (Tool::Oval, tr!("v3-draw-oval")),
            (Tool::Line, tr!("v3-line")),
            (Tool::Arrow, tr!("v3-draw-arrow")),
            (Tool::Pen, tr!("v3-draw-pen")),
            (Tool::Text, tr!("v3-draw-text")),
            (Tool::Curve, tr!("v3-draw-curve")),
            (Tool::Polygon, tr!("v3-draw-polygon")),
            (Tool::THROUGH, tr!("v3-draw-through")),
        ] {
            row = row.child(self.button(title, Command::Tool(tool), cx));
        }
        row.child(self.button(tr!("v3-draw-plot"), Command::Plot, cx))
            .child(div().flex_1())
            .child(self.button(tr!("v3-undo"), Command::Undo, cx))
            .child(self.button(tr!("v3-draw-redo"), Command::Redo, cx))
            .child(self.button(tr!("v3-draw-duplicate"), Command::Duplicate, cx))
            .child(self.button(
                if self.pick.knots.is_empty() || self.pending.is_some() {
                    tr!("v3-delete")
                } else {
                    tr!("v3-draw-delete-points")
                },
                Command::Delete,
                cx,
            ))
    }

    pub(super) fn has_graph(&self) -> bool {
        self.drawing.objects.iter().any(|o| o.graph.is_some())
    }

    fn styles(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut row = h_flex()
            .id("drawing-ink")
            .w_full()
            .gap_1()
            .h(px(34.))
            .overflow_x_scroll();
        for color in PALETTE {
            row = row.child(
                div()
                    .id(format!("ink-{color:x}"))
                    .flex_none()
                    .size(px(25.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(if self.style.color == color {
                        INK
                    } else {
                        PAPER
                    }))
                    .p(px(2.))
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(gpui_kit::rgb(color)))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.command(Command::Color(color), w, cx)),
                    ),
            );
        }
        if self.tool == Tool::Text
            || self
                .pick
                .object
                .is_some_and(|i| self.drawing.objects[i].tool == Tool::Text)
        {
            row = row.child(
                div().ml_2().min_w(px(125.)).flex_1().child(
                    Field::new(&self.label)
                        .id("draw-label")
                        .aria_label(tr!("v3-draw-text")),
                ),
            );
        } else {
            row = row.child(div().mx_2().w(px(1.)).h(px(16.)).bg(rgb(LINE)));
            for (width, name) in [
                (45, tr!("v3-draw-thin")),
                (80, tr!("v3-draw-normal")),
                (160, tr!("v3-draw-bold")),
            ] {
                row = row.child(self.button(name, Command::Width(width), cx));
            }
            row = row.child(self.button(tr!("v3-draw-fill"), Command::Fill, cx));
            if let Some(Tool::Through { closed, .. }) = self
                .pick
                .object
                .filter(|_| self.pending.is_none())
                .map(|i| self.drawing.objects[i].tool)
            {
                let toggle = if closed {
                    tr!("v3-draw-open")
                } else {
                    tr!("v3-draw-close")
                };
                row = row
                    .child(self.button(toggle, Command::ToggleClosed, cx))
                    .child(self.button("−", Command::Tension(-10), cx))
                    .child(self.numeric(Number::Tension, cx))
                    .child(self.button("+", Command::Tension(10), cx));
            }
            row = row.child(div().flex_1());
        }
        if Tone::current(cx) == Tone::Inverted {
            row = row.child(self.button(tr!("v3-draw-original"), Command::OriginalColors, cx));
        }
        let grid = if self.has_graph() {
            tr!("v3-draw-plot-snap")
        } else {
            tr!("v3-draw-grid")
        };
        row.child(self.button(grid, Command::Grid, cx))
            .child(self.button("Yulang", Command::Code, cx))
    }
}

impl Render for Board {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(sheet) = self.plot.as_ref().filter(|_| self.draft.is_none()) {
            return sheet.render(self, w, cx);
        }
        let ratio = self.drawing.size.0 as f32 / self.drawing.size.1 as f32;
        let room = (w.viewport_size().height - px(368.)).max(px(120.));
        let width = (w.viewport_size().width - px(98.))
            .min(px(794.))
            .min(room * ratio);
        let height = width / ratio;
        let hint = match self.tool {
            Tool::Text => tr!("v3-draw-label-hint"),
            Tool::Through { .. }
                if self.pending.as_ref().is_some_and(|p| p.extending.is_some()) =>
            {
                tr!("v3-draw-extend-hint")
            }
            Tool::Through { .. } => tr!("v3-draw-through-hint"),
            Tool::Select if self.transforming => tr!("v3-draw-transform-hint"),
            Tool::Select if self.pick.knots.len() > 1 => tr!("v3-draw-group-hint"),
            Tool::Select if self.pick.active().is_some() => tr!("v3-draw-point-hint"),
            Tool::Select if self.selected().is_some_and(|o| o.graph.is_some()) => {
                tr!("v3-draw-plot-hint")
            }
            Tool::Select
                if self
                    .pick
                    .object
                    .is_some_and(|i| self.drawing.objects[i].tool.through()) =>
            {
                tr!("v3-draw-knot-hint")
            }
            Tool::Select => tr!("v3-draw-move-hint"),
            Tool::Pen => tr!("v3-draw-pen-hint"),
            Tool::Curve => tr!("v3-draw-curve-hint"),
            Tool::Polygon => tr!("v3-draw-polygon-hint"),
            _ => tr!("v3-draw-hint"),
        };
        let apply = if matches!(self.target, Target::Replace(_)) {
            tr!("v3-apply-action")
        } else {
            tr!("v3-draw-insert")
        };
        let mut body = v_flex().track_focus(&self.focus).w_full().gap_2();
        let mut message = label(hint)
            .id("drawing-hint")
            .truncate()
            .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            .into_any_element();
        if let Some(draft) = &self.draft {
            let height = height.max(room.min(px(360.)));
            let preview = (height * 0.40).min(px(170.));
            let empty = draft.scene.objects.is_empty();
            let title = match &draft.fragment {
                Some(part) => {
                    let mut name =
                        tr!("v3-draw-one-object", n = part.pick.object.unwrap() + 1).to_string();
                    if let Some(k) = part.pick.single() {
                        name.push_str("  /  ");
                        name.push_str(&tr!("v3-draw-one-point", n = k + 1));
                    }
                    if let Some(row) = part.row {
                        name.push_str("  /  ");
                        name.push_str(&tr!("v3-draw-one-series", n = row + 1));
                    }
                    name
                }
                None => "use std::mark::drawing::*".to_string(),
            };
            message = match draft.error {
                Some(line) if draft.fragment.is_some() => {
                    label(tr!("v3-draw-part-bad", n = line)).text_color(rgb(0xb42318))
                }
                Some(line) => label(tr!("v3-draw-code-bad", n = line)).text_color(rgb(0xb42318)),
                None if empty => label(tr!("v3-draw-empty")),
                None if self.plot.is_some() => label(tr!("v3-draw-series-hint")),
                None if draft.fragment.is_some() => label(tr!("v3-draw-part-hint")),
                None => label(tr!("v3-draw-code-hint")),
            }
            .into_any_element();
            body = body
                .child(
                    h_flex()
                        .id("drawing-code-actions")
                        .w_full()
                        .overflow_x_scroll()
                        .gap_1()
                        .child(label(title).whitespace_nowrap())
                        .child(div().flex_1())
                        .when(empty && draft.error.is_none(), |row| {
                            row.child(self.button(tr!("v3-draw-example"), Command::Example, cx))
                        })
                        .child(self.button(tr!("v3-copy-code"), Command::Copy, cx))
                        .child(self.button(tr!("v3-draw-revert"), Command::Revert, cx))
                        .child(self.button(
                            if self.plot.is_some() {
                                tr!("v3-draw-back-plot")
                            } else {
                                tr!("v3-draw-back")
                            },
                            Command::Code,
                            cx,
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .h(preview)
                        .bg(rgb(0xf3f6f5))
                        .on_mouse_down(MouseButton::Left, cx.listener(Board::preview_press))
                        .child(draft.scene.preview(
                            self.tone(cx),
                            draft.highlight.clone(),
                            draft.bounds.clone(),
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .h(height + px(74.) - preview)
                        .min_h_0()
                        .child(
                            Editor::new(&draft.editor)
                                .w_full()
                                .h_full()
                                .font_family(draft.font.clone())
                                .aria_label("Yulang"),
                        ),
                );
        } else {
            body = body
                .child(self.toolbar(cx))
                .child(self.styles(cx))
                .child(
                    h_flex()
                        .w_full()
                        .justify_center()
                        .child(div().w(width).h(height).flex_none().child(self.surface(cx))),
                )
                .child(self.inspector(cx));
        }
        if self.plot.is_some() {
            return body.child(message).into_any_element();
        }
        body.child(
            h_flex()
                .w_full()
                .gap_2()
                .child(div().min_w_0().flex_1().child(if self.error.is_empty() {
                    message
                } else {
                    label(self.error.clone())
                        .text_color(rgb(0xb42318))
                        .into_any_element()
                }))
                .when(
                    self.draft.is_none() && self.pick.object.is_some() && self.pending.is_none(),
                    |row| {
                        let title = if self.pick.single().is_some() {
                            tr!("v3-draw-part-pt")
                        } else {
                            tr!("v3-draw-part")
                        };
                        row.child(self.button(title, Command::Part(false), cx))
                    },
                )
                .child(self.button(tr!("v3-cancel"), Command::Cancel, cx))
                .child(self.button(apply, Command::Apply, cx)),
        )
        .into_any_element()
    }
}
