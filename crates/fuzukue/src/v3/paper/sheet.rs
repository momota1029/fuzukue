//! The editor remains the only IME client, text store and undo history.
use super::{
    engine::Page,
    ink,
    mapping::{self, hit, Kind, Site},
    navigation::{self, Motion, Turn},
    placement::{self, Drag, Placement},
    reflow, spelling, Raster, Tone,
};
use crate::compared::Compared;
use gpui_kit::{
    base::{input::RopeExt as _, ElementExt as _},
    canvas,
    component::input::{EditorState, InputEvent},
    div, img,
    prelude::*,
    px, relative, App, Bounds, Context, Div, Entity, EntityInputHandler, EventEmitter,
    ExternalPaths, Focusable as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, Stateful, Subscription, Window,
};
use std::{cell::Cell, ops::Range, path::PathBuf, rc::Rc};

#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
#[path = "ime_tests.rs"]
mod ime_tests;

#[path = "format.rs"]
mod format;
pub(crate) use format::inline_notation;
#[path = "objects.rs"]
mod objects;
#[path = "palette.rs"]
mod palette;
#[path = "stack.rs"]
mod stack;
pub(crate) use stack::Trail;
#[path = "words.rs"]
mod words;

#[derive(Clone, Debug)]
pub enum Action {
    /// Center in paper points, insertion byte in the unnormalized editor text.
    Drop {
        path: PathBuf,
        x: f32,
        y: f32,
        at: usize,
    },
    /// The text editor already has the corresponding command selected.
    OpenSource,
    SourceAt,
    /// A direct drawing command, in the unnormalized editor text.
    Drawing(Range<usize>),
    /// A visual arrow crossed the edge of this manuscript page.
    SwitchPage(usize),
    /// An already rendered page became active. Nothing needs rebuilding.
    Visible(usize),
    /// Cancel a pending cursor reveal when the reader follows a link.
    FollowedLink,
    Comments,
    Objects,
    Scrolled,
    Peek(usize, fuzukue_v3::PreviewSite, bool),
    Inspect(fuzukue_v3::PreviewSite, bool),
    Alongside(fuzukue_v3::PreviewSite),
}

pub struct Paper {
    measured: Rc<Cell<Option<(u32, std::time::Instant)>>>,
    last_bounds: Area,
    input: Entity<EditorState>,
    page: Option<Page>,
    stack: stack::Stack,
    index: std::sync::Arc<crate::waypoints::Index>,
    writing: bool,
    pub(crate) linked_source: Cell<bool>,
    pub(crate) italic_variables: Cell<bool>,
    no_hover: bool,
    reading: crate::waypoints::Columns,
    marks: Vec<Range<usize>>,
    revealed: std::collections::HashSet<usize>,
    generation: u64,
    // A press on a drawing starts a possible drag. It must not invalidate
    // the same sheet's second press before the next frame is painted.
    drag_id: u64,
    local: Option<reflow::Projection>,
    composed_text: Compared,
    projected_text: Compared,
    spelling: Option<spelling::Open>,
    marked: Option<Range<usize>>,
    advances: std::cell::OnceCell<[f32; 128]>,
    board: objects::Board,
    drag: Option<Drag>,
    selecting: Option<stack::Selection>,
    // A first press can reveal markup and move the glyph under the pointer.
    // Remember its original site for the rest of this click sequence.
    first_press: Option<usize>,
    cancel_keys: Option<Subscription>,
    // At a line break, the same byte can denote either visual edge.
    clicked: Option<(usize, usize)>,
    motion: Motion,
    scroll: gpui_kit::ScrollHandle,
}

impl EventEmitter<Action> for Paper {}

type Area = Rc<Cell<Option<Bounds<Pixels>>>>;

impl Page {
    fn owns_blank(&self, head: usize) -> bool {
        !self.features.place
            && reflow::blank_start(&self.source, head)
                .is_some_and(|end| self.sites.iter().any(|s| s.range.end == end))
    }

    pub fn needs_location(&self, head: usize) -> bool {
        self.count > 1
            && !self.features.place
            && caret(&self.sites, head, None).is_none()
            && !self.owns_blank(head)
            && !self
                .commands
                .iter()
                .any(|s| s.range.start <= head && head <= s.range.end)
    }
}

fn fraction(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f32, f32) {
    (
        (pos.x - bounds.left()) / bounds.size.width,
        (pos.y - bounds.top()) / bounds.size.height,
    )
}

