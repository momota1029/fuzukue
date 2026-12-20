//! The editor remains the only IME client, text store and undo history.
use super::{
    engine::Page,
    formula, ink,
    mapping::{hit, Kind, Site},
    navigation::{self, Motion, Turn},
    placement::{self, Drag, Placement},
    reflow,
};
use gpui_kit::{
    base::{input::RopeExt as _, ElementExt as _},
    canvas,
    component::input::{EditorState, InputEvent},
    div, img,
    prelude::*,
    px, relative, rgb, rgba, App, Bounds, Context, Entity, EntityInputHandler, EventEmitter,
    ExternalPaths, Focusable as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, RenderImage, Subscription, Window,
};
use std::{cell::Cell, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
#[path = "ime_tests.rs"]
mod ime_tests;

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
    /// A visual arrow crossed the edge of this manuscript page.
    SwitchPage(usize),
}

pub struct Paper {
    measured: Rc<Cell<Option<(u32, std::time::Instant)>>>,
    input: Entity<EditorState>,
    page: Option<Page>,
    generation: u64,
    local: Option<reflow::Projection>,
    // Index into the last checked page, independent of edits in a projection.
    formula: Option<usize>,
    marked: Option<Range<usize>>,
    advances: std::cell::OnceCell<[f32; 128]>,
    drag: Option<Drag>,
    selecting: Option<Point<Pixels>>,
    cancel_keys: Option<Subscription>,
    // At a line break, the same byte can denote either visual edge.
    clicked: Option<(usize, usize)>,
    motion: Motion,
    scroll: gpui_kit::ScrollHandle,
}

impl EventEmitter<Action> for Paper {}

type Area = Rc<Cell<Option<Bounds<Pixels>>>>;

fn fraction(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f32, f32) {
    (
        (pos.x - bounds.left()) / bounds.size.width,
        (pos.y - bounds.top()) / bounds.size.height,
    )
}

