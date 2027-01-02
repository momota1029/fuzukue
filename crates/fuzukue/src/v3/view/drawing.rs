//! A local scratch board for a single Yulang drawing. Applying the board
//! is the only operation that writes to the manuscript's shared editor.
mod draft;
mod editing;
mod geometry;
mod graph;
mod inspector;
mod interaction;
mod paint;
mod place;
mod plot;
mod source;
mod through;
mod tools;
mod transform;
mod viewport;

use super::*;
use crate::paper::Tone;
use draft::Draft;
use editing::{Change, Placement, Selection, Step};
use geometry::*;
use gpui_kit::{
    component::{
        input::{Input as Field, InputState},
        WindowExt as _,
    },
    FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    WeakEntity,
};
use inspector::Number;
use place::Target;
pub(super) use place::{Body, Edit};
use std::{cell::Cell, ops::Range, rc::Rc};
use transform::{Frame, Grip, Transform};
use viewport::Viewport;

impl Desk {
    pub(crate) fn open_drawing(
        &mut self,
        range: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_active_dialog(cx) || w.has_marked_text(cx) || !self.can_insert(cx) {
            return;
        }
        self.insert_open = false;
        let paper = self.paper.read(cx);
        let source = text(&self.source, cx);
        let (target, drawing) = if let Some(range) = range {
            let Some(raw) = source.get(range.clone()) else {
                return;
            };
            let Some(drawing) = Drawing::parse(raw) else {
                // A function, expression or comment belongs to the code editor.
                self.panes = Panes::Both;
                self.paper.update(cx, |p, cx| p.focus_source(cx));
                self.source.update(cx, |e, cx| {
                    e.set_selected_range(range, cx);
                    e.focus(w, cx);
                });
                return;
            };
            (Target::Replace(range), drawing)
        } else {
            let Some((at, em)) = self.figure_origin(&source, cx) else {
                self.status = tr!("v3-draw-no-insertion").into();
                return;
            };
            let target = if paper.slides() {
                Target::Slide {
                    at,
                    sheet: self.sheet,
                    em,
                }
            } else if let Some(target) = Target::document(&source, at) {
                target
            } else {
                self.status = tr!("v3-draw-no-insertion").into();
                return;
            };
            let width = if self.pages == 0 {
                20
            } else {
                (self.sheet.0.min(2. * self.sheet.1) * 0.58 / em)
                    .floor()
                    .clamp(4., 20.) as i32
            };
            (
                target,
                Drawing {
                    size: Pt(width * 1000, width * 500),
                    objects: vec![],
                },
            )
        };
        let owner = cx.weak_entity();
        let file = self.file.clone();
        let board = cx.new(|cx| Board::new(owner, file, source, target, drawing, w, cx));
        let focus = board.read(cx).focus.clone();
        w.open_dialog(cx, move |dialog, w, _| {
            dialog
                .title(tr!("v3-draw-title"))
                .w((w.viewport_size().width - px(36.)).min(px(850.)))
                .centered()
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(board.clone())
        });
        focus.focus(w, cx);
    }
}

// Scale the editable coordinates, not a bitmap. Preserve unfamiliar drawings
// and graphs verbatim. A generated rectangle, oval or line fits the new panel.
pub(crate) fn fit_shape(raw: &str, width: i32, height: i32, em: f32, nl: &str) -> Option<String> {
    let mut scene = Drawing::parse(raw)?;
    if scene
        .objects
        .iter()
        .any(|o| matches!(o.tool, Tool::Graph | Tool::Text))
        || em <= 0.0
    {
        return None;
    }
    let (w, h) = (
        ((width - 2) as f32 * 1000. / em) as i32,
        ((height - 4) as f32 * 1000. / em) as i32,
    );
    if w < 400 || h < 400 {
        return None;
    }
    let Pt(old_w, old_h) = scene.size;
    for o in &mut scene.objects {
        let pad = (o.style.width / 2 + 8).max(50);
        if w <= 2 * pad || h <= 2 * pad {
            return None;
        }
        for p in &mut o.points {
            p.0 = (p.0 as f32 * w as f32 / old_w as f32)
                .round()
                .clamp(pad as f32, (w - pad) as f32) as i32;
            p.1 = (p.1 as f32 * h as f32 / old_h as f32)
                .round()
                .clamp(pad as f32, (h - pad) as f32) as i32;
        }
    }
    scene.size = Pt(w, h);
    let code = scene.code(nl);
    Drawing::parse(&code).map(|_| code)
}

