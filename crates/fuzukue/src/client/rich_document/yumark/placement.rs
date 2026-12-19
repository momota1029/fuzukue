//! The mouse controls a provisional layout, never the manuscript. Only a
//! successful layout for the released point may produce an editor operation.
mod target;
use super::*;
use gpui_kit::{canvas, MouseDownEvent, MouseMoveEvent, MouseUpEvent, RenderImage};
use std::{cell::Cell, sync::Arc};
pub(crate) use target::Source;

type Position = (u32, u32);
type Image = Arc<RenderImage>;
type Layout = Result<Image, String>;
type Sheet = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(super) struct Motion {
    target: target::Target,
    down: Point<Pixels>,
    grab: (f32, f32),
    moving: bool,
    released: bool,
    point: Position,
    sent: Option<Position>,
    layout: Option<(Position, Layout)>,
}

#[derive(Clone, Copy)]
pub(super) struct Ticket {
    request: Request,
    generation: u64,
    panel: usize,
    point: Position,
}

fn fraction(pos: Point<Pixels>, sheet: Bounds<Pixels>) -> (f32, f32) {
    (
        (pos.x - sheet.left()) / sheet.size.width,
        (pos.y - sheet.top()) / sheet.size.height,
    )
}

fn axis(start: u32, delta: f32, page: f32, size: u32) -> u32 {
    ((start as f32 + delta * page).round() as u32).min((page as u32).saturating_sub(size))
}

impl Motion {
    pub(super) fn image(&self) -> Option<&Image> {
        if self.point == self.target.origin {
            return None;
        }
        self.layout.as_ref()?.1.as_ref().ok()
    }
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shown(&self) -> Option<Position> {
        let (xy, result) = self.layout.as_ref()?;
        (*xy == self.point && result.is_ok()).then_some(*xy)
    }
    pub(super) fn dispose(self, window: &mut Window, cx: &mut App) {
        if let Some((_, Ok(image))) = self.layout {
            cx.drop_image(image, Some(window));
        }
    }
    pub(super) fn coordinates(&self) -> Option<String> {
        self.moving
            .then(|| format!("x = {}   y = {} pt", self.point.0, self.point.1))
    }
    pub(super) fn outline(&self, page: &Page) -> Option<impl IntoElement> {
        if !self.moving {
            return None;
        }
        let (x, y) = self.point;
        let rejected = matches!(self.layout, Some((xy, Err(_))) if xy == self.point);
        let color = rgb(if rejected { 0xb42318 } else { 0x1463d0 });
        let (width, height) = self.target.size;
        Some(
            div()
                .absolute()
                .cursor_move()
                .left(relative(x as f32 / page.width_pt))
                .top(relative(y as f32 / page.height_pt))
                .w(relative(width as f32 / page.width_pt))
                .h(relative(height as f32 / page.height_pt))
                .border_1()
                .border_color(color),
        )
    }
}

impl Preview {
    pub(super) fn take_placement(&mut self) -> Option<Ticket> {
        let drag = self.drag.as_mut()?;
        if !drag.moving
            || drag.point == drag.target.origin
            || drag.sent == Some(drag.point)
            || drag.layout.as_ref().is_some_and(|(p, _)| *p == drag.point)
        {
            return None;
        }
        drag.sent = Some(drag.point);
        Some(Ticket {
            request: self.requested,
            generation: self.draft.generation,
            panel: drag.target.panel,
            point: drag.point,
        })
    }
}

impl Ticket {
    pub(super) async fn render(
        self,
        engine: &mut Engine,
        locale: Locale,
    ) -> anyhow::Result<Layout> {
        engine
            .place(
                self.request.revision,
                self.request.page,
                self.panel,
                self.point,
                locale,
            )
            .await
    }
    pub(super) fn present(
        self,
        viewer: &mut Viewer,
        result: Layout,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        let Some(preview) = viewer.yumark_mut() else {
            return;
        };
        if preview.requested != self.request || preview.draft.generation != self.generation {
            return;
        }
        let Some(drag) = &mut preview.drag else {
            return;
        };
        drag.sent = None;
        // While the mouse moves continuously, show successive completed
        // layouts under the live outline. Only the final point can commit.
        if self.point != drag.point
            && (drag.released
                || result.is_err()
                || drag.layout.as_ref().is_some_and(|(p, _)| *p == drag.point))
        {
            return;
        }
        if let Some((_, Ok(image))) = drag.layout.replace((self.point, result)) {
            cx.drop_image(image, Some(window));
        }
        if drag.released {
            viewer.accept_placement(window, cx)
        }
        cx.notify();
    }
}