impl Paper {
    pub fn new(input: Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let vertical = cx.intercept_keystrokes(move |event, w, cx| {
            let key = &event.keystroke;
            let mods = key.modifiers;
            let _ = owner.update(cx, |this, cx| {
                if !this.input.read(cx).focus_handle(cx).is_focused(w) {
                    return;
                }
                if key.key == "escape" && !w.has_marked_text(cx) && this.formula.is_some() {
                    if let Some(end) = this.sites(cx).and_then(|sites| {
                        sites
                            .iter()
                            .filter(|s| s.kind == Kind::Spelling)
                            .map(|s| s.range.end)
                            .max()
                    }) {
                        this.select(end..end, false, false, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
                if !this.motion.active {
                    return;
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
        cx.on_release(move |_, _| drop(vertical)).detach();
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
                this.follow_formula(cx);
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
            if let Some(page) = this.page.take() {
                cx.drop_image(page.image, None);
            }
        })
        .detach();
        Self {
            measured: Rc::default(),
            input,
            page: None,
            generation: 0,
            local: None,
            formula: None,
            marked: None,
            advances: Default::default(),
            drag: None,
            selecting: None,
            cancel_keys: None,
            clicked: None,
            motion: Motion::default(),
            scroll: gpui_kit::ScrollHandle::new(),
        }
    }

    pub fn focus_source(&mut self, cx: &mut Context<Self>) {
        self.cancel_turn(cx);
        self.motion = Motion::default();
        self.clicked = None;
        cx.notify();
    }

    pub fn composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn editing_formula(&self, page: usize) -> bool {
        self.formula.is_some() && self.page.as_ref().is_some_and(|p| p.index == page)
    }

    fn follow_formula(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.page.as_ref() else {
            return false;
        };
        let input = self.input.read(cx);
        let selection = input.selected_range();
        let head = input.cursor();
        let inside = |span: &Range<usize>| span.start < selection.start && selection.end < span.end;
        if self.formula.is_some() {
            if let Some(local) = &self.local {
                if input.text() == local.source.as_str() {
                    let mut sites = local.sites.iter().filter(|s| s.kind == Kind::Spelling);
                    if let Some(first) = sites.next() {
                        let last = sites.last().unwrap_or(first);
                        if inside(&(first.range.start..last.range.end)) {
                            return true;
                        }
                    }
                }
            }
        }
        let next = if selection.is_empty() && input.text() == &*page.source {
            page.sites
                .iter()
                .enumerate()
                .filter(|(_, s)| inside(&s.range) && formula::math(&page.source, s))
                .min_by_key(|(_, s)| s.range.len())
                .map(|(i, s)| (i, s.range.clone()))
        } else if let Some(i) = self.formula {
            formula::changed(
                &page.source,
                page.sites[i].range.clone(),
                &input.text().to_string(),
            )
            .filter(inside)
            .map(|span| (i, span))
        } else {
            None
        };
        if let Some((i, span)) = next {
            let widths = self.advances.get_or_init(|| ink::ascii_advances(cx));
            if let Some(projection) = formula::project(
                page,
                &page.sites[i],
                input.text().to_string(),
                span,
                head,
                widths,
            ) {
                self.local = Some(projection);
                self.formula = Some(i);
                self.clicked = None;
                self.motion.follow.set(true);
                return true;
            }
        }
        self.close_formula();
        false
    }

    fn close_formula(&mut self) {
        if self.formula.take().is_some() {
            self.local = None;
            self.clicked = None;
        }
    }

    pub fn close_unfocused_formula(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.formula.is_some()
            && !self.input.read(cx).focus_handle(cx).is_focused(window)
            && !self.composing()
        {
            self.close_formula();
            cx.notify();
        }
    }

    fn project_input(&mut self, cx: &mut Context<Self>) {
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
        if self.follow_formula(cx) {
            return;
        }
        let state = self.input.read(cx);
        if self
            .local
            .as_ref()
            .is_some_and(|local| state.text() == local.source.as_str())
        {
            return;
        }
        self.local = self.page.as_ref().and_then(|page| {
            if state.text() == &*page.source {
                return None;
            }
            let widths = self.advances.get_or_init(|| ink::ascii_advances(cx));
            reflow::project_measured(page, state.text().to_string(), state.cursor(), None, widths)
        });
    }

    pub fn insert_at(&self, index: usize, after: bool, cx: &App) -> Option<(usize, usize)> {
        let page = self.page.as_ref()?;
        let input = self.input.read(cx);
        if index != page.index
            || self.drag.is_some()
            || !page.features.place
            || !input.is_editable()
            || input.text() != page.source.as_ref()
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
    pub fn selected_text(&self, cx: &App) -> Option<Range<usize>> {
        if self.composing() {
            return None;
        }
        let range = self.input.read(cx).selected_range();
        let sites = self.sites(cx)?;
        if range.is_empty()
            || !sites
                .iter()
                .any(|s| s.kind != Kind::Embedding && s.range.start == range.start)
            || !sites
                .iter()
                .any(|s| s.kind != Kind::Embedding && s.range.end == range.end)
        {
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

    pub fn replace_image(
        &mut self,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.page.as_mut() {
            cx.drop_image(std::mem::replace(&mut page.image, image), Some(window));
            cx.notify();
        }
    }

    fn discard_drag(&mut self, window: Option<&mut Window>, cx: &mut App) {
        self.cancel_keys = None;
        if let Some((_, image)) = self.drag.take().and_then(|d| d.preview) {
            cx.drop_image(image, window);
        }
    }

    pub fn take_placement(&mut self) -> Option<Placement> {
        self.drag
            .as_mut()?
            .take_placement(self.page.as_ref()?, self.generation)
    }

    pub fn preview(
        &mut self,
        ticket: Placement,
        result: anyhow::Result<Arc<RenderImage>>,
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
        self.scroll.set_offset(Default::default());
        self.discard_page(window, cx);
    }

    fn discard_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.local = None;
        self.formula = None;
        self.selecting = None;
        self.discard_drag(Some(window), cx);
        self.clicked = None;
        if let Some(old) = self.page.take() {
            cx.drop_image(old.image, Some(window));
        }
        cx.notify();
    }

    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let turn = self.motion.turn.take();
        let saved = self.clicked.and_then(|(head, i)| {
            let site = self.sites(cx)?.get(i)?;
            if self.page.as_ref()?.index != page.index {
                return None;
            }
            navigation::relocate(&page.sites, head, site)
        });
        self.discard_page(window, cx);
        self.clicked = saved;
        self.page = Some(page);
        if self.composing() {
            // A page requested before composition started may arrive now.
            self.project_input(cx);
        } else if self.input.read(cx).focus_handle(cx).is_focused(window) {
            self.follow_formula(cx);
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
        if let Some(target) = navigation::destination_with_math(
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
        if let Some(target) = navigation::destination_with_math(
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
        self.follow_formula(cx);
    }

    fn sites(&self, cx: &App) -> Option<&[Site]> {
        self.contents(cx).map(|(_, sites)| sites)
    }

    fn contents(&self, cx: &App) -> Option<(&str, &[Site])> {
        let page = self.page.as_ref()?;
        let (text, sites) = self
            .local
            .as_ref()
            .map(|l| (l.source.as_str(), l.sites.as_slice()))
            .unwrap_or((&page.source, &page.sites));
        (self.input.read(cx).text() == text).then_some((text, sites))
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
        let hit_site = sites
            .iter()
            .find(|s| {
                s.kind == Kind::Spelling
                    && s.left <= x
                    && x <= s.right
                    && s.top <= y
                    && y <= s.bottom
            })
            .or_else(|| hit(sites, x, y));
        let Some(site) = hit_site.or_else(|| {
            // Dragging through a margin extends to the closest visible text edge.
            if !extend {
                return None;
            }
            sites
                .iter()
                .filter(|s| s.kind != Kind::Embedding)
                .min_by(|a, b| {
                    let distance = |s: &Site| {
                        let dy = (y - s.bottom).max(s.top - y).max(0.);
                        let dx = (x - s.right).max(s.left - x).max(0.);
                        (dy, dx)
                    };
                    distance(a)
                        .partial_cmp(&distance(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }) else {
            if self.formula.is_some() && !extend {
                window.blur(cx);
            }
            return;
        };
        let site = super::headings::title_start(site, sites, source).unwrap_or(site);
        if site.kind == Kind::Embedding {
            if !extend && !double && formula::math(source, site) {
                let head = formula::near(source, site, x);
                self.motion.reset();
                self.motion.active = true;
                self.select(head..head, false, false, window, cx);
                if !self.follow_formula(cx) {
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
        self.cancel_turn(cx);
        let point = fraction(event.position, bounds);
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
                        self.generation = self.generation.wrapping_add(1);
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
        self.selecting = None;
        if let Some((source, sites)) = self.contents(cx) {
            if hit(sites, point.0, point.1).is_some_and(|site| {
                site.kind != Kind::Embedding
                    || super::headings::title_start(site, sites, source).is_some()
            }) {
                self.selecting = Some(event.position);
            }
        }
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
        if let Some(start) = self.selecting {
            if up || !held || window.has_marked_text(cx) {
                self.selecting = None;
            }
            if held
                && !window.has_marked_text(cx)
                && (f32::from(pos.x - start.x).abs() >= 2.
                    || f32::from(pos.y - start.y).abs() >= 2.)
            {
                if let Some(bounds) = bounds.get() {
                    self.click(fraction(pos, bounds), true, false, window, cx);
                }
            }
            if up && self.formula.is_some() {
                self.follow_formula(cx);
                cx.notify();
            }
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
            || input.text() != page.source.as_ref()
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
            || state.text() != page.source.as_ref()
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

impl Render for Paper {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.measured.clone();
        let mut sheet = div()
            .id("yumark-sheet")
            .relative()
            .flex_none()
            .w_full()
            .on_prepaint(move |bounds, window, _| {
                // GPUI snaps each texture edge separately at fractional DPI.
                let width = window.pixel_snap(bounds.right()) - window.pixel_snap(bounds.left());
                let width = (f32::from(width) * window.scale_factor()).round() as u32;
                if width > 0 && measured.get().map(|(w, _)| w) != Some(width) {
                    measured.set(Some((width, std::time::Instant::now())));
                }
            });
        let Some(page) = &self.page else { return sheet };
        sheet = sheet.on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.cancel_turn(cx);
            this.motion = Motion::default();
            this.clicked = None;
        }));
        let (image, ops) = match self.drag.as_ref() {
            Some(drag) => drag.paint(page),
            None => (page.image.clone(), vec![]),
        };
        let size = image.size(0);
        sheet = sheet
            .aspect_ratio(size.width.0 as f32 / size.height.0 as f32)
            .shadow_sm()
            .child(
                img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        if !ops.is_empty() {
            sheet = sheet.child(ink::overlay(image, ops));
        }
        let Some(sites) = self.sites(cx) else {
            return sheet;
        };
        let generation = self.generation;
        let area = Area::default();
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
            sheet = sheet.child(ink::overlay(page.image.clone(), local.ops.clone()));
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
                            .border_color(rgb(if drag.rejected == Some(drag.point) {
                                0xb42318
                            } else {
                                0x126759
                            })),
                    );
                }
            }
        }
        // Mark the editable spelling, including both delimiters. The
        // tint follows the actual projected rows, even on a wrapped line.
        if self.formula.is_some() {
            for s in sites.iter().filter(|s| s.kind == Kind::Spelling) {
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(s.left))
                        .top(relative(s.top))
                        .w(relative(s.right - s.left))
                        .h(relative(s.bottom - s.top))
                        .bg(rgba(0x147c6920))
                        .border_b_1()
                        .border_color(rgb(0x469c88)),
                );
            }
        }
        let input = self.input.read(cx);
        let selection = input.selected_range();
        if let Some(mark) = &self.marked {
            for s in sites.iter().filter(|s| {
                s.kind != Kind::Embedding && mark.start < s.range.end && s.range.start < mark.end
            }) {
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(s.left))
                        .top(relative(s.top))
                        .w(relative(s.right - s.left))
                        .h(relative(s.bottom - s.top))
                        .border_b_1()
                        .border_color(rgb(0x126759)),
                );
            }
        }
        if !selection.is_empty() {
            for s in sites.iter().filter(|s| {
                s.kind != Kind::Embedding
                    && selection.start < s.range.end
                    && s.range.start < selection.end
            }) {
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(s.left))
                        .top(relative(s.top))
                        .w(relative(s.right - s.left))
                        .h(relative(s.bottom - s.top))
                        .bg(rgba(0x2977ef68)),
                );
            }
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
                    .bg(rgb(0x1463d0)),
            );
        }
        sheet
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