impl Paper {
    pub fn new(input: Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let motion = cx.intercept_keystrokes(move |event, w, cx| {
            let key = &event.keystroke;
            let mods = key.modifiers;
            let _ = owner.update(cx, |this, cx| {
                if this.board_key(key, w, cx) {
                    cx.stop_propagation();
                    return;
                }
                if !this.input.read(cx).focus_handle(cx).is_focused(w) {
                    return;
                }
                if key.key == "escape" && !w.has_marked_text(cx) && !this.composing() {
                    if let Some(open) = &this.spelling {
                        let end = open.span.end;
                        this.close_spelling(cx);
                        this.select(end..end, false, false, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    let input = this.input.read(cx);
                    if !input.selected_range().is_empty() && this.format_target(w, cx).is_some() {
                        let head = input.cursor();
                        this.select(head..head, false, false, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
                if !this.motion.active {
                    return;
                }
                this.stack.screen = None;
                let direction = key.key.as_str();
                if !mods.alt
                    && ((mods.control && !mods.platform)
                        || (cfg!(target_os = "macos") && mods.platform && !mods.control))
                    && palette::shortcut(direction, mods.shift)
                        .is_some_and(|action| this.apply_format(action, w, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && matches!(direction, "left" | "right" | "pageup" | "pagedown")
                    && this.drag.is_none()
                    && this.selecting.is_none()
                    && !this.composing()
                    && !w.has_marked_text(cx)
                {
                    let moved = match direction {
                        "left" | "right" => this
                            .step_indent(direction == "right", mods.shift, w, cx)
                            .is_some(),
                        _ => this.move_screen(direction == "pagedown", mods.shift, w, cx),
                    };
                    if moved {
                        cx.stop_propagation();
                        return;
                    }
                }
                if mods.control
                    || mods.platform
                    || mods.alt
                    || !matches!(key.key.as_str(), "up" | "down")
                {
                    this.cancel_turn(cx);
                    this.motion.reset();
                    this.clicked = None;
                    return;
                }
                if this.drag.is_none()
                    && !this.composing()
                    && !w.has_marked_text(cx)
                    && this
                        .vertical(key.key == "down", mods.shift, w, cx)
                        .is_some()
                {
                    cx.stop_propagation();
                }
            });
        });
        cx.on_release(move |_, _| drop(motion)).detach();
        // The editor notifies on each IME update but emits Change only on
        // commit. Read the existing rope: no second edit or undo transaction.
        cx.observe_in(&input, window, |this, input, window, cx| {
            let marked = input.update(cx, |editor, cx| {
                let range = editor.marked_text_range(window, cx)?;
                let text = editor.text();
                Some(
                    text.offset_utf16_to_offset(range.start)
                        ..text.offset_utf16_to_offset(range.end),
                )
            });
            if marked.is_some() || this.marked.is_some() {
                this.marked = marked;
                this.project_input(cx);
            }
            if this.drag.is_none()
                && this.selecting.is_none()
                && this.input.read(cx).focus_handle(cx).is_focused(window)
            {
                this.follow_spelling(cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.project_input(cx);
                cx.notify();
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            this.discard_drag(None, cx);
            this.stack.clear(cx);
            if let Some(page) = this.page.take() {
                cx.drop_image(page.raster.image, None);
            }
        })
        .detach();
        Self {
            measured: Rc::default(),
            last_bounds: Area::default(),
            input,
            page: None,
            stack: Default::default(),
            index: Default::default(),
            writing: false,
            linked_source: Cell::new(false),
            italic_variables: Cell::new(true),
            no_hover: false,
            reading: Default::default(),
            marks: Vec::new(),
            revealed: Default::default(),
            generation: 0,
            drag_id: 0,
            local: None,
            composed_text: Default::default(),
            projected_text: Default::default(),
            spelling: None,
            marked: None,
            advances: Default::default(),
            board: Default::default(),
            drag: None,
            selecting: None,
            first_press: None,
            cancel_keys: None,
            clicked: None,
            motion: Motion::default(),
            scroll: gpui_kit::ScrollHandle::new(),
        }
    }

    pub(super) fn preview_hover(
        &self,
        index: &std::sync::Arc<crate::waypoints::Index>,
        i: usize,
        site: fuzukue_v3::PreviewSite,
        over: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.no_hover && std::sync::Arc::ptr_eq(index, &self.index) && self.links_ready(cx) {
            cx.emit(Action::Peek(i, site, over))
        }
    }
    pub fn focus_source(&mut self, cx: &mut Context<Self>) {
        self.board.reset();
        self.stack.visit = None;
        self.stack.screen = None;
        self.cancel_turn(cx);
        self.close_spelling(cx);
        self.motion = Motion::default();
        self.clicked = None;
        cx.notify();
    }

    pub fn on_paper(&self) -> bool {
        self.motion.active
    }

    // A pending edit follows the caret only until the writer changes the
    // selection, scrolls, or gives another control focus.
    pub fn editing_point(&self, w: &Window, cx: &App) -> Option<(usize, Pixels)> {
        let page = self.page.as_ref()?;
        let input = self.input.read(cx);
        (self.motion.active
            && self.motion.turn.is_none()
            && !page.features.place
            && self.stack.visit.is_none()
            && self.stack.screen.is_none()
            && self.selecting.is_none()
            && self.drag.is_none()
            && !self.composing()
            && input.focus_handle(cx).is_focused(w)
            && !self.composed_text.matches(input.text(), &page.source))
        .then(|| (input.cursor(), self.scroll.offset().y))
    }

    pub fn follow_edit(&self) {
        self.motion.follow.set(true);
    }

    pub fn mapped(&self, cx: &App) -> bool {
        self.sites(cx).is_some_and(|sites| !sites.is_empty())
    }

    // The hidden source editor is also the paper's keyboard and IME client.
    // Give it a visible insertion point, never byte zero in the preamble.
    pub fn focus_paper(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(page), Some((text, sites))) = (&self.page, self.contents(cx)) else {
            return;
        };
        let input = self.input.read(cx);
        let head = input.cursor();
        let at = if caret(sites, head, self.clicked).is_some()
            || (text == page.source.as_ref() && page.owns_blank(head))
            || sites
                .iter()
                .any(|s| s.range.start < head && head < s.range.end && spelling::command(text, s))
        {
            None
        } else {
            let mut literals = sites
                .iter()
                .filter(|s| s.kind == Kind::Literal && !text[s.range.clone()].trim().is_empty());
            // Prefer ordinary prose to a title, label or generated number.
            let first = literals.clone().next();
            let body = literals.find(|s| {
                !page
                    .commands
                    .iter()
                    .any(|cmd| cmd.range.start <= s.range.start && s.range.end <= cmd.range.end)
            });
            let at = body.or(first).map(|s| s.range.start).or_else(|| {
                // A standalone display may be the only editable object.
                let s = sites.iter().find(|s| spelling::command(text, s))?;
                Some(spelling::near(text, s, s.left))
            });
            if at.is_none() {
                return;
            }
            at
        };
        self.motion.active = true;
        self.input.update(cx, |editor, cx| {
            if let Some(at) = at {
                editor.set_selected_range(at..at, cx);
            }
            editor.focus(window, cx);
        });
        self.follow_spelling(cx);
        cx.notify();
    }

    pub fn composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn editing_spelling(&self, page: usize) -> bool {
        self.spelling.is_some() && self.page.as_ref().is_some_and(|p| p.index == page)
    }

    fn follow_spelling(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.motion.active || (!self.writing && !self.index.rows.is_empty()) {
            self.close_spelling(cx);
            return false;
        }
        let Some(page) = self.page.as_ref() else {
            return false;
        };
        let input = self.input.read(cx);
        let selection = input.selected_range();
        let head = input.cursor();
        let projected = self
            .local
            .as_ref()
            .filter(|local| self.projected_text.matches(input.text(), &local.source));
        let checked = self.composed_text.matches(input.text(), &page.source);
        if checked
            && selection.is_empty()
            && page.owns_blank(head)
            && caret(&page.sites, head, None).is_none()
        {
            if self.spelling.is_none()
                && projected.is_some_and(|p| caret(&p.sites, head, None).is_some())
            {
                return true;
            }
            if let Some(local) = reflow::project(page, page.source.to_string(), head, None) {
                self.local = Some(local);
                self.projected_text.remember(input.text());
                self.spelling = None;
                self.clicked = None;
                return true;
            }
        }
        if let Some(open) = &self.spelling {
            if projected.is_some()
                && open.span.start <= selection.start
                && selection.end <= open.span.end
            {
                return true;
            }
        }
        let draft;
        let text: &str = if let Some(local) = projected {
            local.source.as_str()
        } else if checked {
            &page.source
        } else {
            draft = input.text().to_string();
            &draft
        };
        if let Some(open) = spelling::at(
            page,
            text,
            selection,
            self.spelling.as_ref(),
            self.clicked.is_some(),
        ) {
            let widths = self.advances.get_or_init(|| ink::ascii_advances(cx));
            if let Some(projection) = spelling::project(
                page,
                &open.site,
                text.to_owned(),
                open.span.clone(),
                head,
                widths,
            ) {
                self.local = Some(projection);
                self.projected_text.remember(input.text());
                self.spelling = Some(open);
                self.clicked = None;
                self.motion.follow.set(true);
                return true;
            }
        }
        self.close_spelling(cx);
        false
    }

    fn close_spelling(&mut self, cx: &mut Context<Self>) {
        // The other transient view of an unchanged manuscript is an empty
        // line kept open for the keyboard. Retire it when its caret leaves.
        if self.spelling.take().is_some()
            || (self.local.is_some()
                && self.page.as_ref().is_some_and(|p| {
                    self.composed_text
                        .matches(self.input.read(cx).text(), &p.source)
                }))
        {
            self.local = None;
            self.projected_text.clear();
            self.clicked = None;
            // Keep the updated positions even when the compositor rejected
            // the draft and there will be no replacement page.
            self.project_plain(cx);
        }
    }

    pub fn close_unfocused_spelling(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.local.is_some()
            && !self.input.read(cx).focus_handle(cx).is_focused(window)
            && !self.composing()
        {
            self.close_spelling(cx);
            cx.notify();
        }
    }

    fn project_input(&mut self, cx: &mut Context<Self>) {
        self.stack.screen = None;
        self.selecting = None;
        self.cancel_turn(cx);
        self.clicked = None;
        self.motion.reset();
        if self
            .drag
            .as_ref()
            .and_then(|d| d.committed.as_deref())
            .is_some_and(|s| self.input.read(cx).text() == s)
        {
            return;
        }
        self.discard_drag(None, cx);
        if !self.follow_spelling(cx) {
            self.project_plain(cx);
        }
    }

    fn project_plain(&mut self, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        if self
            .local
            .as_ref()
            .is_some_and(|local| self.projected_text.matches(state.text(), &local.source))
        {
            return;
        }
        self.local = self.page.as_ref().and_then(|page| {
            if self.composed_text.matches(state.text(), &page.source) {
                return None;
            }
            let source = state.text().to_string();
            let selection = state.selected_range();
            if !self.composing() && !selection.is_empty() {
                let (old, sites, commands) = self
                    .local
                    .as_ref()
                    .and_then(|p| {
                        Some((
                            p.source.as_str(),
                            p.sites.as_slice(),
                            p.style_commands.as_deref()?,
                        ))
                    })
                    .unwrap_or((&page.source, &page.sites, &page.commands));
                if let Some((sites, commands)) =
                    format::restyle(old, sites, commands, &source, selection)
                {
                    return Some(reflow::Projection {
                        source,
                        sites,
                        style_commands: Some(commands),
                        ops: Vec::new(),
                        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                        shift: 0.,
                    });
                }
            }
            let widths = self.advances.get_or_init(|| ink::ascii_advances(cx));
            reflow::project_measured(page, source, state.cursor(), None, widths)
        });
        if self.local.is_some() {
            self.projected_text.remember(state.text());
        } else {
            self.projected_text.clear();
        }
    }

    pub fn insert_at(&self, index: usize, after: bool, cx: &App) -> Option<(usize, usize)> {
        let page = self.page.as_ref()?;
        let input = self.input.read(cx);
        if index != page.index
            || self.drag.is_some()
            || !page.features.place
            || !input.is_editable()
            || !self.composed_text.matches(input.text(), &page.source)
        {
            return None;
        }
        if after {
            page.after_slide()
        } else {
            Some((page.insertion()?, index))
        }
    }
    pub fn slides(&self) -> bool {
        self.page.as_ref().is_some_and(|p| p.features.place)
    }
    pub fn drawing_origin(&self, index: usize, cx: &App) -> Option<(usize, f32)> {
        let page = self.page.as_ref()?;
        let input = self.input.read(cx);
        if page.index != index
            || self.drag.is_some()
            || self.composing()
            || !input.is_editable()
            || !self.composed_text.matches(input.text(), &page.source)
        {
            return None;
        }
        let at = if page.features.place {
            page.insertion()?
        } else if page
            .sites
            .iter()
            .any(|s| s.range.start <= input.cursor() && input.cursor() <= s.range.end)
        {
            input.cursor()
        } else {
            // The writer can scroll away from the caret before opening the tool.
            page.sites
                .iter()
                .find(|s| s.kind == Kind::Literal)
                .or_else(|| page.sites.first())
                .map_or(page.source.len(), |s| s.range.start)
        };
        let em = page
            .area
            .as_ref()
            .map_or(if page.features.place { 18. } else { 10. }, |a| a.em);
        Some((at, em))
    }
    pub fn selected_text(&self, cx: &App) -> Option<Range<usize>> {
        if self.composing() {
            return None;
        }
        let range = self.input.read(cx).selected_range();
        if range.is_empty() || !self.selection_bounds(&range, cx) {
            return None;
        }
        Some(range)
    }
    pub fn width_px(&self) -> Option<u32> {
        self.measured.get().map(|(width, _)| width)
    }

    pub fn resize_target(&self) -> Option<u32> {
        let (width, changed) = self.measured.get()?;
        // Don't build a fresh texture for every pixel of live resizing.
        (self.page.is_some()
            && self.drag.is_none()
            && changed.elapsed() >= std::time::Duration::from_millis(90))
        .then_some(width)
    }

    pub fn replace_image(&mut self, raster: Raster, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.page.as_mut() {
            let old = std::mem::replace(&mut page.raster, raster);
            cx.drop_image(old.image, Some(window));
            cx.notify();
        }
    }

    fn discard_drag(&mut self, window: Option<&mut Window>, cx: &mut App) {
        self.cancel_keys = None;
        if let Some((_, raster)) = self.drag.take().and_then(|d| d.preview) {
            cx.drop_image(raster.image, window);
        }
    }

    pub fn take_placement(&mut self) -> Option<Placement> {
        self.drag
            .as_mut()?
            .take_placement(self.page.as_ref()?, self.drag_id)
    }

    pub fn preview(
        &mut self,
        ticket: Placement,
        result: anyhow::Result<Raster>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.drag.as_mut() {
            if let Some(old) = drag.accept(ticket, result) {
                cx.drop_image(old, Some(window));
            }
            cx.notify();
        }
    }

    pub fn scroll_handle(&self) -> &gpui_kit::ScrollHandle {
        &self.scroll
    }
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.motion = Motion::default();
        self.board = Default::default();
        self.stack.clear(cx);
        self.index = Default::default();
        self.scroll.set_offset(Default::default());
        self.discard_page(window, cx);
    }

    fn discard_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.local = None;
        self.composed_text.clear();
        self.projected_text.clear();
        self.spelling = None;
        self.selecting = None;
        self.first_press = None;
        self.discard_drag(Some(window), cx);
        self.clicked = None;
        if let Some(old) = self.page.take() {
            cx.drop_image(old.raster.image, Some(window));
        }
        cx.notify();
    }

    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.stack.updated(&page, self.page.as_ref(), cx);
        self.install(page, window, cx);
    }

    fn install(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let turn = self.motion.turn.take();
        // A fresh composition can arrive while the caret is at a command
        // edge. Rebind only to an exact origin on that new page.
        let reopened = self.spelling.as_ref().and_then(|open| {
            let local = self.local.as_ref()?;
            if local.source != page.source.as_ref()
                || !self.input.read(cx).focus_handle(cx).is_focused(window)
            {
                return None;
            }
            let site = page.commands.iter().find(|s| s.range == open.span)?;
            Some(spelling::Open {
                site: site.clone(),
                span: site.range.clone(),
            })
        });
        let saved = self.clicked.and_then(|(head, i)| {
            let site = self.sites(cx)?.get(i)?;
            if self.page.as_ref()?.index != page.index {
                return None;
            }
            navigation::relocate(&page.sites, head, site)
        });
        self.board.install(&page);
        self.discard_page(window, cx);
        self.clicked = saved;
        self.spelling = reopened;
        let visit = self
            .stack
            .visit
            .take()
            .is_some_and(|i| i.min(page.count.saturating_sub(1)) == page.index);
        self.page = Some(page);
        if self.composing() {
            // A page requested before composition started may arrive now.
            self.project_input(cx);
        } else if visit
            && !window.has_marked_text(cx)
            && (window.focused(cx).is_none()
                || self.input.read(cx).focus_handle(cx).is_focused(window))
        {
            self.focus_paper(window, cx);
        } else if self.input.read(cx).focus_handle(cx).is_focused(window) {
            self.follow_spelling(cx);
        }
        if let Some(turn) = turn {
            self.arrive(turn, window, cx);
        }
    }

    // The desktop has already requested the new page. If the user edits
    // or clicks again before its map is ready, invalidate that request too.
    fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(turn) = self.motion.turn.take() {
            cx.emit(Action::SwitchPage(turn.origin));
        }
    }

    // Keep the native left/right action except when the next visible
    // position is separated from this one by hidden structural whitespace.
    fn step_indent(
        &mut self,
        right: bool,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let input = self.input.read(cx);
        let selection = input.selected_range();
        if !extend && !selection.is_empty() {
            return None;
        }
        let (source, sites) = self.contents(cx)?;
        let head = crate::indent::step(source, input.cursor(), right)?;
        let i = sites.iter().position(|s| {
            (s.range.start == head || s.range.end == head)
                && (s.kind != Kind::Embedding || spelling::command(source, s))
        })?;
        let anchor = if !extend {
            head
        } else if input.is_selection_reversed() {
            selection.end
        } else {
            selection.start
        };
        self.cancel_turn(cx);
        self.motion.reset();
        self.motion.follow.set(true);
        self.clicked = Some((head, i));
        self.select(
            anchor.min(head)..anchor.max(head),
            head < anchor,
            false,
            w,
            cx,
        );
        self.follow_spelling(cx);
        Some(())
    }

    // An unmapped position belongs to the native editor. A mapped edge
    // still consumes the arrow at the beginning and end of the document.
    fn vertical(
        &mut self,
        down: bool,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        if let Some(turn) = &mut self.motion.turn {
            if !turn.repeat(down, extend) {
                self.cancel_turn(cx);
            }
            return Some(());
        }
        let page = self.page.as_ref()?;
        let (source, sites) = self.contents(cx)?;
        let input = self.input.read(cx);
        let head = input.cursor();
        let anchor = extend.then(|| {
            let selection = input.selected_range();
            if input.is_selection_reversed() {
                selection.end
            } else {
                selection.start
            }
        });
        let site = caret(sites, head, self.clicked)?;
        let x = self
            .motion
            .aim
            .unwrap_or_else(|| navigation::edge(site, head));
        if let Some(target) = navigation::destination_with_commands(
            sites,
            Some(site),
            down,
            x,
            (!extend).then_some(source),
        ) {
            self.land(target, anchor, x, w, cx);
        } else if !page.features.place {
            if let Some(next) = navigation::adjacent(page.index, page.count, down) {
                self.motion.turn = Some(Turn {
                    origin: page.index,
                    page: next,
                    head,
                    anchor,
                    down,
                    x,
                    repeats: 0,
                });
                cx.emit(Action::SwitchPage(next));
            }
        }
        Some(())
    }

    fn arrive(&mut self, mut turn: Turn, w: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let Some(page) = &self.page else { return };
        if turn.page != page.index
            || page.features.place
            || input.cursor() != turn.head
            || !input.focus_handle(cx).is_focused(w)
            || w.has_marked_text(cx)
            || !self.motion.active
        {
            return;
        }
        let Some(sites) = self.sites(cx) else { return };
        if let Some(target) = navigation::destination_with_commands(
            sites,
            None,
            turn.down,
            turn.x,
            turn.anchor.is_none().then_some(page.source.as_ref()),
        ) {
            self.land(target, turn.anchor, turn.x, w, cx);
            for _ in 0..turn.repeats {
                if self
                    .vertical(turn.down, turn.anchor.is_some(), w, cx)
                    .is_none()
                {
                    break;
                }
            }
        } else if let Some(next) = navigation::adjacent(turn.page, page.count, turn.down) {
            // A plate or formula may fill an entire page.
            turn.page = next;
            self.motion.turn = Some(turn);
            cx.emit(Action::SwitchPage(next));
        } else {
            cx.emit(Action::SwitchPage(turn.origin));
        }
    }

    fn land(
        &mut self,
        (head, index): (usize, usize),
        anchor: Option<usize>,
        x: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = anchor.unwrap_or(head);
        self.clicked = Some((head, index));
        self.motion.aim = Some(x);
        self.motion.follow.set(true);
        self.select(head.min(start)..head.max(start), head < start, false, w, cx);
        self.follow_spelling(cx);
    }

    fn sites(&self, cx: &App) -> Option<&[Site]> {
        self.contents(cx).map(|(_, sites)| sites)
    }

    fn contents(&self, cx: &App) -> Option<(&str, &[Site])> {
        let page = self.page.as_ref()?;
        let input = self.input.read(cx).text();
        match &self.local {
            Some(l) => self
                .projected_text
                .matches(input, &l.source)
                .then_some((&l.source, &l.sites)),
            None => self
                .composed_text
                .matches(input, &page.source)
                .then_some((&page.source, &page.sites)),
        }
    }

    fn select(
        &mut self,
        range: Range<usize>,
        reverse: bool,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |state, cx| {
            state.set_selected_range_with_direction(range, reverse, cx);
            state.focus(window, cx);
        });
        if open {
            self.motion = Motion::default();
            self.clicked = None;
            cx.emit(Action::OpenSource);
        }
        cx.notify();
    }

    fn click(
        &mut self,
        (x, y): (f32, f32),
        extend: bool,
        double: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source, sites)) = self.contents(cx) else {
            return;
        };
        let hit_site = if extend {
            hit(sites, x, y)
        } else {
            mapping::press(source, sites, x, y)
        };
        let Some(site) = hit_site
            .filter(|s| !extend || s.kind != Kind::Embedding)
            .or_else(|| {
                extend
                    .then(|| navigation::closest(sites, x, y))
                    .flatten()
                    .map(|i| &sites[i])
            })
        else {
            return;
        };
        let site = super::headings::title_start(site, sites, source).unwrap_or(site);
        if site.kind == Kind::Embedding {
            if !extend && !double && spelling::command(source, site) {
                let head = spelling::near(source, site, x);
                self.motion.reset();
                self.motion.active = true;
                self.select(head..head, false, false, window, cx);
                if !self.follow_spelling(cx) {
                    cx.emit(Action::OpenSource);
                }
                return;
            }
            // Generated material (notably the table of contents) is not an
            // editable literal. A click must not replace its underlying call.
            if double && !extend {
                return self.select(site.range.clone(), false, true, window, cx);
            }
            return;
        }
        if let Some((unit, anchor)) = self.selecting.as_ref().and_then(|s| s.unit.as_ref()) {
            if let Some(range) = unit.range(source, sites, site) {
                let (range, reverse) = words::extend(anchor, range);
                self.clicked = None;
                return self.select(range, reverse, false, window, cx);
            }
        }
        let head = if x < (site.left + site.right) * 0.5 {
            site.range.start
        } else {
            site.range.end
        };
        let anchor = if extend {
            let state = self.input.read(cx);
            let previous = state.selected_range();
            if state.is_selection_reversed() {
                previous.end
            } else {
                previous.start
            }
        } else {
            head
        };
        self.clicked = sites
            .iter()
            .position(|s| std::ptr::eq(s, site))
            .map(|i| (head, i));
        self.motion.reset();
        self.motion.active = true;
        self.select(
            anchor.min(head)..anchor.max(head),
            head < anchor,
            false,
            window,
            cx,
        );
    }

    fn multiple_press(
        &self,
        (x, y): (f32, f32),
        count: usize,
        cx: &App,
    ) -> Option<(words::Unit, Range<usize>)> {
        let unit = if count == 2 {
            words::Unit::Word
        } else {
            words::Unit::Paragraph
        };
        let (text, sites) = self.contents(cx)?;
        let range = if let Some(i) = self.first_press {
            let page = self.page.as_ref()?;
            if text != page.source.as_ref() || mapping::press(text, &page.sites, x, y).is_none() {
                return None;
            }
            unit.range(text, &page.sites, page.sites.get(i)?)?
        } else {
            let hit = mapping::press(text, sites, x, y)?;
            unit.range(text, sites, hit)?
        };
        Some((unit, range))
    }

    fn press(
        &mut self,
        event: &MouseDownEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag.is_some() || window.has_marked_text(cx) || self.sites(cx).is_none() {
            return;
        }
        let point = fraction(event.position, bounds);
        if self.board_press(event, bounds, point, window, cx) {
            return;
        }
        if let Some(page) = &self.page {
            if self.follow_link(page.index, point, event, window, cx) {
                return;
            }
        }
        if self.linked_source.get()
            && event.click_count == 1
            && !event.modifiers.shift
            && !event.modifiers.alt
            && !event.modifiers.control
            && !event.modifiers.platform
            && !self.composing()
            && self.local.is_none()
            && self.links_ready(cx)
        {
            // Keep the typed page visible. Use the same UTF-8 ranges as the
            // paper editor, without opening the in-place spelling projection.
            if let Some((source, sites)) = self.contents(cx) {
                if let Some(site) = mapping::press(source, sites, point.0, point.1) {
                    let site = super::headings::title_start(site, sites, source).unwrap_or(site);
                    let at = if site.kind == Kind::Embedding {
                        spelling::command(source, site)
                            .then(|| spelling::near(source, site, point.0))
                    } else {
                        Some(if point.0 > (site.left + site.right) * 0.5 {
                            site.range.end
                        } else {
                            site.range.start
                        })
                    };
                    if let Some(at) = at.filter(|&i| source.is_char_boundary(i)) {
                        let site_kind_is_text = site.kind != Kind::Embedding;
                        self.focus_source(cx);
                        self.select(at..at, false, false, window, cx);
                        cx.emit(Action::SourceAt);
                        if self.writing && site_kind_is_text {
                            self.selecting = Some(stack::Selection::new(event.position));
                        }
                        return;
                    }
                }
            }
        }
        if !self.writing && !self.index.rows.is_empty() {
            return;
        }
        self.stack.visit = None;
        self.stack.screen = None;
        if event.click_count == 1 || event.modifiers.shift {
            self.first_press = None;
        }
        if event.click_count == 2 && !event.modifiers.shift {
            // An open heading may be projecting the rest of this sheet.
            // Use only ranges from the same map that was actually painted.
            if let Some(range) = self
                .contents(cx)
                .and_then(|(text, sites)| drawing_site(text, sites, point))
            {
                self.selecting = None;
                cx.emit(Action::Drawing(range));
                return;
            }
        }
        if !event.modifiers.shift && self.local.is_none() {
            if let Some(page) = self.page.as_ref() {
                match placement::press(page, event.position, point) {
                    Some(placement::Hit::Open(command)) => {
                        return self.select(command, false, true, window, cx)
                    }
                    Some(placement::Hit::Grab(_)) if event.click_count >= 2 => {
                        return self.click(point, false, true, window, cx);
                    }
                    Some(placement::Hit::Grab(drag)) if self.input.read(cx).is_editable() => {
                        self.drag_id = self.drag_id.wrapping_add(1);
                        self.drag = Some(drag);
                        let weak = cx.weak_entity();
                        let id = window.window_handle().window_id();
                        self.cancel_keys = Some(cx.intercept_keystrokes(move |event, w, cx| {
                            if event.keystroke.key == "escape"
                                && w.window_handle().window_id() == id
                            {
                                let _ = weak.update(cx, |this, cx| {
                                    this.discard_drag(Some(w), cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                });
                            }
                        }));
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            }
        }
        if event.click_count >= 2 && !event.modifiers.shift {
            if let Some((unit, span)) = self.multiple_press(point, event.click_count, cx) {
                self.cancel_turn(cx);
                self.motion.reset();
                self.motion.active = true;
                self.clicked = None;
                if self.first_press.is_some() {
                    self.close_spelling(cx);
                }
                let mut gesture = stack::Selection::new(event.position);
                gesture.unit = Some((unit, span.clone()));
                self.selecting = Some(gesture);
                return self.select(span, false, false, window, cx);
            }
        }
        self.selecting = None;
        if let Some((source, sites)) = self.contents(cx) {
            let Some(site) = mapping::press(source, sites, point.0, point.1) else {
                return;
            };
            let site = super::headings::title_start(site, sites, source).unwrap_or(site);
            if site.kind != Kind::Embedding {
                if self.local.is_none() && !event.modifiers.shift {
                    self.first_press = sites.iter().position(|s| std::ptr::eq(s, site));
                }
                self.selecting = Some(stack::Selection::new(event.position));
            }
        }
        self.cancel_turn(cx);
        self.click(
            point,
            event.modifiers.shift,
            event.click_count >= 2,
            window,
            cx,
        );
    }

    fn track(
        &mut self,
        bounds: &Area,
        pos: Point<Pixels>,
        held: bool,
        up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.board_track(bounds, pos, held, up, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.selecting.is_some() {
            self.track_selection(pos, held, up, window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(drag) = self.drag.as_mut().filter(|d| d.committed.is_none()) else {
            return;
        };
        cx.stop_propagation();
        cx.notify();
        let (Some(page), Some(bounds)) = (&self.page, bounds.get()) else {
            return self.discard_drag(Some(window), cx);
        };
        let input = self.input.read(cx);
        if !held
            || !input.is_editable()
            || !self.composed_text.matches(input.text(), &page.source)
            || window.has_marked_text(cx)
        {
            return self.discard_drag(Some(window), cx);
        }
        drag.track(page, pos, fraction(pos, bounds));
        if !up {
            return;
        }
        self.cancel_keys = None;
        if !drag.moving {
            let point = drag.grab;
            self.discard_drag(Some(window), cx);
            self.click(point, false, false, window, cx);
        } else if let Some((bytes, text)) = drag.edit(page) {
            // Both coordinates form a single undo operation. Keep painting
            // the released position while the checked source map catches up.
            let after = self.input.update(cx, |state, cx| {
                state.replace_range_atomically(bytes, &text, window, cx);
                state.focus(window, cx);
                state.text().to_string()
            });
            drag.committed = Some(after);
        } else {
            self.discard_drag(Some(window), cx);
        }
    }

    fn drop_image(
        &mut self,
        paths: &ExternalPaths,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let [path] = paths.paths() else { return };
        let Some(page) = &self.page else { return };
        let Some(at) = page.insertion() else { return };
        let state = self.input.read(cx);
        if self.drag.is_some()
            || !state.is_editable()
            || !self.composed_text.matches(state.text(), &page.source)
            || window.has_marked_text(cx)
        {
            return;
        }
        let (x, y) = fraction(window.mouse_position(), bounds);
        cx.emit(Action::Drop {
            path: path.clone(),
            x: x.clamp(0., 1.) * page.width_pt,
            y: y.clamp(0., 1.) * page.height_pt,
            at,
        });
    }
}

fn drawing_site(source: &str, sites: &[Site], (x, y): (f32, f32)) -> Option<Range<usize>> {
    sites
        .iter()
        .rev()
        .find(|s| {
            s.left <= x && x <= s.right && s.top <= y && y <= s.bottom && s.is_drawing(source)
        })
        .map(|s| s.range.clone())
}

fn caret(sites: &[Site], head: usize, clicked: Option<(usize, usize)>) -> Option<&Site> {
    clicked
        .filter(|&(byte, _)| byte == head)
        .and_then(|(_, i)| sites.get(i))
        .filter(|s| s.kind != Kind::Embedding)
        .or_else(|| {
            sites
                .iter()
                .filter(|s| {
                    s.kind != Kind::Embedding && (s.range.start == head || s.range.end == head)
                })
                .min_by_key(|s| s.range.start != head)
        })
}

// Capture the release outside the paper and clamp the entire frame to the page.
fn capture(area: Area, cx: &Context<Paper>) -> impl IntoElement {
    let weak = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let down = weak.clone();
            let bounds = area.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    let _ = down.update(cx, |this, cx| {
                        this.track(
                            &bounds,
                            event.position,
                            event.pressed_button == Some(MouseButton::Left),
                            false,
                            window,
                            cx,
                        )
                    });
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let _ = weak.update(cx, |this, cx| {
                        this.track(&area, event.position, true, true, window, cx)
                    });
                }
            });
        },
    )
    .absolute()
    .size(px(0.))
}

impl Paper {
    fn sheet(&mut self, tone: Tone, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let measured = self.measured.clone();
        let last_bounds = self.last_bounds.clone();
        let mut sheet = div()
            .id("yumark-sheet")
            .relative()
            .flex_none()
            .w_full()
            .on_prepaint(move |bounds, window, _| {
                last_bounds.set(Some(bounds));
                // GPUI snaps each texture edge separately at fractional DPI.
                let width = window.pixel_snap(bounds.right()) - window.pixel_snap(bounds.left());
                let width = (f32::from(width) * window.scale_factor()).round() as u32;
                if width > 0 && measured.get().map(|(w, _)| w) != Some(width) {
                    measured.set(Some((width, std::time::Instant::now())));
                }
            });
        let Some(page) = &self.page else { return sheet };
        let generation = self.generation;
        sheet = sheet.on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            if generation != this.generation || this.scroll.bounds().contains(&event.position) {
                return;
            }
            this.cancel_turn(cx);
            this.motion = Motion::default();
            this.clicked = None;
        }));
        let (image, ops) = match self.drag.as_ref() {
            Some(drag) => drag.paint(page),
            None => (page.raster.image.clone(), vec![]),
        };
        let size = image.size(0);
        sheet = sheet
            .aspect_ratio(size.width.0 as f32 / size.height.0 as f32)
            .bg(tone.background())
            .shadow_sm()
            .child(
                img(image.clone())
                    .grayscale(self.reading.style == 6 && !self.writing)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        if let Some(ops) = self.board_preview(page) {
            sheet = sheet.child(ink::overlay(image.clone(), ops, tone));
        }
        if !ops.is_empty() {
            sheet = sheet.child(ink::overlay(image, ops, tone));
        }
        let Some(sites) = self.sites(cx) else {
            return sheet;
        };
        let generation = self.generation;
        let area = Area::default();
        if self.links_ready(cx) {
            sheet = sheet.children(page.features.relations.cursors(
                &page.features.links,
                page.width_pt,
                page.height_pt,
                (!self.no_hover).then_some(&self.index),
                cx,
            ));
        }
        let press = area.clone();
        let record = area.clone();
        sheet = sheet
            .cursor_text()
            .on_prepaint(move |bounds, _, _| record.set(Some(bounds)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if let Some(bounds) = press.get().filter(|_| this.generation == generation) {
                        window.prevent_default();
                        this.press(event, bounds, window, cx);
                    }
                }),
            );
        sheet = sheet.child(capture(area.clone(), cx));
        if let Some(local) = &self.local {
            sheet = sheet.child(ink::overlay(
                page.raster.image.clone(),
                local.ops.clone(),
                tone,
            ));
        } else if page.features.place {
            let drops = area.clone();
            sheet = sheet.on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                cx.stop_propagation();
                if let Some(bounds) = drops.get().filter(|_| this.generation == generation) {
                    this.drop_image(paths, bounds, window, cx);
                }
            }));
            if let Some(area_info) = page.area.as_ref() {
                let frame = |x: u32, y: u32, w: u32, h: u32| {
                    div()
                        .absolute()
                        .left(relative(x as f32 / page.width_pt))
                        .top(relative(y as f32 / page.height_pt))
                        .w(relative(w as f32 / page.width_pt))
                        .h(relative(h as f32 / page.height_pt))
                };
                for p in area_info.panels.iter().filter(|p| p.page == page.index) {
                    if p.source.as_ref().is_some_and(|s| s.movable()) {
                        sheet = sheet.child(frame(p.x, p.y, p.width, p.height).cursor_move());
                    }
                }
                if let Some(drag) = self.drag.as_ref().filter(|d| d.moving) {
                    let (w, h) = drag.size();
                    return sheet.cursor_move().child(
                        frame(drag.point.0, drag.point.1, w, h)
                            .id("yumark-drag-frame")
                            .border_1()
                            .border_color(if drag.rejected == Some(drag.point) {
                                tone.color(0xb42318, 0xffac99)
                            } else {
                                tone.color(0x126759, 0x79d7bc)
                            }),
                    );
                }
            }
        }
        if self.writing && self.local.is_none() && page.features.place {
            sheet = self.board_overlay(sheet, page, tone, cx);
            if self.board.active() {
                return sheet;
            }
        }
        let input = self.input.read(cx);
        let selection = input.selected_range();
        if self.spelling.is_some() || self.marked.is_some() || !selection.is_empty() {
            sheet = sheet.child(ink::highlights(
                sites,
                self.spelling.is_some(),
                self.marked.as_ref(),
                &selection,
                tone,
            ));
        }
        // cursor() returns the end of the entire preedit. Its active
        // selection can be inside the phrase during conversion.
        let head = if self.composing() {
            if input.is_selection_reversed() {
                selection.start
            } else {
                selection.end
            }
        } else {
            input.cursor()
        };
        if let Some(s) = caret(sites, head, self.clicked) {
            let x = navigation::edge(s, head);
            sheet = sheet.child(
                div()
                    .id("yumark-caret")
                    .when(self.motion.follow.take(), |d| {
                        let scroll = self.scroll.clone();
                        d.on_prepaint(move |bounds, w, cx| {
                            let viewport = scroll.bounds();
                            let delta = if bounds.top() < viewport.top() {
                                viewport.top() - bounds.top() + px(12.)
                            } else if bounds.bottom() > viewport.bottom() {
                                viewport.bottom() - bounds.bottom() - px(12.)
                            } else {
                                return;
                            };
                            w.defer(cx, move |w, _| {
                                let mut pos = scroll.offset();
                                pos.y = (pos.y + delta).clamp(-scroll.max_offset().y, px(0.));
                                scroll.set_offset(pos);
                                w.refresh();
                            });
                        })
                    })
                    .absolute()
                    .left(relative(x))
                    .top(relative(s.top))
                    .w(px(1.5))
                    .h(relative(s.bottom - s.top))
                    .bg(tone.color(0x1463d0, 0x8acaff)),
            );
        }
        sheet.children(self.format_bar(tone, w, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clicked_edge_wins_at_a_shared_wrap_byte() {
        let site = |range, row, kind| Site {
            range,
            kind,
            paragraph: 0,
            row,
            left: 0.,
            right: 1.,
            top: row as f32 / 2.,
            bottom: (row + 1) as f32 / 2.,
        };
        let sites = [
            site(0..6, 0, Kind::Embedding),
            site(0..3, 0, Kind::Literal),
            site(3..6, 1, Kind::Literal),
        ];
        assert_eq!(caret(&sites, 3, Some((3, 1))).unwrap().row, 0);
        assert_eq!(caret(&sites, 3, None).unwrap().row, 1);
        assert_eq!(caret(&sites, 6, Some((3, 1))).unwrap().row, 1);
        assert!(caret(&sites, 4, None).is_none());
    }
}
