//! Editing a graph is a local transaction, just like editing a code fragment.
//! Invalid text stays editable alongside the last readable graph.
use super::graph::{
    self, Graph, Grip, Limits, Problem, COLORS, DEFAULT_FORMULA, DEFAULT_LIMITS, DEFAULT_PARAMS,
};
use super::*;
use gpui_kit::{App, Keystroke};

mod history;
mod ui;
use history::{Edit, History};

type Area = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(super) struct Sheet {
    index: usize,
    template: Option<Rc<str>>,
    history: History,
    start: Pt,
    end: Pt,
    editor: Input,
    fields: [Entity<InputState>; 7], // a, b, c, then x min/max and y min/max
    font: String,
    graph: Graph,
    styles: [Style; 6],
    active: usize,
    error: Option<graph::Error>,
    visible: bool,
    bounds: Area,
    tracks: [Area; 3],
    drag_field: Option<usize>,
    drag: Option<Drag>,
    cursor: Option<[f64; 2]>,
    intersections: bool,
    marks: Vec<[f64; 2]>,
}

#[derive(Clone, Copy)]
enum Drag {
    Pan {
        start: [f64; 2],
        limits: Limits,
        moved: bool,
    },
    Coefficient(usize, f64),
    Pull {
        start: [f64; 2],
        grip: Grip,
        moved: bool,
        blocked: bool,
    },
}

