use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{
    base::TextSelection, point, px, size, App, AppContext as _, AsyncApp, Bounds, Global,
    ListAlignment, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, Size, TouchEvent, TouchId, TouchPhase, Window,
};

use super::{click_at, Runner};
use crate::{
    right_area::RightArea,
    sidebar::Sidebar,
    sizes::TOUCH_TARGET,
    transcript::{Line, Role, Transcript},
};

const LINK: &str = "https://example.invalid/sidebar-resize";

#[derive(Clone, Default)]
pub(crate) struct SidebarResizeLinks(Arc<Mutex<Vec<String>>>);

impl Global for SidebarResizeLinks {}

impl SidebarResizeLinks {
    pub(crate) fn record(&self, url: &str) {
        self.0.lock().unwrap().push(url.to_owned());
    }
}

impl Runner {
    pub(super) async fn verify_sidebar_resize(&self, cx: &mut AsyncApp) -> Result<()> {
        let (previous, scroll, wide, original_width) = self.update(cx, |view, window, cx| {
            cx.set_global(SidebarResizeLinks::default());
            let mut transcript = Transcript::default();
            for text in [
                "Select this reply.".to_owned(),
                format!("[Open notes]({LINK})"),
            ] {
                transcript.lines.push(Line {
                    cursor: transcript.lines.len() as u64 + 1,
                    role: Role::Reply,
                    text,
                    result_id: None,
                    attachments: Vec::new(),
                });
            }
            let list = ListState::new(transcript.lines.len(), ListAlignment::Top, px(160.));
            let previous = view.transcript.replace(transcript);
            let scroll = std::mem::replace(&mut view.scroll, list);
            cx.notify();
            (
                previous,
                scroll,
                window.viewport_size(),
                view.sidebar.width(window),
            )
        })?;

        self.check_sidebar_edges(cx)?;
        self.capture(cx, "sidebar-resize-normal.png")?;
        self.drag_sidebar(cx, px(62.), original_width + px(62.))?;
        self.drag_sidebar(cx, px(330.), px(480.))?;
        ensure!(self.update(cx, |_, window, _| Sidebar::load().width(window))? == px(480.));

        self.resize_sidebar_window(cx, size(px(560.), wide.height), true)
            .await?;
        self.assert_visible(cx, "sidebar-divider", false)?;
        self.key(cx, "ctrl-b")?;
        let capped = self.update(cx, |view, window, _| {
            let width = view.sidebar.width(window);
            ensure!(
                width == window.viewport_size().width - px(160.),
                "Sidebar must leave 160 px for chat"
            );
            Ok::<_, anyhow::Error>(width)
        })??;
        self.drag_sidebar(cx, -capped, px(180.))?;
        self.drag_sidebar_by_touch(cx, original_width - px(180.))?;
        self.check_sidebar_edges(cx)?;
        self.capture(cx, "sidebar-resize-narrow.png")?;

        self.key(cx, "ctrl-b")?;
        self.assert_visible(cx, "sidebar-divider", false)?;
        ensure!(!Sidebar::load().visible(), "Manual collapse must persist");
        self.resize_sidebar_window(cx, wide, false).await?;
        self.assert_visible(cx, "sidebar-divider", false)?;
        self.key(cx, "ctrl-b")?;
        self.assert_visible(cx, "sidebar-divider", true)?;
        ensure!(
            self.update(cx, |view, window, _| {
                view.sidebar.width(window) == original_width
                    && Sidebar::load().width(window) == original_width
            })?,
            "Sidebar width must survive collapse and reload"
        );

        self.update(cx, |view, _, cx| {
            view.select_right_area(Some(RightArea::Progress), cx);
            cx.notify();
        })?;
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let left = bounds(window, "sidebar-divider")?;
            let right = bounds(window, "right-pane-divider")?.center();
            let delta = point(px(-28.), px(0.));
            mouse_drag(window, cx, right, right + delta, |_, _| Ok(()))?;
            let moved = bounds(window, "right-pane-divider")?.center();
            ensure!(moved == right + delta && bounds(window, "sidebar-divider")? == left);
            mouse_drag(window, cx, moved, right, |_, _| Ok(()))?;
            ensure!(bounds(window, "right-pane-divider")?.center() == right);
            Ok(())
        })??;
        self.update(cx, |view, _, cx| {
            view.select_right_area(None, cx);
            view.transcript = previous;
            view.scroll = scroll;
            cx.remove_global::<SidebarResizeLinks>();
            cx.notify();
        })?;
        Ok(())
    }

    fn check_sidebar_edges(&self, cx: &mut AsyncApp) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let line = bounds(window, "sidebar-divider-line")?;
            let history = bounds(window, "history")?;
            let tabs = bounds(window, "open-tabs")?;
            ensure!(grip.size.width == TOUCH_TARGET && grip.size.height >= TOUCH_TARGET);
            ensure!(tabs.right() == grip.left() && grip.right() == history.left());
            ensure!(line.size.width == px(1.) && line.right() == history.left());
            ensure!(
                line.top() == history.top()
                    && grip.top() == line.top()
                    && grip.bottom() == line.bottom()
            );

            let index = self
                .view
                .read(cx)
                .active_tab
                .context("Expected an active chat tab")?;
            let menu = bounds(window, &format!("tab-menu-{index}"))?;
            let close = bounds(window, &format!("close-tab-{index}"))?;
            for control in [menu, close] {
                ensure!(control.size.width >= TOUCH_TARGET && control.right() <= grip.left());
            }
            click_at(window, cx, point(menu.right() - px(2.), menu.center().y));
            Ok(())
        })??;
        self.assert_visible(cx, "tab-menu-rename", true)?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "tab-menu-rename", false)?;
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            let history = bounds(window, "history")?;
            let edge = |window: &Window, id| -> Result<Point<Pixels>> {
                let reply = bounds(window, id)?;
                let start = point(reply.left() + px(3.), reply.center().y);
                ensure!(
                    start.x < history.left() + TOUCH_TARGET,
                    "Reply must exercise the former overlap"
                );
                Ok(start)
            };
            click_at(window, cx, edge(window, "conversation-reply-1")?);
            let urls = &cx.global::<SidebarResizeLinks>().0;
            ensure!(
                std::mem::take(&mut *urls.lock().unwrap()) == [LINK],
                "Chat edge link missed its click"
            );
            let start = edge(window, "conversation-reply-0")?;
            let end = start + point(px(130.), px(0.));
            mouse_drag(window, cx, start, end, |_, _| Ok(()))?;
            let selected = TextSelection::selected_text(window, cx);
            ensure!(
                selected.trim_end_matches('\n') == "Select this reply.",
                "Unexpected chat edge selection {selected:?}"
            );
            ensure!(
                bounds(window, "history")? == history,
                "Chat selection moved the divider"
            );
            Ok(())
        })?
    }

    fn drag_sidebar(&self, cx: &mut AsyncApp, dx: Pixels, expected: Pixels) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let start = point(grip.right() - px(2.), grip.center().y);
            let end = start + point(dx, px(0.));
            mouse_drag(window, cx, start, end, |window, cx| {
                ensure!(
                    self.view.read(cx).sidebar.width(window) == expected,
                    "Sidebar did not reach {expected:?} during the mouse drag"
                );
                Ok(())
            })?;
            ensure!(self.view.read(cx).sidebar.width(window) == expected);
            Ok(())
        })?
    }

    fn drag_sidebar_by_touch(&self, cx: &mut AsyncApp, dx: Pixels) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let start = point(grip.left() + px(2.), grip.center().y);
            let end = start + point(dx, px(0.));
            for (phase, position) in [
                (TouchPhase::Started, start),
                (TouchPhase::Moved, end),
                (TouchPhase::Ended, end),
            ] {
                window.dispatch_event(
                    PlatformInput::Touch(TouchEvent {
                        id: TouchId(1),
                        phase,
                        position,
                        predicted_position: None,
                        force: None,
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
                if phase != TouchPhase::Started {
                    ensure!(
                        bounds(window, "sidebar-divider")?.right() == grip.right() + dx,
                        "Sidebar did not follow the touch at {phase:?}"
                    );
                }
            }
            Ok(())
        })?
    }

    async fn resize_sidebar_window(
        &self,
        cx: &mut AsyncApp,
        size: Size<Pixels>,
        narrow: bool,
    ) -> Result<()> {
        self.update(cx, |_, window, _| window.resize(size))?;
        let start = Instant::now();
        while self.update(cx, |_, window, _| window.viewport_size().width < px(700.))? != narrow {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "Timed out resizing sidebar fixture window"
            );
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}

fn bounds(window: &Window, id: &str) -> Result<Bounds<Pixels>> {
    window
        .shot_element_bounds(id)
        .with_context(|| format!("Missing {id}"))
}

fn mouse_drag(
    window: &mut Window,
    cx: &mut App,
    start: Point<Pixels>,
    end: Point<Pixels>,
    moved: impl FnOnce(&Window, &App) -> Result<()>,
) -> Result<()> {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position: start,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: end,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    moved(window, cx)?;
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position: end,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    Ok(())
}
