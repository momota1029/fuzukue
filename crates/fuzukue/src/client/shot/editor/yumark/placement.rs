//! Exercise a real slide drag through the same GPUI events as pointer input.
use anyhow::{ensure, Context as _, Result};
use gpui_kit::{
    point, AppContext as _, AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point,
};

use super::{sample, Runner};

impl Runner {
    fn slide_pointer(&self, cx: &mut AsyncApp, event: PlatformInput) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.dispatch_event(event, cx);
            window.draw(cx).clear(cx);
        })
    }

    fn move_panel(
        &self,
        cx: &mut AsyncApp,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<Point<Pixels>> {
        // Fit-width view. Drag the centre of the 240 × 180 pt panel by a
        // known distance in slide coordinates, independent of window size.
        let bounds = self
            .editor_bounds(cx, "yumark-sheet")?
            .context("Missing slide")?;
        let centre = |(x, y): (u32, u32)| {
            point(
                bounds.left() + bounds.size.width * ((x as f32 + 120.) / 720.),
                bounds.top() + bounds.size.width * ((y as f32 + 90.) / 720.),
            )
        };
        let start = centre(from);
        let end = centre(to);
        for event in [
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                ..Default::default()
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                position: start,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
        ] {
            self.slide_pointer(cx, event)?;
        }
        Ok(end)
    }

    pub(super) async fn drag_curve(
        &self,
        cx: &mut AsyncApp,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<Point<Pixels>> {
        let end = self.move_panel(cx, from, to)?;
        self.wait_editor(cx, "temporary slide placement", |v, _| {
            v.shot_yumark_placement() == Some(to)
        })
        .await?;
        Ok(end)
    }

    pub(super) fn release_panel(&self, cx: &mut AsyncApp, position: Point<Pixels>) -> Result<()> {
        self.slide_pointer(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        )
    }

    pub(super) async fn verify_placement(&self, cx: &mut AsyncApp, slides: &str) -> Result<()> {
        let from = (420, 90);
        let to = (360, 110);
        let changed = slides.replacen("x=420, y=90", "x=360, y=110", 1);
        ensure!(changed != slides, "Missing literal slide coordinates");
        let view = self
            .update(cx, |client, _, _| {
                client.tabs[client.active_tab?].viewer.clone()
            })?
            .context("Missing slide editor")?;
        let revision =
            |cx: &mut AsyncApp| self.update(cx, |_, _, cx| view.read(cx).shot_yumark_revision());
        let original = self.yumark_page(cx, 0, false).await?;
        let held = revision(cx)?.context("No current slide revision")?;
        let end = self.drag_curve(cx, from, to).await?;
        ensure!(
            self.update(cx, |_, _, cx| {
                let v = view.read(cx);
                v.shot_working_source(cx) == slides
                    && v.shot_yumark_revision() == Some(held)
                    && v.shot_yumark_reveal().is_none()
            })?,
            "Dragging changed the manuscript or opened the nested drawing"
        );
        self.capture(cx, "yumark-slide-drag.png")?;
        self.release_panel(cx, end)?;
        self.wait_editor(cx, "drop both coordinates", |v, cx| {
            v.shot_working_source(cx) == changed
                && v.shot_yumark_placement().is_none()
                && v.shot_yumark_revision().is_some_and(|id| id > held)
        })
        .await?;
        let moved = self.yumark_page(cx, 0, false).await?;
        ensure!(
            moved.as_bytes(0) != original.as_bytes(0),
            "Drop did not move the drawing"
        );
        self.capture(cx, "yumark-slide-drop.png")?;

        // A single undo restores both tokens, and a single redo reapplies them.
        for (key, expected, image) in [
            ("ctrl-z", slides, &original),
            ("ctrl-y", changed.as_str(), &moved),
        ] {
            self.key(cx, key)?;
            self.wait_editor(cx, key, |v, cx| v.shot_working_source(cx) == expected)
                .await?;
            ensure!(
                self.yumark_page(cx, 0, false).await?.as_bytes(0) == image.as_bytes(0),
                "Wrong slide after {key}"
            );
        }

        // Even a late mouse-up must not commit a cancelled drag.
        let held = revision(cx)?;
        let end = self.drag_curve(cx, to, from).await?;
        self.key(cx, "escape")?;
        self.wait_editor(cx, "cancel placement", |v, _| {
            v.shot_yumark_placement().is_none()
        })
        .await?;
        self.release_panel(cx, end)?;
        ensure!(
            self.yumark_page(cx, 0, false).await?.as_bytes(0) == moved.as_bytes(0)
                && revision(cx)? == held
                && self.update(cx, |_, _, cx| view.read(cx).shot_working_source(cx))? == changed,
            "Cancelled placement reached the editor"
        );

        // A computed coordinate cannot be dragged. The outer placement
        // command owns the click, even over its nested drawing.
        let computed = slides.replacen("x=420", "x=400+20", 1);
        let command = r"\place(x=400+20, y=90, width=240, height=180){\curve()}";
        let at = computed
            .find(command)
            .context("Missing computed placement")?;
        let curve = computed.find(r"\curve()").context("Missing curve")?;
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &computed)?;
        self.key(cx, "ctrl-home")?;
        self.yumark_page(cx, 0, false).await?;
        self.click_paper(cx, curve)?;
        self.wait_editor(cx, "show computed placement command", |v, cx| {
            v.shot_yumark_reveal() == Some(at..at + command.len())
                && v.shot_paper_spelling()
                && v.shot_yumark_placement().is_none()
                && v.shot_working_source(cx) == computed
        })
        .await?;
        self.capture(cx, "yumark-slide-expression.png")?;
        let digit = computed.find("400+20").unwrap() + 4;
        self.click_paper(cx, digit)?;
        self.paste_editor(cx, "2+")?;
        let formula = computed.replacen("400+20", "400+2+20", 1);
        self.wait_editor(
            cx,
            "edit a computed position without executing it",
            |v, cx| {
                v.shot_working_source(cx) == formula
                    && v.shot_paper_spelling()
                    && v.shot_deferred().is_some()
            },
        )
        .await?;
        self.key(cx, "escape")?;
        let after = self.yumark_page(cx, 0, false).await?;
        ensure!(
            after.as_bytes(0) != original.as_bytes(0),
            "Edited position not applied"
        );

        // Release a text panel before the worker can even start. This also
        // tests a different final pointer position from the last move.
        let text = slides.replacen(r"\curve()", sample::PANEL, 1);
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &text)?;
        self.key(cx, "ctrl-home")?;
        self.yumark_page(cx, 0, false).await?;
        let bounds = self
            .editor_bounds(cx, "yumark-sheet")?
            .context("No slide")?;
        let mut end = self.move_panel(cx, from, to)?;
        end.x += bounds.size.width * (20. / 720.);
        self.release_panel(cx, end)?;
        let dropped = text.replacen("x=420, y=90", "x=380, y=110", 1);
        self.wait_editor(cx, "release before layout", |v, cx| {
            v.shot_working_source(cx) == dropped
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;
        self.capture(cx, "yumark-slide-text.png")?;

        let path = self.output.join("yumark-slide.tex");
        self.update(cx, |_, _, cx| {
            view.update(cx, |v, _| v.shot_save_tex(path.clone()))
        })?;
        self.click(cx, "yumark-tex")?;
        self.wait_editor(cx, "export moved text panel", |v, _| {
            v.shot_tex_result().is_some()
        })
        .await?;
        let tex = std::fs::read_to_string(path)?;
        ensure!(
            tex.contains("(380bp,110bp)") && tex.contains(sample::PANEL),
            "Wrong placement in exported slide"
        );
        // A stationary click can still edit the inner text.
        let at = dropped.find(sample::PANEL).unwrap();
        self.click_paper(cx, at)?;
        self.paste_editor(cx, sample::PANEL_PREFIX)?;
        let mut edited = dropped.clone();
        edited.insert_str(at, sample::PANEL_PREFIX);
        self.wait_editor(cx, "text inside the panel", |v, cx| {
            v.shot_working_source(cx) == edited
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo panel text only", |v, cx| {
            v.shot_working_source(cx) == dropped
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo panel coordinates only", |v, cx| {
            v.shot_working_source(cx) == text
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;
        Ok(())
    }
}