struct Board {
    owner: WeakEntity<Desk>,
    file: String,
    source: String,
    target: Target,
    drawing: Drawing,
    // A hand-edited command is the template for subsequent graphical edits.
    // Keep the original manuscript immutable for the stale-document guard.
    template: Option<String>,
    tool: Tool,
    style: Style,
    pick: Selection,
    grid: bool,
    comb: bool,
    original_colors: bool,
    transforming: bool,
    view: Viewport,
    undo: Vec<Step>,
    redo: Vec<Step>,
    drag: Option<Gesture>,
    hover: Option<Hover>,
    pending: Option<Placement>,
    number: Entity<InputState>,
    entry: Option<Number>,
    label: Entity<InputState>,
    focus: FocusHandle,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    error: String,
    draft: Option<Draft>,
    plot: Option<plot::Sheet>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    Knot(usize),
    Insert(Pt),
}

enum Gesture {
    New(Object),
    Move(usize, Pt, Object),
    Resize(usize, usize, Pt, Object),
    Transform {
        index: usize,
        frame: Frame,
        grip: Grip,
        anchor: Pt,
        angle: Option<f64>,
        object: Object,
    },
    Insert {
        index: usize,
        knot: usize,
        anchor: Pt,
        projected: Pt,
        object: Object,
    },
    Knots {
        index: usize,
        knot: usize,
        anchor: Pt,
        shift_click: bool,
        moved: bool,
        object: Object,
    },
    Box {
        start: Pt,
        end: Pt,
        add: bool,
    },
    Pan(Point<Pixels>, Viewport),
    Tension {
        index: usize,
        x: Pixels,
        moved: bool,
        object: Object,
    },
}

