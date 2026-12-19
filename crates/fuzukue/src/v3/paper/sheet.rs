//! The editor remains the only IME client, text store and undo history.
use super::{
    engine::Page,
    ink,
    mapping::{hit, Kind, Site},
    placement::{self, Drag, Placement},
    reflow,
};
use gpui_kit::{
    base::ElementExt as _,
    canvas,
    component::input::{EditorState, InputEvent},
    div, img,
    prelude::*,
    px, relative, rgb, rgba, App, Bounds, Context, Entity, EventEmitter, ExternalPaths,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    RenderImage, Subscription, Window,
};
use std::{cell::Cell, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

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
}

pub struct Paper {
    input: Entity<EditorState>,
    page: Option<Page>,
    generation: u64,
    local: Option<reflow::Projection>,
    drag: Option<Drag>,
    cancel_keys: Option<Subscription>,
    // At a line break, the same byte can denote either visual edge.
    clicked: Option<(usize, usize)>,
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
    pub fn new(input: Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.clicked = None;
                if this
                    .drag
                    .as_ref()
                    .and_then(|d| d.committed.as_deref())
                    .is_some_and(|s| input.read(cx).text() == s)
                {
                    cx.notify();
                    return;
                }
                this.discard_drag(None, cx);
                let state = input.read(cx);
                this.local = this.page.as_ref().and_then(|p| {
                    reflow::project(p, state.text().to_string(), state.cursor(), None)
                });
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
            input,
            page: None,
            generation: 0,
            local: None,
            drag: None,
            cancel_keys: None,
            clicked: None,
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

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.local = None;
        self.discard_drag(Some(window), cx);
        self.clicked = None;
        if let Some(old) = self.page.take() {
            cx.drop_image(old.image, Some(window));
        }
        cx.notify();
    }

    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.clear(window, cx);
        self.page = Some(page);
    }

    fn sites(&self, cx: &App) -> Option<&[Site]> {
        let page = self.page.as_ref()?;
        let (text, sites) = self
            .local
            .as_ref()
            .map(|l| (l.source.as_str(), l.sites.as_slice()))
            .unwrap_or((&page.source, &page.sites));
        (self.input.read(cx).text() == text).then_some(sites)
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
            cx.emit(Action::OpenSource);
        }
        cx.notify();
    }

    fn click(
        &mut self,
        (x, y): (f32, f32),
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sites) = self.sites(cx) else { return };
        let Some(site) = hit(sites, x, y) else { return };
        if site.kind == Kind::Embedding && !extend {
            return self.select(site.range.clone(), false, true, window, cx);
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
        let point = fraction(event.position, bounds);
        if !event.modifiers.shift && self.local.is_none() {
            if let Some(page) = self.page.as_ref() {
                match placement::press(page, event.position, point) {
                    Some(placement::Hit::Open(command)) => {
                        return self.select(command, false, true, window, cx)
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
        self.click(point, event.modifiers.shift, window, cx);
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
            self.click(point, false, window, cx);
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
        let mut sheet = div().id("yumark-sheet").relative().flex_none().w_full();
        let Some(page) = &self.page else { return sheet };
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
                sheet = sheet.child(capture(area, cx));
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
        let input = self.input.read(cx);
        let selection = input.selected_range();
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
        let head = input.cursor();
        if let Some(s) = caret(sites, head, self.clicked) {
            let x = if head == s.range.start {
                s.left
            } else {
                s.right
            };
            sheet = sheet.child(
                div()
                    .id("yumark-caret")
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
