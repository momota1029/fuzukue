use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use anyhow::{bail, ensure, Context as _, Result};
use gpui_kit::{
    point, px, size, AnyWindowHandle, AppContext as _, AsyncApp, Entity, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent,
    WindowingModes,
};

use super::{attr, Pane, Viewer};
use crate::{
    shot::{capture, click, click_at},
    window_options,
};

pub(crate) fn run(path: PathBuf, output: PathBuf) -> Result<()> {
    let viewer = Viewer::open(path)?;
    let result = Rc::new(RefCell::new(None));
    let completed = result.clone();
    gpui_kit::platform::linux(WindowingModes::X11)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            let (handle, view) = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("fuzukue-client · Document");
                cx.new(|_| viewer)
            })
            .expect("open rich document capture window");
            cx.spawn(async move |cx| {
                let runner = Runner {
                    handle: handle.into(),
                    view,
                    output,
                };
                *completed.borrow_mut() = Some(runner.verify(cx).await);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    let outcome = result
        .borrow_mut()
        .take()
        .context("Capture closed before verification finished")?;
    outcome
}

struct Runner {
    handle: AnyWindowHandle,
    view: Entity<Viewer>,
    output: PathBuf,
}

impl Runner {
    async fn verify(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "focus paragraph", |view| !view.focus.is_empty())
            .await?;
        capture(cx, self.handle, &self.output.join("rich-document-wide.png"))?;
        let path = self.read(cx, |view| view.path.clone())?;
        let before_switch = std::fs::read_to_string(&path)?;
        click(cx, self.handle, "tab-excerpt-tab")?;
        self.wait(cx, "wide tab switch", |view| {
            view.tabs.get("evidence-tabs").map(String::as_str) == Some("excerpt-tab")
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-tabs-wide.png"))?;
        ensure!(
            std::fs::read_to_string(&path)? == before_switch,
            "Switching a tab changed the file"
        );
        click(cx, self.handle, "edit-ref-binding")?;
        self.wait(cx, "tab block editor", |view| view.edit.is_some())
            .await?;
        cx.update_window(self.handle, |_, window, cx| {
            let edit = self.view.read(cx).edit.as_ref().unwrap();
            let value = edit.expected.replace("実験記録の抜粋", "実験記録の要約");
            edit.input
                .clone()
                .update(cx, |input, cx| input.set_value(value, window, cx));
        })?;
        click(cx, self.handle, "save-rich-block")?;
        self.wait(cx, "tab block saved", |view| {
            view.edit.is_none()
                && view.notice.as_deref() == Some("Saved #ref-binding")
                && view.tabs.get("evidence-tabs").map(String::as_str) == Some("excerpt-tab")
        })
        .await?;
        ensure!(
            std::fs::read_to_string(&path)?
                == before_switch.replacen("実験記録の抜粋", "実験記録の要約", 1)
        );
        click(cx, self.handle, "tab-conditions-tab")?;
        self.wait(cx, "wide first tab", |view| {
            view.tabs.get("evidence-tabs").map(String::as_str) == Some("conditions-tab")
        })
        .await?;
        click(cx, self.handle, "materials-toggle")?;
        self.wait(cx, "collapsed materials", |view| view.collapsed)
            .await?;
        self.scroll_body(cx, -400.)?;
        self.wait(cx, "sticky figure beyond the focus", |view| {
            view.focus.is_empty()
                && bounds(view, "mechanism-a")
                    .is_some_and(|(_, diagram)| diagram.top() >= view.body.bounds().top())
        })
        .await?;
        self.verify_sticky_frames(cx)?;
        self.verify_sticky_transitions(cx)?;
        self.scroll_body(cx, -400.)?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-sticky.png"),
        )?;

        let previous_y = self.read(cx, |view| view.body.offset().y)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let mechanism = view.document.by_id("mechanism-a").unwrap().range.start;
            let middle = view.geometry.borrow().diagrams[&mechanism].center();
            click_at(window, cx, middle);
        })?;
        self.wait(cx, "edge source", |view| {
            view.tabs.get("evidence-tabs").map(String::as_str) == Some("excerpt-tab")
                && target_visible(view, Pane::Materials)
                && !view.collapsed
                && view.materials.offset().y < px(0.)
                && view.notice.is_none()
        })
        .await?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-source.png"),
        )?;

        let key = self.read(cx, |view| {
            view.document.by_id("ref-binding").unwrap().range.start
        })?;
        click(cx, self.handle, &format!("origin-{key}"))?;
        self.wait(cx, "original lines", |view| {
            matches!(&view.origin, Some(super::Origin::Text { text, .. }) if
            text.lines().count() == 2 && text.contains("直接結合"))
        })
        .await?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-original.png"),
        )?;
        click(cx, self.handle, "close-original")?;
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "return to the edge", |view| {
            view.selected.is_none()
                && view.body.offset().y == previous_y
                && view.tabs.get("evidence-tabs").map(String::as_str) == Some("conditions-tab")
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-tabs-return-wide.png"))?;

        click(cx, self.handle, "materials-swap")?;
        self.wait(cx, "swapped panes", |view| {
            view.swapped && view.materials.bounds().left() < view.body.bounds().left()
        })
        .await?;
        self.scroll_body(cx, -400.)?;
        self.verify_sticky_frames(cx)?;
        self.verify_sticky_transitions(cx)?;
        self.scroll_body(cx, -400.)?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-swapped.png"),
        )?;

        self.scroll_body(cx, 0.)?;
        self.wait(cx, "diagram at its initial position", |view| {
            !view.focus.is_empty()
        })
        .await?;
        self.drag(cx, "node-drug-a")?;
        self.wait(cx, "persisted node", |view| {
            view.notice.as_deref() == Some("Saved position for #drug-a")
        })
        .await?;
        let path = self.read(cx, |view| view.path.clone())?;
        let reloaded = Viewer::open(path)?;
        ensure!(
            reloaded
                .document
                .by_id("drug-a")
                .and_then(|node| attr(node, "y"))
                != Some("0.5000")
        );
        ensure!(reloaded
            .document
            .by_id("drug-a")
            .and_then(|node| attr(node, "y"))
            .is_some());
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-moved-node.png"),
        )?;

        click(cx, self.handle, "tab-excerpt-tab")?;
        cx.update_window(self.handle, |_, window, _| {
            window.resize(size(px(525.), px(690.)))
        })?;
        self.wait(cx, "single column in source order", |view| {
            bounds(view, "intro")
                .zip(bounds(view, "mechanism-a"))
                .zip(bounds(view, "ref-binding"))
                .is_some_and(
                    |(((first_pane, first), (diagram_pane, diagram)), (source_pane, source))| {
                        first_pane == Pane::Body
                            && diagram_pane == Pane::Body
                            && source_pane == Pane::Body
                            && first.top() < diagram.top()
                            && diagram.top() < source.top()
                    },
                )
        })
        .await?;
        let diagram_y = self.read(cx, |view| {
            let (_, diagram) = bounds(view, "mechanism-a").unwrap();
            f32::from(view.body.offset().y + view.body.bounds().center().y - diagram.center().y)
        })?;
        self.scroll_body(cx, diagram_y)?;
        self.wait(cx, "figure in the narrow document flow", |view| {
            bounds(view, "mechanism-a").is_some_and(|(_, diagram)| {
                diagram.top() >= view.body.bounds().top()
                    && diagram.bottom() <= view.body.bounds().bottom()
            })
        })
        .await?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-narrow.png"),
        )?;
        let tabs_y = self.read(cx, |view| {
            let (_, tabs) = bounds(view, "evidence-tabs").unwrap();
            f32::from(view.body.offset().y + view.body.bounds().top() + px(20.) - tabs.top())
        })?;
        self.scroll_body(cx, tabs_y)?;
        self.wait(cx, "narrow tabs visible", |view| {
            bounds(view, "evidence-tabs").is_some_and(|(_, tabs)| {
                tabs.top() >= view.body.bounds().top() && tabs.top() < view.body.bounds().bottom()
            })
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-tabs-narrow.png"))?;
        click(cx, self.handle, "tab-conditions-tab")?;
        self.scroll_body(cx, 0.)?;
        self.wait(
            cx,
            "back at start before following the inline link",
            |view| view.body.offset().y == px(0.),
        )
        .await?;

        let previous_y = self.read(cx, |view| view.body.offset().y)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let link = view.document.by_id("binding-source-link").unwrap();
            let text = view.geometry.borrow().blocks[&link.content_range.start].1;
            click_at(window, cx, text.origin + point(px(28.), px(9.)));
        })?;
        self.wait(cx, "inline link scrolls to the material", |view| {
            view.tabs.get("evidence-tabs").map(String::as_str) == Some("excerpt-tab")
                && target_visible(view, Pane::Body)
                && view.body.offset().y < previous_y
                && view.notice.is_none()
        })
        .await?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-document-narrow-source.png"),
        )?;
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "return to the inline link", |view| {
            view.selected.is_none()
                && view.body.offset().y == previous_y
                && view.tabs.get("evidence-tabs").map(String::as_str) == Some("conditions-tab")
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-tabs-return-narrow.png"))?;
        self.verify_edit(cx).await
    }

    async fn verify_edit(&self, cx: &mut AsyncApp) -> Result<()> {
        let path = self.read(cx, |view| view.path.clone())?;
        let opening = std::fs::read_to_string(&path)?;
        let replacement = "結合についての仮説";
        self.enter_edit(cx, "結合の仮説", replacement).await?;
        click(cx, self.handle, "save-rich-block")?;
        self.wait(cx, "saved block", |view| {
            view.edit.is_none() && view.notice.as_deref() == Some("Saved #intro")
        })
        .await?;
        let saved = std::fs::read_to_string(&path)?;
        ensure!(
            saved == opening.replacen("結合の仮説", replacement, 1),
            "Saving #intro changed other source"
        );

        self.enter_edit(cx, replacement, "別の見出し").await?;
        let external = saved.replacen(replacement, "同時に変更した見出し", 1);
        std::fs::write(&path, &external)?;
        click(cx, self.handle, "save-rich-block")?;
        self.wait(cx, "concurrent edit diff", |view| {
            view.edit
                .as_ref()
                .and_then(|edit| edit.conflict.as_deref())
                .is_some_and(|diff| diff.contains("+### 同時に変更した見出し"))
        })
        .await?;
        ensure!(
            std::fs::read_to_string(&path)? == external,
            "An external edit was overwritten"
        );
        Ok(())
    }

    async fn enter_edit(&self, cx: &mut AsyncApp, before: &str, after: &str) -> Result<()> {
        click(cx, self.handle, "edit-intro")?;
        self.wait(cx, "intro editor", |view| view.edit.is_some())
            .await?;
        cx.update_window(self.handle, |_, window, cx| {
            let edit = self.view.read(cx).edit.as_ref().unwrap();
            let value = edit.expected.replacen(before, after, 1);
            edit.input
                .clone()
                .update(cx, |input, cx| input.set_value(value, window, cx));
        })
    }

    fn read<T>(&self, cx: &mut AsyncApp, read: impl FnOnce(&Viewer) -> T) -> Result<T> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            read(self.view.read(cx))
        })
    }

    async fn wait(
        &self,
        cx: &mut AsyncApp,
        description: &str,
        ready: impl Fn(&Viewer) -> bool,
    ) -> Result<()> {
        for _ in 0..80 {
            if self.read(cx, &ready)? {
                return Ok(());
            }
            smol::Timer::after(Duration::from_millis(25)).await;
        }
        bail!("Timed out waiting for {description}");
    }

    fn verify_sticky_transitions(&self, cx: &mut AsyncApp) -> Result<()> {
        self.scroll_body(cx, 0.)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let position = view.body.bounds().center();
            let diagram = view.document.by_id("mechanism-a").unwrap().range.start;
            let sticky = view.document.by_id("sticky-mechanism").unwrap().range.start;
            let grid = view.document.by_id("overview").unwrap().range.start;
            let mut previous_y = view.geometry.borrow().diagrams[&diagram].top();
            let mut previous_scroll = view.body.offset().y;
            let mut phases = [false; 3];
            for _ in 0..120 {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-20.))),
                        ..Default::default()
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
                let view = self.view.read(cx);
                let geometry = view.geometry.borrow();
                let y = geometry.diagrams[&diagram].top();
                let natural = geometry.blocks[&sticky].1;
                let container = geometry.blocks[&grid].1;
                let scroll = view.body.offset().y;
                ensure!(
                    (y - previous_y).abs() <= (scroll - previous_scroll).abs() + px(1.),
                    "sticky position jumped: {previous_y:?} to {y:?}"
                );
                let desired = view.body.bounds().top() + px(super::INSET) - natural.top();
                let limit = (container.bottom() - natural.bottom()).max(px(0.));
                let phase = if desired <= px(0.) {
                    0
                } else if desired < limit {
                    1
                } else {
                    2
                };
                phases[phase] = true;
                previous_y = y;
                previous_scroll = scroll;
            }
            ensure!(
                phases == [true, true, true],
                "sticky start, pin, and end were not all reached: {phases:?}"
            );
            Ok(())
        })?
    }

    fn verify_sticky_frames(&self, cx: &mut AsyncApp) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let position = view.body.bounds().center();
            let diagram = view.document.by_id("mechanism-a").unwrap().range.start;
            let initial = view.geometry.borrow().diagrams[&diagram].top();
            let initial_scroll = view.body.offset().y;
            for _ in 0..5 {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-8.))),
                        ..Default::default()
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
                let view = self.view.read(cx);
                let y = view.geometry.borrow().diagrams[&diagram].top();
                ensure!(
                    (y - initial).abs() <= px(1.),
                    "sticky diagram moved from {initial:?} to {y:?}"
                );
            }
            ensure!(
                self.view.read(cx).body.offset().y < initial_scroll,
                "wheel did not scroll the document"
            );
            Ok(())
        })?
    }

    fn scroll_body(&self, cx: &mut AsyncApp, y: f32) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            self.view.read(cx).body.set_offset(point(px(0.), px(y)));
            window.refresh();
        })
    }

    fn drag(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let from = window
                .shot_element_bounds(id)
                .context("Missing node")?
                .center();
            let to = from + point(px(0.), px(30.));
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: from,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: to,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: to,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            Ok(())
        })?
    }
}

fn bounds(view: &Viewer, id: &str) -> Option<(Pane, gpui_kit::Bounds<gpui_kit::Pixels>)> {
    let element = view.document.by_id(id)?;
    view.geometry
        .borrow()
        .blocks
        .get(&element.range.start)
        .copied()
}

fn target_visible(view: &Viewer, pane: Pane) -> bool {
    view.pending_jump.is_none()
        && view.selected.as_deref() == Some("ref-binding")
        && bounds(view, "ref-binding").is_some_and(|(target_pane, target)| {
            let viewport = view.scroll(pane).bounds();
            target_pane == pane
                && target.top() >= viewport.top()
                && target.top() < viewport.bottom()
        })
}