impl Board {
    fn new(
        owner: WeakEntity<Desk>,
        file: String,
        source: String,
        target: Target,
        drawing: Drawing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Enter and Escape are normally handled by the modal. Claim them
        // only while the board itself owns focus and is placing vertices.
        let window = w.window_handle().window_id();
        let board = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, w, cx| {
            if w.window_handle().window_id() == window {
                let _ = board.update(cx, |this, cx| this.key(&event.keystroke, w, cx));
            }
        });
        cx.on_release(move |_, _| drop(keys)).detach();
        let label = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr!("v3-draw-label-hint"))
                .validate(|text, _| text.len() <= 1024)
        });
        let number = Self::number_field(w, cx);
        let tool = if drawing.objects.is_empty() {
            Tool::Rect
        } else {
            Tool::Select
        };
        // Reopening a single spline should expose its points immediately.
        let (pick, style) = match drawing.objects.as_slice() {
            [o] if o.tool.through() || o.graph.is_some() => (Selection::whole(0), o.style),
            _ => (Selection::default(), Style::default()),
        };
        cx.subscribe_in(&label, w, |this, input, event, w, cx| {
            if matches!(event, InputEvent::Change) && input.read(cx).focus_handle(cx).is_focused(w)
            {
                this.update_text(w, cx);
            }
        })
        .detach();
        Self {
            owner,
            file,
            source,
            target,
            drawing,
            template: None,
            tool,
            style,
            pick,
            grid: true,
            comb: false,
            original_colors: false,
            transforming: false,
            view: Viewport::default(),
            number,
            entry: None,
            hover: None,
            undo: vec![],
            redo: vec![],
            drag: None,
            pending: None,
            label,
            focus: cx.focus_handle(),
            bounds: Rc::default(),
            error: String::new(),
            draft: None,
            plot: None,
        }
    }

    fn apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || self.drag.is_some() || self.pending.is_some() {
            return;
        }
        if !self.finish_draft(w, cx) {
            return;
        }
        if self.drawing.objects.is_empty() {
            self.error = tr!("v3-draw-empty").into();
            return;
        }
        if self
            .drawing
            .objects
            .iter()
            .any(|o| !o.valid(self.drawing.size))
        {
            self.error = tr!("v3-draw-bounds").into();
            return;
        }
        if let Target::Replace(range) = &self.target {
            if self.template.is_none()
                && Drawing::parse(&self.source[range.clone()]).as_ref() == Some(&self.drawing)
            {
                // A preview alone must never reformat a handwritten command.
                w.close_dialog(cx);
                return;
            }
        }
        let edit = self
            .target
            .edit(&self.source, &self.drawing, self.template.as_deref());
        let ok = self
            .owner
            .update(cx, |s, cx| {
                if s.file != self.file
                    || !s.can_insert(cx)
                    || s.source.read(cx).text() != self.source.as_str()
                {
                    return false;
                }
                if self.source[edit.range.clone()] == edit.value {
                    return true;
                }
                s.apply_figure(edit, w, cx);
                cx.notify();
                true
            })
            .unwrap_or(false);
        if ok {
            w.close_dialog(cx);
        } else {
            self.error = tr!("v3-draw-stale").into();
        }
    }

    fn tone(&self, cx: &Context<Self>) -> Tone {
        if self.original_colors {
            Tone::Original
        } else {
            Tone::current(cx)
        }
    }

    fn selected(&self) -> Option<&Object> {
        self.pick.object.and_then(|i| self.drawing.objects.get(i))
    }

    fn curve(&self) -> Option<&Object> {
        self.selected().filter(|o| o.tool.through())
    }

    fn frame(&self) -> Option<Frame> {
        if self.transforming && self.pending.is_none() && self.tool == Tool::Select {
            Frame::new(self.curve()?, &self.pick.knots)
        } else {
            None
        }
    }

    fn active_point(&self) -> Option<Pt> {
        self.curve()?.points.get(self.pick.active()?).copied()
    }

    fn select(&mut self, i: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.transforming = false;
        self.pick = i.map(Selection::whole).unwrap_or_default();
        self.sync_style(w, cx);
    }

    fn sync_style(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.pick.object {
            let o = &self.drawing.objects[i];
            self.style.color = o.style.color;
            if o.tool == Tool::Text {
                self.label
                    .update(cx, |e, cx| e.set_value(o.text.clone(), w, cx));
            } else {
                self.style.width = o.style.width;
                if o.closed() {
                    self.style.fill = o.style.fill;
                }
            }
        }
    }

    fn change(&mut self, i: usize, after: Option<Object>) {
        let pick = if after.is_none() {
            Selection::default()
        } else if self.pick.object == Some(i) {
            self.pick.clone()
        } else {
            Selection::whole(i)
        };
        self.replace(i, after, pick);
    }

    fn replace(&mut self, index: usize, object: Option<Object>, pick: Selection) {
        let before = self.drawing.objects.get(index);
        if before == object.as_ref() {
            self.pick = pick;
            return;
        }
        self.record(
            Change::Objects {
                index,
                count: usize::from(before.is_some()),
                other: object.into_iter().collect(),
            },
            pick,
        );
    }

    fn record(&mut self, change: Change, after: Selection) {
        let mut step = Step {
            change,
            before: self.pick.clone(),
            after,
        };
        step.swap(&mut self.drawing, &mut self.pick, &mut self.template, false);
        self.undo.push(step);
        self.redo.clear();
        self.hover = None;
        self.error.clear();
    }

    fn history(&mut self, undo: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut step) = (if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        }) else {
            return;
        };
        let size = self.drawing.size;
        step.swap(&mut self.drawing, &mut self.pick, &mut self.template, undo);
        self.tool = Tool::Select;
        if self.frame().is_none() {
            self.transforming = false;
        }
        self.sync_style(w, cx);
        if size != self.drawing.size {
            self.view = Viewport::default();
        }
        self.reveal();
        if undo {
            self.redo.push(step)
        } else {
            self.undo.push(step)
        }
    }

    fn update_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) {
            return;
        }
        let Some(i) = self.pick.object else { return };
        let mut object = self.drawing.objects[i].clone();
        if object.tool != Tool::Text {
            return;
        }
        object.text = self.label.read(cx).value().to_string();
        object.translate(Pt::default(), self.drawing.size);
        self.change(i, Some(object));
        cx.notify();
    }

    fn edit_curve(&mut self, i: usize, after: Object, pick: Selection) -> bool {
        if after.points.len() < if after.closed() { 3 } else { 2 } {
            self.error = tr!("v3-draw-through-min").into();
        } else if after.points.windows(2).any(|pair| pair[0] == pair[1])
            || (after.closed() && after.points.first() == after.points.last())
        {
            self.error = tr!("v3-draw-overlap").into();
        } else if !after.valid(self.drawing.size) {
            self.error = tr!("v3-draw-bounds").into();
        } else {
            self.replace(i, Some(after), pick);
            return true;
        }
        false
    }

    fn remove_knots(&mut self, knots: &[usize]) {
        let (Some(i), Some(o), Some(&k)) = (self.pick.object, self.curve(), knots.iter().min())
        else {
            return;
        };
        let next = o.without_knots(knots);
        // Repeated Delete must never fall through to deleting the object.
        let pick = Selection::knot(i, k.min(next.points.len().saturating_sub(1)));
        self.edit_curve(i, next, pick);
    }
}
