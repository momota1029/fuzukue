//! Selection and drag preview are local. One checked editor transaction on
//! release owns undo, saving, source synchronisation and canonical reflow.
use super::super::board::{self, BoxPt, Command, Object, Patch};
use super::*;
use board::compact::{self, Region};
use board::formatting::{self, Change, Content};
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
    draft: Option<bool>,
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
    place_text: bool,
    tool: Option<&'static str>,
    edge: Option<(usize, usize)>,
    range: Option<Region>,
    start_cell: Option<(usize, usize)>,
    row_divider: bool,
    copy_drag: bool,
    cell: Option<(usize, usize)>,
    divider: Option<(usize, usize)>,
}
impl Board {
    pub(super) fn reset(&mut self) {
        self.place_text = false;
        self.range = None;
        self.start_cell = None;
        self.row_divider = false;
        self.tool = None;
        self.edge = None;
        self.cell = None;
        self.divider = None;
        self.selected.clear();
        self.drag = None;
        self.edit = None;
        self.expected = None
    }
    pub(super) fn tracking(&self) -> bool {
        self.drag.is_some()
    }
    pub(super) fn active(&self) -> bool {
        self.tool.is_some()
            || self.place_text
            || self.tracking()
            || !self.selected.is_empty()
            || self.edit.is_some()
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
        self.start_cell = None;
        self.edge = None;
        self.row_divider = false;
        if let (Some(sel), [i]) = (self.range, self.selected.as_slice()) {
            if next[*i].area(sel).is_none() {
                self.range = None
            }
        }
        self.divider = None;
        self.page = p.index;
        self.all = next;
    }
    fn extent(&self) -> Option<BoxPt> {
        if let [i] = self.selected[..] {
            Some(self.all.get(i)?.visible())
        } else {
            board::bounds(&self.all, &self.selected)
        }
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
        let b = if self.selected.len() == 1 {
            self.all[i].visible()
        } else {
            self.all[i].rect
        };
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
    pub(crate) fn placing_text(&self) -> bool {
        self.board.place_text
    }
    pub(crate) fn compact_kind(&self) -> Option<&'static str> {
        let [i] = self.board.selected[..] else {
            return None;
        };
        let o = self.board.all.get(i)?;
        if o.wire().is_some() {
            return Some("wire");
        }
        if o.grid().is_some() {
            return Some("table");
        }
        if o.fig.is_some() {
            return Some("shape");
        }
        None
    }
    pub(crate) fn tool_name(&self) -> Option<&'static str> {
        self.board.tool
    }
    pub(crate) fn selection_label(&self) -> String {
        if let Some([a, b, c, d]) = self.board.range {
            return tr!(
                "deck-cell-range",
                top = a + 1,
                left = b + 1,
                bottom = c + 1,
                right = d + 1
            );
        }
        if let [i] = self.board.selected[..] {
            if let Some(w) = self.board.all[i].wire() {
                return format!(
                    "{} → {}",
                    w.names[0].as_deref().unwrap_or(tr!("deck-free")),
                    w.names[1].as_deref().unwrap_or(tr!("deck-free"))
                );
            }
        }
        String::new()
    }
    pub(crate) fn inspector(
        &self,
        cx: &App,
    ) -> Option<(board::ObjectKind, formatting::Face, u64, bool)> {
        let page = self.checked(cx)?;
        let &i = self.board.selected.first()?;
        let o = self.board.all.get(i)?;
        if let Some(f) = &o.fig {
            let (paint, r) = if let (Some(t), Some([a, b, ..])) = (o.grid(), self.board.range) {
                let cell = t.rows.get(a)?.cells.get(b)?;
                (&cell.paint, cell.text.clone())
            } else {
                (&f.paint, o.body.clone())
            };
            let (op, cl) = fuzukue_v3::math::figures::wrap(paint);
            let mut face =
                Content::parse(&page.source, &format!("{op}{}{cl}", &page.source[r])).face();
            face.fill = paint.fill;
            return Some((o.kind(&page.source), face, o.sizing(), o.locked()));
        }
        let t = Content::parse(&page.source, o.content(&page.source));
        let face = self
            .board
            .cell
            .and_then(|(j, k)| {
                if i == j {
                    t.cells.get(k)?.runs.first().map(|r| r.face.clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| t.face());
        Some((o.kind(&page.source), face, o.sizing(), o.locked()))
    }
    pub(crate) fn layers(&self, cx: &App) -> Vec<(usize, String, bool, bool)> {
        let Some(p) = self.checked(cx) else {
            return vec![];
        };
        self.board
            .all
            .iter()
            .enumerate()
            .rev()
            .map(|(i, o)| {
                let t = Content::parse(&p.source, o.content(&p.source));
                let name = match o.kind(&p.source) {
                    board::ObjectKind::Connector => tr!("deck-connector-label").into(),
                    board::ObjectKind::Picture => tr!("deck-image").into(),
                    board::ObjectKind::Table if o.grid().is_some() => {
                        let g = o.grid().unwrap();
                        tr!(
                            "deck-table-size",
                            rows = g.rows.len(),
                            cols = g.widths.len()
                        )
                    }
                    board::ObjectKind::Shape => o.name().map(str::to_owned).unwrap_or_else(|| {
                        tr!(
                            "deck-shape-name",
                            name = t.plain().chars().take(14).collect::<String>()
                        )
                    }),
                    _ => t.plain().chars().take(26).collect(),
                };
                (i, name, self.board.selected.contains(&i), o.locked())
            })
            .collect()
    }
    pub(crate) fn style_target(
        &self,
        cx: &App,
    ) -> Option<impl Fn(Change) -> Option<Patch> + 'static> {
        let page = self.checked(cx)?;
        let s = page.source.as_ref();
        let mut part = None;
        let ids = &self.board.selected;
        if ids.len() == 1 {
            let o = &self.board.all[ids[0]];
            if let Some(e) = &self.board.edit {
                let field = e.field.read(cx);
                if e.draft.is_some()
                    || field.value().as_ref() != &s[e.span.clone()]
                    || e.span.start < o.body.start
                    || e.span.end > o.body.end
                {
                    return None;
                }
                let r = field.selected_range();
                let start = e.span.start - o.body.start;
                if !r.is_empty() && (start + r.start != 0 || start + r.end != o.body.len()) {
                    part = Some(start + r.start..start + r.end)
                }
            } else if let Some((_, k)) = self.board.cell.filter(|(i, _)| *i == ids[0]) {
                part = Some(Content::parse(s, o.content(s)).cells.get(k)?.body.clone())
            }
        }
        let (source, all, ids, size) = (
            page.source.clone(),
            self.board.all.clone(),
            ids.clone(),
            dimensions(page),
        );
        let region = self.board.range;
        Some(move |op| {
            if let [i] = ids[..] {
                let o = &all[i];
                if o.locked() {
                    return None;
                }
                if o.fig.is_some() && part.is_none() {
                    let prop = |k, v| compact::property(&source, o, region, k, v);
                    match op {
                        Change::Fill(v) => return prop("fill", format!("\"{v:06X}\"")),
                        Change::Ink(v) if o.wire().is_some() => {
                            return prop("stroke", format!("\"{v:06X}\""))
                        }
                        Change::Ink(v) if o.grid().is_some() => {
                            return prop("color", format!("\"{v:06X}\""))
                        }
                        Change::Point(n) if o.grid().is_some() && (6..=96).contains(&n) => {
                            return prop("size", n.to_string())
                        }
                        _ => {}
                    }
                    if let (Some(t), Some([a, b, c, d])) = (o.grid(), region) {
                        let mut edits = vec![];
                        for row in &t.rows[a..=c] {
                            for cell in &row.cells[b..=d] {
                                let r = cell.text.clone();
                                if r.is_empty() {
                                    continue;
                                }
                                let value = formatting::change(
                                    &source,
                                    &source[r.clone()],
                                    None,
                                    op,
                                    o.rect.w,
                                )?;
                                edits.push((r, value))
                            }
                        }
                        return board::combine(&source, edits);
                    }
                }
                if let (Some(t), Some([a, b, ..]), Some(r)) = (o.grid(), region, part.clone()) {
                    let cell = t.rows[a].cells[b].text.clone();
                    let at = cell.start - o.body.start;
                    let target = r.start.checked_sub(at)?..r.end.checked_sub(at)?;
                    return Some((
                        cell.clone(),
                        formatting::change(&source, &source[cell], Some(target), op, o.rect.w)?,
                    ));
                }
            }
            board::plan_text(
                &source,
                &all,
                &ids,
                size,
                Command::Format(op),
                part.clone(),
                None,
            )
        })
    }
    fn commit_inline(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(inline) = self.board.edit.take() else {
            return false;
        };
        let value = inline.field.read(cx).value().to_string();
        let Some(page) = self.checked(cx) else {
            return false;
        };
        if let Some(fixed) = inline.draft {
            if value.trim().is_empty() {
                self.board_changed(cx);
                return false;
            }
            let Some(edit) = formatting::insert(
                &page.source,
                inline.span.start,
                inline.rect,
                dimensions(page),
                fixed,
                &value,
            ) else {
                self.board.edit = Some(inline);
                cx.notify();
                return false;
            };
            return self.transact(edit, false, w, cx);
        }
        if page.source.get(inline.span.clone()) == Some(&value) {
            self.board_changed(cx);
            return false;
        }
        let single = self
            .board
            .selected
            .first()
            .and_then(|&i| self.board.all.get(i));
        if !board::balanced(&value)
            || (value.trim().is_empty() && !single.is_some_and(|o| o.permits_empty()))
            || (single.is_some_and(|o| o.grid().is_some()) && value.contains(['&', '\n', '\r']))
        {
            self.board.edit = Some(inline);
            cx.notify();
            return false;
        }
        if let [i] = self.board.selected[..] {
            let o = &self.board.all[i];
            if o.ink.is_some() && inline.span.start >= o.body.start && inline.span.end <= o.body.end
            {
                let mut raw = o.content(&page.source).to_owned();
                raw.replace_range(
                    inline.span.start - o.body.start..inline.span.end - o.body.start,
                    &value,
                );
                if let Some(edit) = board::plan_text(
                    &page.source,
                    &self.board.all,
                    &[i],
                    dimensions(page),
                    Command::Format(Change::Clear),
                    None,
                    Some(&raw),
                ) {
                    return self.transact(edit, true, w, cx);
                }
                self.board.edit = Some(inline);
                cx.notify();
                return false;
            }
        }
        self.transact((inline.span, value), true, w, cx)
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
        if o.locked() {
            return;
        }
        if o.wire().is_some() {
            return;
        }
        if let Some(table) = o.grid() {
            let [a, b, ..] = self.board.range.unwrap_or([0; 4]);
            let r = table.rows[a].cells[b].text.clone();
            let value = page.source[r.clone()].to_owned();
            if let Some(rect) = o.area([a, b, a, b]) {
                self.begin_input(r, rect, value, None, w, cx)
            }
            return;
        }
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
        if let Some((_, k)) = self.board.cell.filter(|(j, _)| *j == i) {
            if let Some(c) = Content::parse(&page.source, raw).cells.get(k) {
                let inner = o.body.start + c.body.start..o.body.start + c.body.end;
                if span.start < inner.start || span.end > inner.end {
                    span = inner;
                }
            }
        }
        let value = page.source[span.clone()].to_owned();
        if value.contains(['\n', '\r']) {
            return self.select(span, false, true, w, cx);
        }
        self.begin_input(span, r, value, None, w, cx)
    }
    fn begin_input(
        &mut self,
        span: Range<usize>,
        r: BoxPt,
        value: String,
        draft: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            draft,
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
        if w.has_marked_text(cx) || w.has_active_dialog(cx) {
            return false;
        }
        if let Format(op) = cmd {
            let Some(edit) = self.style_target(cx).and_then(|f| f(op)) else {
                return false;
            };
            self.board.edit = None;
            return self.transact(edit, true, w, cx);
        }
        if self.board.edit.is_some() {
            return false;
        }
        let Some(p) = self.checked(cx) else {
            return false;
        };
        let snapshot = p.source.clone();
        if let [i] = self.board.selected[..] {
            let o = &self.board.all[i];
            if !o.locked() {
                if let Some(t) = o.grid() {
                    let region = self
                        .board
                        .range
                        .unwrap_or_else(|| compact::scope(t, [0; 4], 3));
                    let edit = match cmd {
                        Scope(kind) => {
                            self.board.range = Some(compact::scope(t, region, kind));
                            self.board_changed(cx);
                            return true;
                        }
                        Column(d) => compact::resize(t, region[1], d, false),
                        RowHeight(d) => compact::resize(t, region[0], d, true),
                        GridEdit("clear") => board::combine(
                            &snapshot,
                            (region[0]..=region[2])
                                .flat_map(|r| {
                                    (region[1]..=region[3]).map(move |c| {
                                        (t.rows[r].cells[c].text.clone(), String::new())
                                    })
                                })
                                .collect(),
                        ),
                        GridEdit(k) => compact::table_edit(&snapshot, t, region, k),
                        Attribute(k, v) => {
                            compact::property(&snapshot, o, Some(region), k, v.to_string())
                        }
                        _ => None,
                    };
                    if let Some(patch) = edit {
                        let mut temp = snapshot.to_string();
                        temp.replace_range(patch.0.clone(), &patch.1);
                        let Some(fig) = fuzukue_v3::math::figures::figures(&temp)
                            .into_iter()
                            .find(|f| f.call.start == o.call.start)
                        else {
                            return false;
                        };
                        let [x, y, w0, h] = fig.rect;
                        if x + w0 > p.width_pt as i32 || y + h > p.height_pt as i32 {
                            return false;
                        }
                        if matches!(cmd, GridEdit(_)) {
                            self.board.range = None
                        }
                        return self.transact(patch, true, w, cx);
                    }
                    if matches!(
                        cmd,
                        Column(_) | RowHeight(_) | GridEdit(_) | Attribute(_, _)
                    ) {
                        return false;
                    }
                }
            }
        }
        match cmd {
            Draw(tool) => {
                if fuzukue_v3::layout::uses_frames(&snapshot) {
                    return false;
                }
                let mode = self.board.tool != Some(tool);
                self.board.reset();
                self.board.tool = mode.then_some(tool);
                self.board.expected = Some(snapshot.clone());
                self.input.update(cx, |e, cx| e.focus(w, cx));
            }
            NewText => {
                let mode = !self.board.place_text;
                self.board.reset();
                self.board.place_text = mode;
                self.board.expected = Some(snapshot.clone());
                self.input.update(cx, |e, cx| e.focus(w, cx));
            }
            Select(i) => {
                if i >= self.board.all.len() {
                    return false;
                }
                self.board.reset();
                self.board.expected = Some(snapshot.clone());
                self.board.selected = vec![i];
                self.input.update(cx, |e, cx| e.focus(w, cx));
            }
            Column(d) => {
                let Some((i, k)) = self.board.cell else {
                    return false;
                };
                let Some(edit) = formatting::resize_column(&p.source, &self.board.all, i, k, d)
                else {
                    return false;
                };
                return self.transact(edit, true, w, cx);
            }
            Grid => self.board.grid = !self.board.grid,
            Snap => self.board.no_snap = !self.board.no_snap,
            All => {
                self.board.cell = None;
                self.board.expected = Some(snapshot.clone());
                self.board.selected = (0..self.board.all.len())
                    .filter(|&i| !self.board.all[i].locked())
                    .collect()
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
                "delete" | "backspace" if self.board.range.is_some() => GridEdit("clear"),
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
        let adding = self.board.place_text || self.board.tool.is_some();
        let wire = self
            .board
            .selected
            .first()
            .filter(|_| self.board.selected.len() == 1)
            .and_then(|&i| self.board.all[i].wire().map(|w| (i, w)));
        let edge = wire.and_then(|(i, wire)| {
            wire.points
                .iter()
                .position(|&(x, y)| (x - xy.0).abs() <= slop && (y - xy.1).abs() <= slop)
                .map(|k| (i, k))
        });
        let rotate = !adding
            && r.is_some_and(|r| {
                self.board.selected.len() == 1
                    && self.board.all[self.board.selected[0]].rotatable(&p.source)
                    && (xy.0 - r.x - r.w / 2).abs() <= slop
                    && (xy.1 - r.y + (20. * unit).round() as i32).abs() <= slop
            });
        let grip = r.filter(|_| wire.is_none()).and_then(|b| {
            b.handles()
                .find(|&(x, y, _, _)| (xy.0 - x).abs() <= slop && (xy.1 - y).abs() <= slop)
        });
        let hit = self
            .board
            .all
            .iter()
            .rposition(|o| {
                o.hit(xy.0, xy.1) && !o.content(&p.source).trim_start().starts_with("\\drawing(")
            })
            .or_else(|| self.board.all.iter().rposition(|o| o.hit(xy.0, xy.1)));
        let shift = event.modifiers.shift;
        let hit = edge.map(|v| v.0).or(hit).filter(|_| !adding);
        let mut range = None;
        let mut row_divider = false;
        let mut start_cell = None;
        let (mut cell, mut divider) = (None, None);
        if let Some(i) = hit {
            let o = &self.board.all[i];
            if let (Some(t), Some((a, b))) = (o.grid(), o.cell(xy)) {
                let [l, top, cw, ch] = t.bounds(a, b);
                let dx = xy.0 - o.rect.x;
                let dy = xy.1 - o.rect.y;
                let margin = dx.min(dy).min(o.rect.w - dx).min(o.rect.h - dy);
                if grip.is_none() && margin > 3 {
                    let (i0, j0) = if shift && self.board.selected == [i] {
                        self.board.range.map(|r| (r[0], r[1])).unwrap_or((a, b))
                    } else {
                        (a, b)
                    };
                    range = Some([a.min(i0), b.min(j0), a.max(i0), b.max(j0)]);
                    start_cell = Some((i0, j0));
                    if self.board.selected == [i] && event.click_count == 1 && !shift {
                        if (dx - l).abs() <= 3 && b > 0 {
                            divider = Some((i, b - 1))
                        } else if (dx - l - cw).abs() <= 3 && b + 1 < t.widths.len() {
                            divider = Some((i, b + t.rows[a].cells[b].span - 1))
                        } else if (dy - top).abs() <= 3 && a > 0 {
                            divider = Some((i, a - 1));
                            row_divider = true
                        } else if (dy - top - ch).abs() <= 3 && a + 1 < t.rows.len() {
                            divider = Some((i, a));
                            row_divider = true
                        }
                    }
                }
            }
            let t = Content::parse(&p.source, o.content(&p.source));
            if o.grid().is_none() && t.cells.len() > 1 {
                let mut right = o.rect.x;
                for (k, c) in t.cells.iter().enumerate() {
                    right += c.width;
                    if self.board.selected.contains(&i)
                        && k + 1 < t.cells.len()
                        && (xy.0 - right).abs() <= slop.min(4)
                    {
                        divider = Some((i, k))
                    }
                    if xy.0 <= right && cell.is_none() {
                        cell = Some((i, k))
                    }
                }
            }
        }
        let source = p.source.clone();
        let old = self.board.selected.clone();
        if !adding && !rotate && grip.is_none() && hit.is_none() {
            let on_content = mapping::press(&source, &p.sites, point.0, point.1).is_some_and(|v| {
                v.left <= point.0 && point.0 <= v.right && v.top <= point.1 && point.1 <= v.bottom
            });
            let inside = self.board.all.iter().any(|o| o.rect.contains(xy.0, xy.1));
            if !inside && (on_content || placement::press(p, event.position, point).is_some()) {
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
        self.board.cell = cell;
        self.board.edge = edge;
        self.board.range = range;
        self.board.start_cell = start_cell;
        self.board.row_divider = row_divider;
        self.board.copy_drag = event.modifiers.alt;
        self.board.divider = divider;
        if let Some((i, _)) = edge {
            self.board.selected = vec![i];
            original = None;
        } else if adding || divider.is_some() {
            self.board.selected.clear()
        } else if rotate {
            original = r
        } else if let Some((_, _, a, b)) = grip.filter(|_| !shift) {
            handle = (a, b);
            original = r;
        } else if let Some(i) = hit {
            if range.is_some() || cell.is_some() && !shift {
                self.board.selected = vec![i]
            } else {
                self.board.pick(i, shift);
            }
            if event.click_count >= 2 && !shift {
                self.board.selected = vec![i];
                self.open_inline(i, Some(point), w, cx);
                return true;
            }
            if range.is_none() && self.board.selected.contains(&i) {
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
        let (mut x, mut y) = pt(page, fraction(pos, bounds));
        let snapshot = page.source.clone();
        let insertion = page.insertion();
        let size = dimensions(page);
        let g = self.board.drag.as_mut().unwrap();
        x = x.clamp(0, size.w);
        y = y.clamp(0, size.h);
        if g.additive && (self.board.edge.is_some() || self.board.tool.is_some()) {
            let (u, v) = self
                .board
                .edge
                .and_then(|(i, k)| self.board.all[i].wire().map(|w| w.points[1 - k]))
                .unwrap_or(g.from);
            let (dx, dy) = (x - u, y - v);
            if dx.abs() * 2 < dy.abs() {
                x = u
            } else if dy.abs() * 2 < dx.abs() {
                y = v
            } else {
                let d = dx.abs().min(dy.abs());
                x = u + d * dx.signum();
                y = v + d * dy.signum()
            }
        }
        let d = (x - g.from.0, y - g.from.1);
        g.moving |= d.0.abs().max(d.1.abs()) >= 2;
        if g.moving {
            if self.board.edge.is_some() || self.board.tool.is_some() {
                g.current = BoxPt { x, y, w: 0, h: 0 }
            } else if self.board.place_text || self.board.divider.is_some() {
                g.current = BoxPt::rect(g.from, (x, y))
            } else if let (Some((a, b)), [i]) =
                (self.board.start_cell, self.board.selected.as_slice())
            {
                if let Some((c, d)) = self.board.all[*i].cell((x, y)) {
                    self.board.range = Some([a.min(c), b.min(d), a.max(c), b.max(d)]);
                }
            } else if let Some(r) = g.original.filter(|_| g.angle.is_some()) {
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
            if let Some(tool) = self.board.tool.take() {
                let (start, end) = if g.moving {
                    (g.from, (x, y))
                } else {
                    let u = g.from.0.min(size.w - 124);
                    let v = g.from.1.min(size.h - 56);
                    (
                        (u, v),
                        (
                            u + 120,
                            v + if matches!(tool, "wire" | "line" | "bar" | "both") {
                                0
                            } else {
                                50
                            },
                        ),
                    )
                };
                if let Some(patch) =
                    insertion.and_then(|at| compact::insert(&snapshot, at, tool, start, end))
                {
                    self.transact(patch, false, w, cx);
                }
            } else if let Some((i, k)) = self.board.edge.take() {
                if g.moving {
                    if let Some(edit) = compact::endpoint(&snapshot, &self.board.all, i, k, (x, y))
                    {
                        self.transact(edit, true, w, cx);
                    }
                }
            } else if self.board.place_text {
                self.board.place_text = false;
                if let Some(at) = self.checked(cx).and_then(|p| p.insertion()) {
                    let fixed = g.moving && g.current.w >= 18;
                    let mut r = if fixed {
                        g.current
                    } else {
                        BoxPt {
                            x: g.from.0,
                            y: g.from.1,
                            w: 180,
                            h: 24,
                        }
                    };
                    r.y = r.y.min(size.h - 28).max(0);
                    r.x = r.x.min(size.w - 28).max(0);
                    r.w = r.w.min(size.w - r.x);
                    self.begin_input(at..at, r, String::new(), Some(fixed), w, cx)
                }
            } else if let Some((i, k)) = self.board.divider.take() {
                if self.board.all[i].grid().is_some() {
                    self.board.range = Some(if self.board.row_divider {
                        [k, 0, k, 0]
                    } else {
                        [0, k, 0, k]
                    })
                } else {
                    self.board.cell = Some((i, k));
                }
                self.board.selected = vec![i];
                if g.moving {
                    self.operate(
                        if self.board.row_divider {
                            Command::RowHeight(d.1)
                        } else {
                            Command::Column(d.0)
                        },
                        w,
                        cx,
                    );
                }
            } else if let Some(deg) = g.angle.filter(|_| g.moving) {
                self.operate(Command::Rotate(deg), w, cx);
            } else if g.moving && g.original.is_some_and(|r| r != g.current) {
                let cmd = if g.handle == (0, 0) {
                    let r = g.original.unwrap();
                    Command::Move(g.current.x - r.x, g.current.y - r.y)
                } else {
                    Command::Resize(g.current)
                };
                if self.board.copy_drag
                    && g.handle == (0, 0)
                    && self.board.selected.len() == 1
                    && self.board.all[self.board.selected[0]].wire().is_some()
                {
                    let o = &self.board.all[self.board.selected[0]];
                    let v = o.shifted_copy(&snapshot, g.current);
                    self.transact((o.call.end..o.call.end, v), false, w, cx);
                } else {
                    self.operate(cmd, w, cx);
                }
            }
            self.board.start_cell = None;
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
            let from = region(p, self.board.all[i].visible());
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
        if let Some((i, k)) = self
            .board
            .cell
            .filter(|(i, _)| self.board.selected.contains(i))
        {
            let o = &self.board.all[i];
            let t = Content::parse(&p.source, o.content(&p.source));
            let mut x = o.rect.x;
            for (j, cell) in t.cells.iter().enumerate() {
                if j == k {
                    sheet = sheet.child(
                        frame(BoxPt {
                            x,
                            w: cell.width,
                            ..o.rect
                        })
                        .border_2()
                        .border_color(green),
                    )
                }
                x += cell.width;
                if j + 1 < t.cells.len() {
                    sheet = sheet.child(
                        frame(BoxPt {
                            x: x - 1,
                            w: 2,
                            ..o.rect
                        })
                        .cursor_col_resize()
                        .bg(green)
                        .opacity(0.4),
                    )
                }
            }
        }
        let selected_wire = if let [i] = self.board.selected[..] {
            self.board.all[i].wire()
        } else {
            None
        };
        if let (Some(region), [i]) = (self.board.range, self.board.selected.as_slice()) {
            if let Some(r) = self.board.all[*i].area(region) {
                sheet = sheet.child(
                    frame(r)
                        .border_2()
                        .border_color(green)
                        .bg(gpui_kit::rgba(0x13817b29)),
                )
            }
        }
        let mut outer = self.board.extent();
        if let Some(g) = self.board.drag.as_ref().filter(|g| g.moving) {
            if self.board.divider.is_some() {
                sheet = sheet.child(
                    rule(
                        usize::from(self.board.row_divider),
                        if self.board.row_divider {
                            if g.current.y < g.from.1 {
                                g.current.y
                            } else {
                                g.current.y + g.current.h
                            }
                        } else if g.current.x < g.from.0 {
                            g.current.x
                        } else {
                            g.current.x + g.current.w
                        },
                    )
                    .bg(guide),
                )
            } else if let Some(tool) = self
                .board
                .tool
                .filter(|t| !matches!(*t, "wire" | "line" | "bar" | "both"))
            {
                let _ = tool;
                sheet = sheet.child(
                    frame(BoxPt::rect(g.from, (g.current.x, g.current.y)))
                        .border_1()
                        .border_color(green),
                )
            } else if self.board.start_cell.is_some()
                || self.board.edge.is_some()
                || self.board.tool.is_some()
            {
            } else if g.original.is_some() {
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
            if selected_wire.is_none() {
                sheet = sheet.child(frame(self.board.preview(i)).border_1().border_color(green));
            }
        }
        if let Some(g) = self.board.drag.as_ref().filter(|g| {
            g.moving
                && (g.original.is_some() || self.board.edge.is_some() || self.board.tool.is_some())
        }) {
            let mut wires = vec![];
            if let Some((i, k)) = self.board.edge {
                let mut pts = self.board.all[i].wire().unwrap().points;
                pts[k] = (g.current.x, g.current.y);
                if let Some(j) = compact::snap(&self.board.all, i, pts[k]) {
                    sheet =
                        sheet.child(frame(self.board.all[j].rect).border_2().border_color(guide))
                }
                wires.push((pts[0], pts[1]))
            } else if matches!(self.board.tool, Some("line" | "wire" | "bar" | "both")) {
                wires.push((g.from, (g.current.x, g.current.y)))
            }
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
        if let Some(wire) = selected_wire {
            for (k, (mut x, mut y)) in wire.points.into_iter().enumerate() {
                if let Some(g) = self.board.drag.as_ref().filter(|g| g.moving) {
                    if self.board.edge.is_some_and(|(_, j)| j == k) {
                        x = g.current.x;
                        y = g.current.y
                    } else if let Some(r) = g.original {
                        x += g.current.x - r.x;
                        y += g.current.y - r.y
                    }
                }
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(x as f32 / p.width_pt))
                        .top(relative(y as f32 / p.height_pt))
                        .ml(px(-5.))
                        .mt(px(-5.))
                        .size(px(10.))
                        .border_2()
                        .border_color(green)
                        .rounded_full()
                        .cursor_move()
                        .bg(if wire.names[k].is_some() {
                            green
                        } else {
                            tone.background()
                        }),
                )
            }
        } else if let Some(r) = outer {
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
            let bad = (edit.draft.is_none()
                && invalid.trim().is_empty()
                && !self
                    .board
                    .selected
                    .first()
                    .is_some_and(|&i| self.board.all[i].permits_empty()))
                || !board::balanced(&invalid);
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
                            .aria_label(tr!("deck-edit-box"))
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
impl Paper {
    pub(crate) fn geometry_target(
        &self,
        cx: &App,
    ) -> Option<impl Fn(BoxPt) -> Option<Patch> + 'static> {
        let p = self.checked(cx)?;
        let (s, all, ids, page) = (
            p.source.clone(),
            self.board.all.clone(),
            self.board.selected.clone(),
            dimensions(p),
        );
        Some(move |r| board::plan(&s, &all, &ids, page, Command::Resize(r)))
    }
}