impl Viewer {
    pub(super) fn press_paper(
        &mut self,
        frame: (Request, u64),
        event: &MouseDownEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (x, y) = fraction(event.position, bounds);
        let Some(ws) = self.workspace.as_mut() else {
            return;
        };
        let Some(input) = ws.source_input().cloned() else {
            return;
        };
        let Some(preview) = ws.yumark.as_mut() else {
            return;
        };
        if (preview.requested, preview.draft.generation) != frame || preview.drag.is_some() {
            return;
        }
        let mut command = None;
        if preview.ready() && preview.reveal.is_none() && !event.modifiers.shift {
            let page = preview.page.as_ref().unwrap();
            if input.read(cx).text() != page.source.as_ref() {
                return;
            }
            match target::hit(page, x, y) {
                Some(target::Hit::Open(range)) => command = Some(range),
                Some(target::Hit::Move(target)) if input.read(cx).is_editable() => {
                    preview.draft.clear();
                    preview.drag = Some(Motion {
                        point: target.origin,
                        target,
                        down: event.position,
                        grab: (x, y),
                        moving: false,
                        released: false,
                        sent: None,
                        layout: None,
                    });
                    input.update(cx, |state, cx| state.focus(window, cx));
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        self.click_paper(frame, (x, y), event.modifiers.shift, command, window, cx);
    }

    fn track_placement(
        &mut self,
        sheet: &Sheet,
        pos: Point<Pixels>,
        held: bool,
        up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.yumark_mut() else {
            return;
        };
        let Some(drag) = preview.drag.as_mut() else {
            return;
        };
        if drag.released {
            return;
        }
        cx.stop_propagation();
        cx.notify();
        if !held || window.has_marked_text(cx) || sheet.get().is_none() {
            preview.drag.take().unwrap().dispose(window, cx);
            return;
        }
        let dx = pos.x - drag.down.x;
        let dy = pos.y - drag.down.y;
        drag.moving |= dx.abs() >= px(3.) || dy.abs() >= px(3.);
        if !drag.moving {
            if up {
                // Ordinary clicks still reach text and nested commands.
                let point = drag.grab;
                let frame = (preview.requested, preview.draft.generation);
                preview.drag = None;
                self.click_paper(frame, point, false, None, window, cx);
            }
            return;
        }
        let (x, y) = fraction(pos, sheet.get().unwrap());
        let page = preview.page.as_ref().unwrap();
        let target = &drag.target;
        drag.point = (
            axis(
                target.origin.0,
                x - drag.grab.0,
                page.width_pt,
                target.size.0,
            ),
            axis(
                target.origin.1,
                y - drag.grab.1,
                page.height_pt,
                target.size.1,
            ),
        );
        drag.released = up;
        if drag.point == target.origin {
            if up {
                preview.drag.take().unwrap().dispose(window, cx);
            }
        } else if drag.layout.as_ref().is_some_and(|(p, _)| *p == drag.point) {
            if up {
                self.accept_placement(window, cx)
            }
        } else {
            let _ = preview.wake.try_send(());
        }
    }

    fn accept_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.as_mut() else {
            return;
        };
        let Some(input) = ws.source_input().cloned() else {
            return;
        };
        let Some(preview) = ws.yumark.as_mut() else {
            return;
        };
        let Some(mut drag) = preview.drag.take() else {
            return;
        };
        let page = preview.page.as_mut().unwrap();
        if !drag.released
            || !drag.layout.as_ref().is_some_and(|(p, _)| *p == drag.point)
            || window.has_marked_text(cx)
            || !input.read(cx).is_editable()
            || input.read(cx).text() != page.source.as_ref()
        {
            drag.dispose(window, cx);
            return;
        }
        let Some((range, text)) = drag.target.edit(&page.source, drag.point) else {
            drag.dispose(window, cx);
            return;
        };
        let Some((_, result)) = drag.layout.take() else {
            return;
        };
        let image = match result {
            Ok(image) => image,
            Err(reason) => {
                preview.message = Some(reason);
                return;
            }
        };
        // Retain the accepted pixels during the canonical rebuild. A normal
        // Change event invalidates all hit testing until its source map arrives.
        preview.selected = None;
        let old = std::mem::replace(&mut page.image, image);
        cx.drop_image(old, Some(window));
        input.update(cx, |state, cx| {
            state.replace_range_atomically(range, &text, window, cx)
        });
    }
}

// Capture the release even when the pointer has left the paper.
pub(super) fn capture(sheet: Sheet, cx: &Context<Viewer>) -> impl IntoElement {
    let view = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let moving = view.clone();
            let bounds = sheet.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    let _ = moving.update(cx, |viewer, cx| {
                        viewer.track_placement(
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
                    let _ = view.update(cx, |viewer, cx| {
                        viewer.track_placement(&sheet, event.position, true, true, window, cx)
                    });
                }
            });
        },
    )
    .absolute()
    .size(px(0.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_independent_delta_and_frame_clipping() {
        assert_eq!(axis(420, -0.083333, 720., 240), 360);
        assert_eq!(axis(420, 0.4, 720., 240), 480);
        assert_eq!(axis(90, -0.5, 405., 180), 0);
        assert_eq!(axis(90, 20. / 405., 405., 180), 110);
    }
}
