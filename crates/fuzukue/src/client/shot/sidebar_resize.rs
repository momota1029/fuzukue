use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use fuzukue_server_protocol::{EditorTab, EditorTabTarget};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Global, ListAlignment, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta,
    ScrollEvent, Size, TouchEvent, TouchId, TouchPhase, Window, base::TextSelection, point, px,
    size,
};

use super::{Runner, click_at};
use crate::{
    right_area::RightArea,
    sidebar::Sidebar,
    sizes::TOUCH_TARGET,
    tabs::Tab,
    transcript::{Line, Role, Transcript},
};

const LINK: &str = "https://example.invalid/sidebar-resize";

#[derive(Clone, Copy, Debug)]
enum GripSide {
    Sidebar,
    Content,
}

impl GripSide {
    fn start(self, grip: Bounds<Pixels>) -> Point<Pixels> {
        let x = match self {
            Self::Sidebar => grip.left() + px(2.),
            Self::Content => grip.right() - px(2.),
        };
        point(x, grip.top() + TOUCH_TARGET / 2.)
    }
}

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
        self.hover_inactive_sidebar_tab(cx)?;
        self.capture(cx, "sidebar-resize-normal.png")?;
        self.drag_sidebar(cx, GripSide::Sidebar, px(62.), original_width + px(62.))?;
        self.drag_sidebar(cx, GripSide::Content, px(330.), px(480.))?;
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
        self.drag_sidebar(cx, GripSide::Sidebar, -capped, px(180.))?;
        self.drag_sidebar_by_touch(cx, GripSide::Content, px(24.))?;
        self.drag_sidebar_by_touch(cx, GripSide::Sidebar, original_width - px(204.))?;
        self.check_sidebar_edges(cx)?;
        self.hover_inactive_sidebar_tab(cx)?;
        self.capture(cx, "sidebar-resize-narrow.png")?;
        self.check_sidebar_scrollbar(cx)?;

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
            let boundary = history.left();
            ensure!(
                tabs.right() == boundary
                    && tabs.size.width == self.view.read(cx).sidebar.width(window)
            );
            ensure!(
                boundary - grip.left() == TOUCH_TARGET / 2.
                    && grip.right() - boundary == TOUCH_TARGET / 2.
            );
            ensure!(line.size.width == px(1.) && line.right() == boundary);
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
            let row = bounds(window, &format!("tab-row-{index}"))?;
            ensure!(row.right() == boundary);
            let tab = bounds(window, &format!("tab-{index}"))?;
            let menu = bounds(window, &format!("tab-menu-{index}"))?;
            let close = bounds(window, &format!("close-tab-{index}"))?;
            for control in [tab, menu, close] {
                ensure!(control.size.width >= TOUCH_TARGET && control.size.height >= TOUCH_TARGET);
                ensure!(control.right() <= grip.left());
            }
            ensure!(close.right() == grip.left());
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
                    bounds(window, "sidebar-divider")?.right() <= start.x
                        && start.x < history.left() + TOUCH_TARGET,
                    "Reply must exercise the content edge next to the grip"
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

    fn hover_inactive_sidebar_tab(&self, cx: &mut AsyncApp) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let index = (0..view.tabs.len())
                .find(|index| Some(*index) != view.active_tab)
                .context("Expected an inactive tab alongside the active chat tab")?;
            let row = bounds(window, &format!("tab-row-{index}"))?;
            let divider = bounds(window, "sidebar-divider-line")?;
            ensure!(row.right() == divider.right());
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(row.right() - px(4.), row.center().y),
                    ..Default::default()
                }),
                cx,
            );
            Ok(())
        })?
    }

    fn check_sidebar_scrollbar(&self, cx: &mut AsyncApp) -> Result<()> {
        let tab_count = self.update(cx, |view, _, cx| {
            let tab_count = view.tabs.len();
            view.tabs.extend((0..24).map(|index| Tab {
                opening: EditorTab {
                    target: EditorTabTarget::Conversation {
                        thread_id: format!("scroll-fixture-{index}"),
                    },
                    generation: 1,
                },
                pinned: false,
                viewer: None,
                activity: Default::default(),
                last_activity: None,
                document: None,
                memo: None,
                error: None,
            }));
            cx.notify();
            tab_count
        })?;
        let result = cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let row_id = format!("tab-row-{}", tab_count + 5);
            let row = bounds(window, &row_id)?;
            let wheel = |window: &mut Window, cx: &mut App, dy| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: GripSide::Sidebar.start(grip),
                        delta: ScrollDelta::Pixels(point(px(0.), dy)),
                        ..Default::default()
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
            };
            wheel(window, cx, px(-72.));
            ensure!(
                bounds(window, &row_id)?.top() < row.top(),
                "Grip blocked the sidebar wheel"
            );
            wheel(window, cx, px(72.));
            let start = point(grip.center().x - px(6.), grip.top() + px(24.));
            mouse_drag(
                window,
                cx,
                start,
                start + point(px(0.), px(80.)),
                |window, _| {
                    ensure!(
                        bounds(window, &row_id)?.top() < row.top(),
                        "Grip blocked the sidebar scrollbar"
                    );
                    ensure!(bounds(window, "sidebar-divider")? == grip);
                    Ok(())
                },
            )
        });
        self.update(cx, |view, _, cx| {
            view.tabs.truncate(tab_count);
            cx.notify();
        })?;
        result?
    }

    fn drag_sidebar(
        &self,
        cx: &mut AsyncApp,
        side: GripSide,
        dx: Pixels,
        expected: Pixels,
    ) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let start = side.start(grip);
            let end = start + point(dx, px(0.));
            mouse_drag(window, cx, start, end, |window, cx| {
                let actual = self.view.read(cx).sidebar.width(window);
                ensure!(
                    actual == expected,
                    "Sidebar reached {actual:?} instead of {expected:?} during the mouse drag from {side:?}"
                );
                Ok(())
            })?;
            ensure!(self.view.read(cx).sidebar.width(window) == expected);
            Ok(())
        })?
    }

    fn drag_sidebar_by_touch(&self, cx: &mut AsyncApp, side: GripSide, dx: Pixels) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let grip = bounds(window, "sidebar-divider")?;
            let start = side.start(grip);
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

pub(super) fn mouse_drag(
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