#[derive(Clone, Copy)]
enum Action {
    Example(&'static str),
    Add,
    Remove,
    History(bool),
    Key(&'static str),
    Bind,
    Fix,
    Compare,
    Arm(usize),
    Ink(u32),
    Width(i32),
    Select(usize),
    Zoom(f64),
    Fit,
    EqualScale,
    Crossings,
    Reset,
    Grid,
    Axes,
    Discard,
    Save,
    Code,
}

fn message(e: graph::Error) -> String {
    let detail = match e.problem {
        Problem::Syntax => tr!("v3-draw-plot-syntax"),
        Problem::Number => tr!("v3-draw-plot-number"),
        Problem::Name => tr!("v3-draw-plot-name"),
        Problem::Variable => tr!("v3-draw-plot-variable"),
        Problem::Complex => tr!("v3-draw-plot-complex"),
        Problem::Range => tr!("v3-draw-plot-invalid-range"),
        Problem::TooMany => tr!("v3-draw-plot-too-many"),
        Problem::Empty => tr!("v3-draw-plot-empty"),
        Problem::Parameter => tr!("v3-draw-plot-param"),
    };
    if e.line == 0 {
        detail.to_string()
    } else {
        format!(
            "{}  {detail}",
            tr!("v3-draw-plot-position", line = e.line, col = e.column)
        )
    }
}

fn line_range(text: &str, cursor: usize) -> Range<usize> {
    let cursor = text.floor_char_boundary(cursor.min(text.len()));
    let start = text[..cursor].rfind('\n').map_or(0, |i| i + 1);
    let end = text[cursor..].find('\n').map_or(text.len(), |i| cursor + i);
    start..end
}

// Graph indices skip blank lines. Keep those lines and all spacing intact
// when editing the selected row.
fn equation_range(text: &str, index: usize) -> Option<Range<usize>> {
    let mut offset = 0;
    text.split_inclusive('\n')
        .filter_map(|line| {
            let start = offset;
            offset += line.len();
            (!line.trim().is_empty()).then_some(start..start + line.trim_end_matches('\n').len())
        })
        .nth(index)
}

impl Sheet {
    pub(super) fn focus(&self, w: &mut Window, cx: &mut Context<Board>) {
        self.editor.update(cx, |e, cx| e.focus(w, cx));
    }

    // The row editor is nested in this sheet. Returning from it must not
    // commit the other fields or create a separate board undo step.
    pub(super) fn update_series(
        &mut self,
        row: usize,
        raw: String,
        scene: &Drawing,
        w: &mut Window,
        cx: &mut Context<Board>,
    ) {
        let object = &scene.objects[self.index];
        let Some(g) = object.graph.as_ref() else {
            return;
        };
        if self.graph.rows[row] != g.rows[row] {
            self.change_line(Action::Select(row), w, cx);
            self.editor.update(cx, |e, cx| {
                let range = e.selected_range();
                let new = g.rows[row].text();
                let start = range.start;
                e.replace_range_atomically(range, &new, w, cx);
                e.set_selected_range(start..start + new.len(), cx);
            });
        }
        self.template = Some(Rc::from(raw));
        self.styles[row] = g.style(row, object.style);
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &App) {
        self.changed(cx, Edit::Separate);
    }

    fn changed(&mut self, cx: &App, edit: Edit) {
        let text = self.editor.read(cx).text().to_string();
        let v: [f64; 7] = std::array::from_fn(|i| {
            let s = self.fields[i].read(cx).value();
            graph::scalar(s.trim()).unwrap_or(f64::NAN)
        });
        let limits = Limits([v[3], v[4], v[5], v[6]]);
        let mut g = match Graph::new(
            &text,
            limits,
            [v[0], v[1], v[2]],
            self.graph.axes,
            self.graph.grid,
        ) {
            Ok(g) => {
                // Inserting or deleting a line keeps the following curves'
                // colors and widths. A simple rewrite keeps the row style.
                let old = &self.graph.rows;
                if old.len() != g.rows.len() {
                    let tail = old
                        .iter()
                        .rev()
                        .zip(g.rows.iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    if old.len() > g.rows.len() {
                        self.styles[g.rows.len() - tail..].rotate_left(old.len() - g.rows.len());
                    } else {
                        self.styles[old.len() - tail..g.rows.len()]
                            .rotate_right(g.rows.len() - old.len());
                    }
                }
                self.error = None;
                g
            }
            Err(error) => {
                self.error = Some(error);
                self.graph.while_typing(&text, limits, [v[0], v[1], v[2]])
            }
        };
        for (style, selected) in g.extra.iter_mut().zip(&self.styles[1..]) {
            *style = *selected;
        }
        self.visible = g.geometry(self.end - self.start, self.styles[0]).visible;
        self.graph = g;
        self.update_marks();
        self.sync_cursor(cx);
        self.remember(cx, edit);
    }

    fn update_marks(&mut self) {
        self.marks = if self.intersections {
            self.graph.crossings()
        } else {
            Vec::new()
        };
    }

    fn nearby_mark(&self) -> Option<[f64; 2]> {
        let cursor = self.cursor?;
        let size = self.bounds.get()?.size;
        let distance = |p: &[f64; 2]| {
            let x = (p[0] - cursor[0]) * f32::from(size.width) as f64;
            let y = (p[1] - cursor[1]) * f32::from(size.height) as f64;
            x.hypot(y)
        };
        self.marks
            .iter()
            .copied()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .filter(|p| distance(p) <= 11.)
    }

    fn sync_cursor(&mut self, cx: &App) -> bool {
        let editor = self.editor.read(cx);
        let text = editor.text().to_string();
        let selection = editor.selected_range();
        let at = line_range(&text, selection.start).start;
        self.history.cursor(&text, selection);
        let n = text[..at].lines().filter(|s| !s.trim().is_empty()).count();
        let next = n.min(self.graph.rows.len() - 1);
        let changed = next != self.active;
        self.active = next;
        changed
    }

    fn field(&self, i: usize, n: f64, w: &mut Window, cx: &mut Context<Board>) {
        self.set_field(i, n.to_string(), w, cx);
    }

    fn set_field(&self, i: usize, text: String, w: &mut Window, cx: &mut Context<Board>) {
        if self.fields[i].read(cx).value().as_str() != text {
            self.fields[i].update(cx, |e, cx| e.set_value(text, w, cx));
        }
    }

    fn bind_number(&mut self, w: &mut Window, cx: &mut Context<Board>) -> bool {
        if self.error.is_some() {
            return false;
        }
        let input = self.editor.read(cx);
        let text = input.text().to_string();
        let selection = input.selected_range();
        let line = line_range(&text, selection.start);
        let local = (selection.start - line.start)..(selection.end - line.start);
        let Some(b) = self.graph.bind_number(&text[line.clone()], local) else {
            return false;
        };
        let start = line.start + b.range.start;
        let end = line.start + b.range.end;
        if text.len() - (end - start) + b.replacement.len() > graph::MAX_INPUT {
            return false;
        }
        let name = start + usize::from(b.replacement.starts_with(' '));
        self.editor.update(cx, |e, cx| {
            e.replace_range_atomically(start..end, &b.replacement, w, cx);
            e.set_selected_range(name..name + 1, cx);
            e.focus(w, cx);
        });
        self.field(b.field, b.value, w, cx);
        self.drag_field = Some(b.field);
        self.refresh(cx);
        true
    }

    fn fix_field(
        &mut self,
        field: usize,
        compare: bool,
        w: &mut Window,
        cx: &mut Context<Board>,
    ) -> Result<(), String> {
        let input = self.editor.read(cx);
        let text = input.text().to_string();
        let too_long = || tr!("v3-draw-plot-fix-long").to_string();
        let range = equation_range(&text, self.active).ok_or_else(too_long)?;
        let value = self.fields[field].read(cx).value();
        let mut next = self
            .graph
            .fix_field(&text[range.clone()], field, &value)
            .ok_or_else(too_long)?;
        let (target, selection) = if compare {
            let color = self
                .graph
                .comparison_ink(self.styles[0].color, &next)
                .ok_or_else(|| tr!("v3-draw-plot-compared").to_string())?;
            if !text.ends_with('\n') {
                next.insert(0, '\n');
            }
            if text.len() + next.len() > graph::MAX_INPUT {
                return Err(too_long());
            }
            self.styles[self.graph.rows.len()] = Style {
                color,
                ..self.styles[self.active]
            };
            (text.len()..text.len(), range)
        } else {
            if text.len() - range.len() + next.len() > graph::MAX_INPUT {
                return Err(too_long());
            }
            self.drag_field = None;
            let selection = range.start..range.start + next.len();
            (range, selection)
        };
        self.editor.update(cx, |e, cx| {
            e.replace_range_atomically(target, &next, w, cx);
            e.set_selected_range(selection, cx);
            e.focus(w, cx);
        });
        self.refresh(cx);
        Ok(())
    }

    fn view(&mut self, limits: Limits, edit: Edit, w: &mut Window, cx: &mut Context<Board>) {
        if edit != Edit::Separate
            && matches!(
                self.error,
                Some(graph::Error {
                    problem: Problem::Range,
                    line: 0,
                    ..
                })
            )
        {
            return;
        }
        for (i, n) in limits.0.into_iter().enumerate() {
            self.field(i + 3, n, w, cx);
        }
        self.changed(cx, edit);
    }

    fn change_line(&mut self, action: Action, w: &mut Window, cx: &mut Context<Board>) {
        self.editor.update(cx, |e, cx| {
            let s = e.text().to_string();
            let line = line_range(&s, e.selected_range().start);
            let range = match action {
                Action::Key(key) => {
                    let selection = e.selected_range();
                    let Some((value, caret)) = s
                        .get(selection.clone())
                        .and_then(|v| graph::math_key(key, v))
                    else {
                        return;
                    };
                    let at = selection.start + caret;
                    e.replace_range_atomically(selection, &value, w, cx);
                    at..at
                }
                Action::Example(eq) => {
                    let start = line.start;
                    e.replace_range_atomically(line, eq, w, cx);
                    start..start + eq.len()
                }
                Action::Add => {
                    let eq = if self.graph.rows.len() % 2 == 1 {
                        "y = a cos(b x) + c"
                    } else {
                        "y = a x + c"
                    };
                    let prefix = if s.is_empty() || s.ends_with('\n') {
                        ""
                    } else {
                        "\n"
                    };
                    e.replace_range_atomically(s.len()..s.len(), &format!("{prefix}{eq}"), w, cx);
                    s.len() + prefix.len()..s.len() + prefix.len() + eq.len()
                }
                Action::Select(_) | Action::Remove => {
                    let i = if let Action::Select(i) = action {
                        i
                    } else {
                        self.active
                    };
                    let mut target = equation_range(&s, i).unwrap_or(line);
                    if matches!(action, Action::Remove) {
                        if target.end < s.len() {
                            target.end += 1;
                        } else {
                            target.start = target.start.saturating_sub(1);
                        }
                        let at = target.start;
                        e.replace_range_atomically(target, "", w, cx);
                        at..at
                    } else {
                        target
                    }
                }
                _ => return,
            };
            e.set_selected_range(range, cx);
            e.focus(w, cx);
        });
        self.refresh(cx);
    }

    fn relative(&self, at: Point<Pixels>) -> Option<[f64; 2]> {
        let bounds = self.bounds.get()?;
        let p = at - bounds.origin;
        Some([
            (p.x / bounds.size.width) as f64,
            (p.y / bounds.size.height) as f64,
        ])
    }

    fn coefficient_range(&self, i: usize) -> f64 {
        (self.graph.params[i].abs() / 5.).ceil().max(1.) * 5.
    }

    fn grip_at(&self, cursor: [f64; 2]) -> Option<Grip> {
        let field = self.drag_field?;
        if self.error.is_some() {
            return None;
        }
        let size = self.bounds.get()?.size;
        let pixels = [f32::from(size.width) as f64, f32::from(size.height) as f64];
        self.graph.grip(field, self.active, cursor, pixels, 8.)
    }

    fn press(&mut self, start: [f64; 2], w: &mut Window, cx: &mut Context<Board>) {
        self.history.finish();
        self.drag = Some(if let Some(grip) = self.grip_at(start) {
            self.change_line(Action::Select(grip.row), w, cx);
            Drag::Pull {
                start,
                grip,
                moved: false,
                blocked: false,
            }
        } else {
            Drag::Pan {
                start,
                limits: self.graph.limits,
                moved: false,
            }
        });
        self.cursor = Some(start);
        cx.notify();
    }

    fn pull_value(&mut self, grip: Grip, value: f64, w: &mut Window, cx: &mut Context<Board>) {
        if value == grip.origin {
            self.set_field(
                grip.field,
                self.original_field(grip.field).to_owned(),
                w,
                cx,
            );
        } else {
            self.field(grip.field, value, w, cx);
        }
        self.refresh(cx);
    }

    fn motion(
        &mut self,
        at: Point<Pixels>,
        release: bool,
        w: &mut Window,
        cx: &mut Context<Board>,
    ) {
        if let Some(drag) = self.drag {
            match drag {
                Drag::Pan {
                    start,
                    limits,
                    moved,
                } => {
                    if let (Some(now), Some(b)) = (self.relative(at), self.bounds.get()) {
                        let pixels = [
                            f32::from(b.size.width) as f64,
                            f32::from(b.size.height) as f64,
                        ];
                        let offset = [now[0] - start[0], now[1] - start[1]];
                        let distance = (pixels[0] * offset[0]).hypot(pixels[1] * offset[1]);
                        if moved || distance >= 3. {
                            self.drag = Some(Drag::Pan {
                                start,
                                limits,
                                moved: true,
                            });
                            self.view(limits.pan(offset), Edit::Drag, w, cx);
                        } else if release && self.error.is_none() {
                            if let Some(i) = self.graph.hit(now, pixels, 7.) {
                                self.change_line(Action::Select(i), w, cx);
                            }
                        }
                    }
                }
                Drag::Coefficient(i, r) => {
                    if let Some(b) = self.tracks[i].get() {
                        let t = ((at.x - b.origin.x) / b.size.width).clamp(0., 1.) as f64;
                        self.field(i, ((2. * t - 1.) * r * 20.).round() / 20., w, cx);
                        self.refresh(cx);
                    }
                }
                Drag::Pull {
                    start, grip, moved, ..
                } => {
                    if let (Some(now), Some(b)) = (self.relative(at), self.bounds.get()) {
                        let delta = [now[0] - start[0], now[1] - start[1]];
                        let distance = (delta[0] * f32::from(b.size.width) as f64)
                            .hypot(delta[1] * f32::from(b.size.height) as f64);
                        if moved || distance >= 3. {
                            let value = grip.pull(delta, w.modifiers().shift);
                            self.drag = Some(Drag::Pull {
                                start,
                                grip,
                                moved: true,
                                blocked: value.is_none(),
                            });
                            if let Some(n) = value {
                                self.pull_value(grip, n, w, cx);
                            }
                        }
                    }
                }
            }
            if release {
                self.drag = None;
                if matches!(drag, Drag::Pull { .. }) {
                    self.remember(cx, Edit::Separate);
                }
                self.history.finish();
            }
            cx.notify();
        }
        let cursor = self
            .relative(at)
            .filter(|uv| uv.iter().all(|v| (0.1..=0.9).contains(v)));
        if self.cursor != cursor {
            self.cursor = cursor;
            cx.notify();
        }
    }
}

impl Board {
    pub(super) fn open_plot(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.drag.is_some() || self.plot.is_some() {
            return;
        }
        let selected = self.selected().filter(|o| o.graph.is_some());
        let mut styles = std::array::from_fn(Graph::default_style);
        let (index, start, end, graph, text) = if let Some(o) = selected {
            let graph = o.graph.as_deref().unwrap().clone();
            let (a, b) = o.corners();
            for (i, style) in styles.iter_mut().enumerate().take(graph.rows.len()) {
                *style = graph.style(i, o.style);
            }
            let text = graph.text();
            (self.pick.object.unwrap(), a, b, graph, text)
        } else {
            if self.drawing.objects.len() >= LIMIT {
                self.error = tr!("v3-draw-limit", n = LIMIT);
                return;
            }
            let text = DEFAULT_FORMULA.to_string();
            let graph = Graph::new(&text, DEFAULT_LIMITS, DEFAULT_PARAMS, true, true).unwrap();
            (
                self.drawing.objects.len(),
                Pt(0, 0),
                self.drawing.size,
                graph,
                text,
            )
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let font = owner.read(cx).appearance.code_family();
        let editor = cx.new(|cx| {
            EditorState::new(w, cx)
                .soft_wrap(true)
                .line_number(true)
                .default_value(text.clone())
        });
        let fields = std::array::from_fn(|i| {
            let n = if i < 3 {
                graph.params[i]
            } else {
                graph.limits.0[i - 3]
            };
            let field = cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(n.to_string())
                    .validate(|s, _| s.len() <= 128)
            });
            cx.subscribe(&field, move |board, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(sheet) = board.plot.as_mut().filter(|p| p.fields.contains(&input)) {
                        sheet.changed(cx, Edit::Typing(i + 1));
                        cx.notify();
                    }
                }
            })
            .detach();
            field
        });
        cx.subscribe(&editor, |board, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(sheet) = board.plot.as_mut().filter(|p| p.editor == input) {
                    sheet.changed(cx, Edit::Typing(0));
                    cx.notify();
                }
            }
        })
        .detach();
        cx.observe(&editor, |board, input, cx| {
            if let Some(sheet) = board.plot.as_mut().filter(|p| p.editor == input) {
                if sheet.sync_cursor(cx) {
                    cx.notify();
                }
            }
        })
        .detach();
        self.transforming = false;
        self.error.clear();
        let visible = graph.geometry(end - start, styles[0]).visible;
        self.plot = Some(Sheet {
            index,
            template: None,
            history: History::default(),
            start,
            end,
            editor: editor.clone(),
            fields,
            font,
            graph,
            styles,
            active: 0,
            error: None,
            visible,
            bounds: Rc::default(),
            tracks: Default::default(),
            drag_field: None,
            drag: None,
            cursor: None,
            intersections: false,
            marks: vec![],
        });
        editor.update(cx, |e, cx| {
            e.set_selected_range(line_range(&text, 0), cx);
            e.focus(w, cx);
        });
        self.plot.as_mut().unwrap().remember(cx, Edit::Separate);
        cx.notify();
    }

    pub(super) fn plot_key(&mut self, key: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(sheet) = &mut self.plot {
            if let Some(Drag::Pull { grip, .. }) = sheet.drag {
                if key.key == "escape" {
                    sheet.pull_value(grip, grip.origin, w, cx);
                    sheet.drag = None;
                    sheet.cursor = None;
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
            if key.key == "escape" && sheet.drag_field.take().is_some() {
                self.error.clear();
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        let command = key.modifiers.control || key.modifiers.platform;
        let action = match key.key.as_str() {
            "escape" => Action::Discard,
            "enter" if command => Action::Save,
            "e" if command => Action::Code,
            "z" if command => Action::History(key.modifiers.shift),
            "y" if command => Action::History(true),
            _ => return,
        };
        self.plot_action(action, w, cx);
        cx.stop_propagation();
    }

    fn plot_action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.plot else {
            return;
        };
        if w.has_marked_text(cx) {
            return;
        }
        cx.notify();
        self.error.clear();
        match action {
            Action::Arm(i) => {
                sheet.drag_field = (sheet.drag_field != Some(i)).then_some(i);
            }
            Action::Fix | Action::Compare => {
                if let Some(field) = sheet.drag_field {
                    if let Err(message) =
                        sheet.fix_field(field, matches!(action, Action::Compare), w, cx)
                    {
                        self.error = message;
                    }
                }
            }
            Action::Bind => {
                if !sheet.bind_number(w, cx) && sheet.error.is_none() {
                    self.error = if sheet.graph.unused_parameter().is_some() {
                        tr!("v3-draw-plot-bind-select").to_string()
                    } else {
                        tr!("v3-draw-plot-bind-full").to_string()
                    };
                }
            }
            Action::History(redo) => sheet.restore(redo, w, cx),
            Action::Discard => {
                self.plot = None;
                self.focus.focus(w, cx);
            }
            Action::Save | Action::Code => {
                sheet.refresh(cx);
                if sheet.error.is_some() || !sheet.visible {
                    return;
                }
                let object = sheet
                    .graph
                    .clone()
                    .object(sheet.start, sheet.end, sheet.styles[0]);
                if !object.valid(self.drawing.size) {
                    self.error = tr!("v3-draw-bounds").into();
                    return;
                }
                let index = sheet.index;
                let active = sheet.active;
                if matches!(action, Action::Code) || sheet.template.is_some() {
                    let mut scene = self.drawing.clone();
                    if index == scene.objects.len() {
                        scene.objects.push(object);
                    } else {
                        scene.objects[index] = object;
                    }
                    let template = sheet.template.as_deref().or(self.template.as_deref());
                    let code = self.target.draft(&self.source, &scene, template);
                    if matches!(action, Action::Code) {
                        if let Ok((scene, map)) = Drawing::mapped(&code) {
                            if let Some(part) =
                                source::Fragment::series(code.clone(), &scene, &map, index, active)
                            {
                                self.show_source(code, Some(part), 0, w, cx);
                                return;
                            }
                        }
                        self.error = tr!("v3-draw-code-bad", n = 1);
                        return;
                    }
                    self.record(Change::Code(scene, Some(code)), Selection::whole(index));
                } else {
                    self.replace(index, Some(object), Selection::whole(index));
                }
                self.plot = None;
                self.tool = Tool::Select;
                self.focus.focus(w, cx);
                self.sync_style(w, cx);
                self.reveal();
            }
            Action::Ink(color) => {
                sheet.styles[sheet.active].color = color;
                sheet.refresh(cx);
            }
            Action::Width(width) => {
                sheet.styles[sheet.active].width = width;
                sheet.refresh(cx);
            }
            Action::Example(_)
            | Action::Add
            | Action::Remove
            | Action::Select(_)
            | Action::Key(_) => sheet.change_line(action, w, cx),
            Action::Zoom(factor) => {
                sheet.view(sheet.graph.limits.zoom(factor, [0.5; 2]), Edit::Zoom, w, cx)
            }
            Action::Reset => sheet.view(DEFAULT_LIMITS, Edit::Separate, w, cx),
            Action::Fit | Action::EqualScale => {
                let size = sheet.end - sheet.start;
                let view = if matches!(action, Action::Fit) {
                    sheet.graph.fit(size)
                } else {
                    sheet.graph.limits.equal_scale(size)
                };
                sheet.view(view, Edit::Separate, w, cx);
            }
            Action::Grid | Action::Axes => {
                if matches!(action, Action::Grid) {
                    sheet.graph.grid = !sheet.graph.grid;
                } else {
                    sheet.graph.axes = !sheet.graph.axes;
                    sheet.update_marks();
                }
                sheet.remember(cx, Edit::Separate);
            }
            Action::Crossings => {
                sheet.intersections = !sheet.intersections;
                sheet.update_marks();
            }
        }
        // Clicking a toggle must not drop the insertion point. On platforms
        // that focus the modal when a child button is pressed, return to the
        // equation unless a coefficient or a limit still owns the keyboard.
        if let Some(sheet) = self.plot.as_ref().filter(|_| self.draft.is_none()) {
            if !sheet
                .fields
                .iter()
                .any(|f| f.read(cx).focus_handle(cx).is_focused(w))
            {
                sheet.focus(w, cx);
            }
        }
    }
}
