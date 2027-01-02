//! Selection and drag preview are local. One checked editor transaction on
//! release owns undo, saving, source synchronisation and canonical reflow.
use super::super::board::{self, BoxPt, Command, Object, Patch};
use super::*;
use gpui_kit::{
    component::{
        input::{Input, InputState},
        WindowExt as _,
    },
    Keystroke,
};
use std::sync::Arc;
struct Gesture {
    from: (i32, i32),
    original: Option<BoxPt>,
    current: BoxPt,
    handle: (i32, i32),
    angle: Option<i32>,
    additive: bool,
    moving: bool,
    guides: [Option<i32>; 2],
    snap: i32,
    before: Vec<usize>,
}
struct Inline {
    field: Entity<InputState>,
    span: Range<usize>,
    rect: BoxPt,
}
#[derive(Default)]
pub(super) struct Board {
    all: Vec<Object>,
    selected: Vec<usize>,
    drag: Option<Gesture>,
    page: usize,
    expected: Option<Arc<str>>,
    edit: Option<Inline>,
    grid: bool,
    no_snap: bool,
}
impl Board {
    pub(super) fn reset(&mut self) {
        self.selected.clear();
        self.drag = None;
        self.edit = None;
        self.expected = None
    }
    pub(super) fn tracking(&self) -> bool {
        self.drag.is_some()
    }
    pub(super) fn active(&self) -> bool {
        self.tracking() || !self.selected.is_empty() || self.edit.is_some()
    }
    pub(super) fn install(&mut self, p: &Page) {
        let next = board::objects(p);
        if self.page != p.index
            || self.expected.as_deref() != Some(p.source.as_ref())
            || self.selected.iter().any(|&i| i >= next.len())
        {
            self.reset()
        }
        self.drag = None;
        self.page = p.index;
        self.all = next;
    }
    fn extent(&self) -> Option<BoxPt> {
        board::bounds(&self.all, &self.selected)
    }
    fn pick(&mut self, i: usize, add: bool) {
        let group = board::members(&self.all, i);
        if add && self.selected.contains(&i) {
            self.selected.retain(|k| !group.contains(k))
        } else if add || !self.selected.contains(&i) {
            if !add {
                self.selected.clear()
            }
            for k in group {
                if !self.selected.contains(&k) {
                    self.selected.push(k)
                }
            }
        }
    }
    fn preview(&self, i: usize) -> BoxPt {
        let b = self.all[i].rect;
        if let Some(g) = self
            .drag
            .as_ref()
            .filter(|g| g.moving && self.selected.contains(&i))
        {
            if let Some(orig) = g.original {
                return board::transform(b, orig, g.current);
            }
        }
        b
    }
}
fn dimensions(p: &Page) -> BoxPt {
    BoxPt {
        x: 0,
        y: 0,
        w: p.width_pt as i32,
        h: p.height_pt as i32,
    }
}
fn pt(p: &Page, (x, y): (f32, f32)) -> (i32, i32) {
    (
        (p.width_pt * x).round() as i32,
        (p.height_pt * y).round() as i32,
    )
}
fn region(p: &Page, r: BoxPt) -> ink::Rect {
    ink::Rect {
        left: r.x as f32 / p.width_pt,
        top: r.y as f32 / p.height_pt,
        right: (r.x + r.w) as f32 / p.width_pt,
        bottom: (r.y + r.h) as f32 / p.height_pt,
    }
}
fn leaf(s: &str, range: Range<usize>, at: usize) -> Range<usize> {
    let mut out = range.clone();
    let mut opens = vec![];
    for (idx, c) in s[range.clone()].char_indices() {
        let pos = idx + range.start;
        if c == '[' {
            opens.push(pos)
        }
        if c == ']' {
            if let Some(n) = opens.pop() {
                if n < at && at <= pos && pos - n < out.len() + 2 {
                    out = n + 1..pos
                }
            }
        }
    }
    out
}
impl Paper {
    pub(crate) fn checked(&self, cx: &App) -> Option<&Page> {
        let page = self.page.as_ref()?;
        let e = self.input.read(cx);
        (self.writing
            && e.is_editable()
            && !self.composing()
            && self.composed_text.matches(e.text(), &page.source))
        .then_some(page)
    }
    pub(crate) fn format_button(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        use super::format::{Format, Style};
        let a = match i {
            0 => Format::Toggle(Style::Strong),
            1 => Format::Toggle(Style::Underline),
            2 => Format::Toggle(Style::Strike),
            3 => Format::Math,
            4 => Format::Heading(0),
            _ => Format::Heading(1),
        };
        self.apply_format(a, w, cx);
    }
    pub(crate) fn selected_kind(&self, cx: &App) -> Option<(bool, i32, i32, bool)> {
        let p = self.checked(cx)?;
        let o = &self.board.all[*self.board.selected.first()?];
        Some((
            o.content(&p.source).starts_with("\\image("),
            o.angle(),
            o.crop(),
            o.rotatable(&p.source),
        ))
    }
    pub(crate) fn board_info(&self) -> (usize, Option<BoxPt>, bool, bool) {
        (
            self.board.selected.len(),
            self.board.extent(),
            self.board.grid,
            !self.board.no_snap,
        )
    }
    pub(crate) fn slide_list(&self) -> Vec<(usize, usize, String)> {
        self.page.as_ref().map(Page::titles).unwrap_or_default()
    }
    pub(crate) fn notes_data(&self, cx: &App) -> Option<(Arc<str>, Vec<board::Slide>)> {
        let page = self.page.as_ref()?;
        if !self
            .composed_text
            .matches(self.input.read(cx).text(), &page.source)
        {
            return None;
        }
        Some((page.source.clone(), board::deck(page)?))
    }
    pub(crate) fn slide_data(&self, cx: &App) -> Option<(Arc<str>, Vec<board::Slide>)> {
        let page = self.checked(cx)?;
        Some((page.source.clone(), board::deck(page)?))
    }
    pub(crate) fn object_edit(&self, cx: &App) -> Option<Range<usize>> {
        self.checked(cx)?;
        Some(
            self.board
                .all
                .get(*self.board.selected.first()?)?
                .body
                .clone(),
        )
    }
    fn board_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(Action::Objects);
        cx.notify()
    }
    fn commit_inline(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(inline) = self.board.edit.take() else {
            return false;
        };
        let value = inline.field.read(cx).value().to_string();
        let Some(page) = self.checked(cx) else {
            return false;
        };
        if page.source.get(inline.span.clone()) == Some(&value) {
            self.board_changed(cx);
            return false;
        }
        if !board::balanced(&value) || value.trim().is_empty() {
            self.board.edit = Some(inline);
            cx.notify();
            return false;
        }
        self.transact((inline.span, value), false, w, cx)
    }
    fn open_inline(
        &mut self,
        i: usize,
        point: Option<(f32, f32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.checked(cx) else { return };
        let o = &self.board.all[i];
        let raw = o.content(&page.source);
        if raw.trim_start().starts_with("\\image(") {
            return;
        }
        if raw.trim_start().starts_with("\\drawing(") {
            cx.emit(Action::Drawing(o.body.clone()));
            return;
        }
        let mut r = o.rect;
        let mut span = o.body.clone();
        if let Some((x, y)) = point {
            let target = page
                .sites
                .iter()
                .filter(|v| {
                    v.range.start >= span.start
                        && v.range.end <= span.end
                        && v.range.start < v.range.end
                })
                .min_by_key(|v| {
                    (((v.left + v.right - 2. * x).abs() + 2. * (v.top + v.bottom - 2. * y).abs())
                        * 100000.) as u32
                });
            if let Some(v) = target {
                span = leaf(&page.source, span, v.range.start);
                let mut left = v.left;
                let mut right = v.right;
                for other in page
                    .sites
                    .iter()
                    .filter(|a| a.range.start >= span.start && a.range.end <= span.end)
                {
                    left = left.min(other.left);
                    right = right.max(other.right);
                }
                let x = (left * page.width_pt).floor() as i32;
                if span != o.body && x >= r.x {
                    r.x = x;
                    r.w = ((right - left) * page.width_pt).ceil() as i32 + 18;
                }
            }
        }
        let value = page.source[span.clone()].to_owned();
        if value.contains(['\n', '\r']) {
            return self.select(span, false, true, w, cx);
        }
        let field = cx.new(|cx| InputState::new(w, cx).default_value(value));
        cx.subscribe_in(&field, w, |this, field, event, w, cx| {
            if this.board.edit.as_ref().is_none_or(|t| t.field != *field) || w.has_marked_text(cx) {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    this.commit_inline(w, cx);
                    if this.board.edit.is_none() {
                        this.input.update(cx, |e, cx| e.focus(w, cx))
                    }
                }
                InputEvent::Blur => {
                    this.commit_inline(w, cx);
                }
                _ => {}
            }
        })
        .detach();
        self.board.edit = Some(Inline {
            span,
            rect: r,
            field: field.clone(),
        });
        field.update(cx, |e, cx| {
            e.focus(w, cx);
            e.select_all(w, cx);
        });
        self.board_changed(cx)
    }
    fn transact(
        &mut self,
        (range, value): Patch,
        keep: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = self.checked(cx) else {
            return false;
        };
        if w.has_marked_text(cx) || page.source.get(range.clone()).is_none() {
            return false;
        }
        let mut after = page.source.to_string();
        after.replace_range(range.clone(), &value);
        let cursor = range.start + value.len();
        self.motion = Motion::default();
        self.local = None;
        self.spelling = None;
        self.board.drag = None;
        if !keep {
            self.board.reset()
        }
        self.board.expected = Some(Arc::from(after));
        self.input.update(cx, |e, cx| {
            e.replace_range_atomically(range, &value, w, cx);
            e.set_selected_range(cursor..cursor, cx);
        });
        self.board_changed(cx);
        true
    }
    pub(crate) fn operate(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) -> bool {
        use Command::*;
        if w.has_marked_text(cx) || w.has_active_dialog(cx) || self.board.edit.is_some() {
            return false;
        }
        let Some(p) = self.checked(cx) else {
            return false;
        };
        match cmd {
            Grid => self.board.grid = !self.board.grid,
            Snap => self.board.no_snap = !self.board.no_snap,
            All => {
                self.board.expected = Some(p.source.clone());
                self.board.selected = (0..self.board.all.len()).collect()
            }
            Edit | Source => {
                let Some(&i) = self.board.selected.first() else {
                    return false;
                };
                if matches!(cmd, Edit) {
                    self.open_inline(i, None, w, cx)
                } else {
                    let r = self.board.all[i].call.clone();
                    self.board.reset();
                    self.select(r, false, true, w, cx)
                }
                return true;
            }
            _ => {
                let Some(edit) = board::plan(
                    &p.source,
                    &self.board.all,
                    &self.board.selected,
                    dimensions(p),
                    cmd,
                ) else {
                    return false;
                };
                return self.transact(
                    edit,
                    !matches!(cmd, Layer(_) | Delete | Step | Connect(_) | Duplicate),
                    w,
                    cx,
                );
            }
        }
        self.board_changed(cx);
        true
    }
    pub(super) fn board_key(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use Command::*;
        if !self.writing
            || !self.board.active()
            || self.composing()
            || w.has_marked_text(cx)
            || w.has_active_dialog(cx)
        {
            return false;
        }
        let k = key.key.as_str();
        if let Some(edit) = &self.board.edit {
            if k == "escape" && edit.field.read(cx).focus_handle(cx).is_focused(w) {
                self.board.edit = None;
                self.input.update(cx, |e, cx| e.focus(w, cx));
                self.board_changed(cx);
                return true;
            }
            return false;
        }
        if !self.input.read(cx).focus_handle(cx).is_focused(w) {
            return false;
        }
        if k == "escape" {
            self.board.reset();
            self.board_changed(cx);
            return true;
        }
        let m = key.modifiers;
        let d = if m.shift { 10 } else { 1 };
        let cmd = if m.platform || m.control {
            match k {
                "a" => All,
                "d" => Duplicate,
                "g" => Group(!m.shift),
                "b" => Style("strong"),
                "u" => Style("underline"),
                "z" | "y" => {
                    self.board.reset();
                    self.board_changed(cx);
                    return false;
                }
                "x" | "v" => return true,
                _ => return false,
            }
        } else {
            match k {
                "left" => Move(-d, 0),
                "up" => Move(0, -d),
                "right" => Move(d, 0),
                "down" => Move(0, d),
                "delete" | "backspace" => Delete,
                "enter" | "f2" => Edit,
                _ if key
                    .key_char
                    .as_ref()
                    .is_some_and(|s| s.chars().any(|c| !c.is_control())) =>
                {
                    return true
                }
                _ => return false,
            }
        };
        self.operate(cmd, w, cx);
        true
    }
    pub(super) fn board_press(
        &mut self,
        event: &MouseDownEvent,
        bounds: Bounds<Pixels>,
        point: (f32, f32),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.writing
            || self.local.is_some()
            || event.modifiers.platform
            || event.modifiers.control
        {
            return false;
        }
        if self.board.edit.is_some() {
            self.commit_inline(w, cx);
            return true;
        }
        let Some(p) = self.checked(cx).filter(|p| p.features.place) else {
            return false;
        };
        let xy = pt(p, point);
        let unit = p.width_pt / f32::from(bounds.size.width).max(1.);
        let slop = (unit * 6.).ceil() as i32;
        let r = self.board.extent();
        let rotate = r.is_some_and(|r| {
            self.board.selected.len() == 1
                && self.board.all[self.board.selected[0]].rotatable(&p.source)
                && (xy.0 - r.x - r.w / 2).abs() <= slop
                && (xy.1 - r.y + (20. * unit).round() as i32).abs() <= slop
        });
        let grip = r.and_then(|b| {
            b.handles()
                .find(|&(x, y, _, _)| (xy.0 - x).abs() <= slop && (xy.1 - y).abs() <= slop)
        });
        let hit = self
            .board
            .all
            .iter()
            .rposition(|o| {
                o.rect.contains(xy.0, xy.1)
                    && !o.content(&p.source).trim_start().starts_with("\\drawing(")
            })
            .or_else(|| {
                self.board
                    .all
                    .iter()
                    .rposition(|o| o.rect.contains(xy.0, xy.1))
            });
        let shift = event.modifiers.shift;
        let source = p.source.clone();
        let old = self.board.selected.clone();
        if !rotate && grip.is_none() && hit.is_none() {
            let on_content = mapping::press(&source, &p.sites, point.0, point.1).is_some_and(|v| {
                v.left <= point.0 && point.0 <= v.right && v.top <= point.1 && point.1 <= v.bottom
            });
            if on_content || placement::press(p, event.position, point).is_some() {
                self.board.reset();
                self.board_changed(cx);
                return false;
            }
        }
        self.close_spelling(cx);
        self.cancel_turn(cx);
        self.motion = Motion::default();
        self.selecting = None;
        self.stack.visit = None;
        self.stack.screen = None;
        self.board.expected = Some(source);
        let mut handle = (0, 0);
        let mut original = None;
        if rotate {
            original = r
        } else if let Some((_, _, a, b)) = grip.filter(|_| !shift) {
            handle = (a, b);
            original = r;
        } else if let Some(i) = hit {
            self.board.pick(i, shift);
            if event.click_count >= 2 && !shift {
                self.board.selected = vec![i];
                self.open_inline(i, Some(point), w, cx);
                return true;
            }
            if self.board.selected.contains(&i) {
                original = self.board.extent()
            }
        } else if !shift {
            self.board.selected.clear()
        }
        let snap = if event.modifiers.alt || self.board.no_snap {
            0
        } else {
            (unit * 4.).round().max(1.) as i32
        };
        self.board.drag = Some(Gesture {
            angle: rotate.then_some(0),
            from: xy,
            original,
            current: original.unwrap_or_default(),
            handle,
            additive: shift,
            before: old,
            moving: false,
            guides: [None; 2],
            snap,
        });
        let cursor = self
            .board
            .selected
            .first()
            .map(|&i| self.board.all[i].body.start);
        self.input.update(cx, |e, cx| {
            if let Some(at) = cursor {
                e.set_selected_range(at..at, cx)
            }
            e.focus(w, cx)
        });
        self.board_changed(cx);
        true
    }
    pub(super) fn board_track(
        &mut self,
        area: &Area,
        pos: Point<Pixels>,
        held: bool,
        up: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.board.tracking() {
            return false;
        }
        let (Some(page), Some(bounds)) = (self.checked(cx), area.get()) else {
            self.board.reset();
            self.board_changed(cx);
            return true;
        };
        if !held || w.has_marked_text(cx) {
            self.board.drag = None;
            cx.notify();
            return true;
        }
        let (x, y) = pt(page, fraction(pos, bounds));
        let size = dimensions(page);
        let g = self.board.drag.as_mut().unwrap();
        let d = (x - g.from.0, y - g.from.1);
        g.moving |= d.0.abs().max(d.1.abs()) >= 2;
        if g.moving {
            if let Some(r) = g.original.filter(|_| g.angle.is_some()) {
                let (dx, dy) = ((x - r.x - r.w / 2) as f32, (r.y + r.h / 2 - y) as f32);
                let deg = dx.atan2(dy).to_degrees();
                g.angle = Some(if g.snap > 0 {
                    (deg / 5.).round() as i32 * 5
                } else {
                    deg.round() as i32
                });
            } else if let Some(r) = g.original {
                (g.current, g.guides) = board::adjust(
                    &self.board.all,
                    &self.board.selected,
                    r,
                    d,
                    g.handle,
                    size,
                    g.snap,
                );
            } else {
                g.current = BoxPt::rect(g.from, (x, y));
                self.board.selected = if g.additive { g.before.clone() } else { vec![] };
                for i in 0..self.board.all.len() {
                    if g.current.encloses(self.board.all[i].rect) {
                        for j in board::members(&self.board.all, i) {
                            if !self.board.selected.contains(&j) {
                                self.board.selected.push(j)
                            }
                        }
                    }
                }
            }
        }
        if up {
            let g = self.board.drag.take().unwrap();
            if let Some(deg) = g.angle.filter(|_| g.moving) {
                self.operate(Command::Rotate(deg), w, cx);
            } else if g.moving && g.original.is_some_and(|r| r != g.current) {
                self.operate(Command::Resize(g.current), w, cx);
            }
            self.board_changed(cx)
        } else {
            cx.notify()
        }
        true
    }
    pub(super) fn board_preview(&self, p: &Page) -> Option<Vec<ink::Op>> {
        self.board
            .drag
            .as_ref()
            .filter(|g| g.moving && g.original.is_some() && g.angle.is_none())?;
        let mut ops = vec![];
        let mut copies = vec![];
        for &i in &self.board.selected {
            let from = region(p, self.board.all[i].rect);
            ops.push(ink::Op::Clear(from));
            let r = region(p, self.board.preview(i));
            copies.push(ink::Op::Copy {
                from,
                left: r.left,
                top: r.top,
            });
        }
        for (i, o) in self.board.all.iter().enumerate() {
            if self.board.selected.contains(&i) {
                continue;
            }
            if let Some((a, b)) = board::links(&self.board.all, &p.source, i) {
                if self.board.selected.contains(&a) || self.board.selected.contains(&b) {
                    ops.push(ink::Op::Clear(region(p, o.rect)))
                }
            }
        }
        ops.extend(copies);
        Some(ops)
    }
    pub(super) fn board_overlay(
        &self,
        mut sheet: Stateful<Div>,
        p: &Page,
        tone: Tone,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let green = tone.color(0x087e79, 0x7af2d7);
        let guide = tone.color(0xe04972, 0xff96b4);
        let frame = |r: BoxPt| {
            div()
                .absolute()
                .left(relative(r.x as f32 / p.width_pt))
                .top(relative(r.y as f32 / p.height_pt))
                .w(relative(r.w as f32 / p.width_pt))
                .h(relative(r.h as f32 / p.height_pt))
        };
        let rule = |axis: usize, at: i32| {
            if axis == 0 {
                div()
                    .absolute()
                    .left(relative(at as f32 / p.width_pt))
                    .h_full()
                    .w(px(1.))
            } else {
                div()
                    .absolute()
                    .top(relative(at as f32 / p.height_pt))
                    .w_full()
                    .h(px(1.))
            }
        };
        if self.board.grid {
            for (axis, len) in [p.width_pt, p.height_pt].into_iter().enumerate() {
                for i in (18..len as i32).step_by(18) {
                    sheet = sheet.child(rule(axis, i).bg(green).opacity(0.12))
                }
            }
        }
        let mut outer = self.board.extent();
        if let Some(g) = self.board.drag.as_ref().filter(|g| g.moving) {
            if g.original.is_some() {
                outer = Some(g.current)
            } else {
                sheet = sheet.child(
                    frame(g.current)
                        .border_1()
                        .border_color(green)
                        .bg(gpui_kit::rgba(0x13817b20)),
                )
            }
            for (axis, pos) in g.guides.iter().enumerate() {
                if let Some(v) = pos {
                    sheet = sheet.child(rule(axis, *v).bg(guide))
                }
            }
        }
        for &i in &self.board.selected {
            sheet = sheet.child(frame(self.board.preview(i)).border_1().border_color(green));
        }
        if let Some(g) = self
            .board
            .drag
            .as_ref()
            .filter(|g| g.moving && g.original.is_some())
        {
            let mut wires = vec![];
            for i in 0..self.board.all.len() {
                if let Some((a, b)) = board::links(&self.board.all, &p.source, i) {
                    if self.board.selected.contains(&a) || self.board.selected.contains(&b) {
                        wires.push(board::endpoints(
                            self.board.preview(a),
                            self.board.preview(b),
                        ));
                    }
                }
            }
            if let (Some(angle), Some(r)) = (g.angle, g.original) {
                let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
                let rad = (angle as f32).to_radians();
                wires.push((
                    (x, y),
                    (
                        x + ((r.h / 2 + 20) as f32 * rad.sin()) as i32,
                        y - ((r.h / 2 + 20) as f32 * rad.cos()) as i32,
                    ),
                ));
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(x as f32 / p.width_pt))
                        .top(relative(y as f32 / p.height_pt))
                        .text_size(px(12.))
                        .bg(green)
                        .text_color(tone.background())
                        .px_1()
                        .child(format!("{angle}°")),
                );
            }
            let (width, height) = (p.width_pt, p.height_pt);
            sheet = sheet.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let xy = |(x, y): (i32, i32)| {
                            gpui_kit::point(
                                bounds.left() + bounds.size.width * (x as f32 / width),
                                bounds.top() + bounds.size.height * (y as f32 / height),
                            )
                        };
                        for &(a, b) in &wires {
                            let mut line = gpui_kit::PathBuilder::stroke(px(1.5));
                            line.move_to(xy(a));
                            line.line_to(xy(b));
                            let rad = ((b.1 - a.1) as f32).atan2((b.0 - a.0) as f32);
                            for side in [-0.53, 0.53] {
                                line.move_to(xy(b));
                                line.line_to(
                                    xy(b)
                                        - gpui_kit::point(
                                            px(7. * (rad + side).cos()),
                                            px(7. * (rad + side).sin()),
                                        ),
                                );
                            }
                            if let Ok(path) = line.build() {
                                w.paint_path(path, green)
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        if let Some(r) = outer {
            if self.board.selected.len() == 1
                && self.board.all[self.board.selected[0]].rotatable(&p.source)
            {
                let knob = || {
                    div()
                        .absolute()
                        .left(relative((r.x + r.w / 2) as f32 / p.width_pt))
                        .top(relative(r.y as f32 / p.height_pt))
                };
                sheet = sheet
                    .child(knob().mt(px(-20.)).w(px(1.)).h(px(20.)).bg(green))
                    .child(
                        knob()
                            .mt(px(-25.))
                            .ml(px(-5.))
                            .size(px(11.))
                            .rounded_full()
                            .bg(tone.background())
                            .border_2()
                            .border_color(green)
                            .cursor_move(),
                    );
            }
            sheet = sheet.child(frame(r).border_1().border_color(green));
            for (x, y, dx, dy) in r.handles() {
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(x as f32 / p.width_pt))
                        .top(relative(y as f32 / p.height_pt))
                        .ml(px(-4.5))
                        .mt(px(-4.5))
                        .size(px(9.))
                        .border_1()
                        .border_color(green)
                        .bg(tone.background())
                        .rounded_sm()
                        .when(dx != 0, |d| d.cursor_col_resize())
                        .when(dx == 0 && dy != 0, |d| d.cursor_row_resize()),
                )
            }
        }
        if let Some(edit) = &self.board.edit {
            let r = edit.rect;
            let width =
                r.w.max(if r.w < 64 { 72 } else { 150 })
                    .min(p.width_pt as i32 - 8);
            let x = r.x.min(p.width_pt as i32 - width - 4);
            let y = r.y.min(p.height_pt as i32 - 40);
            let invalid = edit.field.read(cx).value();
            let bad = invalid.trim().is_empty() || !board::balanced(&invalid);
            sheet = sheet.child(
                div()
                    .absolute()
                    .left(relative(x as f32 / p.width_pt))
                    .top(relative(y as f32 / p.height_pt))
                    .w(relative(width as f32 / p.width_pt))
                    .bg(tone.background())
                    .rounded_md()
                    .shadow_md()
                    .border_1()
                    .border_color(if bad { guide } else { green })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Input::new(&edit.field)
                            .aria_label("枠の内容を編集")
                            .bordered(false),
                    ),
            );
        }
        sheet
    }
}
#[cfg(test)]
mod board_tests {
    use super::leaf;
    #[test]
    fn locate_only_the_picked_value_in_a_formatted_row() {
        let s = r"\size(16)[\inline_box[項目]\inline_box[\strong[発現]]\inline_box[—]]";
        for term in ["項目", "発現", "—"] {
            let pos = s.find(term).unwrap();
            assert_eq!(&s[leaf(s, 0..s.len(), pos)], term);
        }
    }
}
