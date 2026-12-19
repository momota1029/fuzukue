//! Select slides and show incremental content without re-running the source.
use std::sync::Arc;

use anyhow::{ensure, Context as _, Result};
use gpui_kit::AsyncApp;

use super::{sample, Runner};

impl Runner {
    pub(super) async fn verify_steps(&self, cx: &mut AsyncApp, slides: &str) -> Result<()> {
        // The picture must reserve its space even before it becomes visible.
        let picture = slides
            .lines()
            .find(|s| s.starts_with(r"\place("))
            .context("Missing picture")?;
        let mut source = slides.replacen(&format!("{picture}\n\n"), "", 1);
        let prose = source
            .find(sample::SLIDE_OPENING)
            .context("Missing first paragraph")?;
        let end = source[prose..]
            .find("\n\n")
            .context("Missing paragraph break")?;
        source.insert_str(prose + end, &format!("\n\n\\pause()\n\n{picture}"));
        let curve = source
            .find(r"\curve()")
            .context("Missing second-step curve")?;
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &source)?;
        self.key(cx, "ctrl-home")?;

        let initial = self.yumark_page(cx, 0, false).await?;
        let view = self
            .update(cx, |client, _, _| {
                client.tabs[client.active_tab?].viewer.clone()
            })?
            .context("Missing slide editor")?;
        let revision = self
            .update(cx, |_, _, cx| view.read(cx).shot_yumark_revision())?
            .context("Missing slide revision")?;
        ensure!(
            self.editor_element(cx, "yumark-list")?
                && !self.editor_element(cx, "yumark-slide-list")?,
            "Slide list should start collapsed"
        );
        self.click(cx, "yumark-list")?;
        ensure!(
            self.editor_element(cx, "yumark-slide-0")?
                && self.editor_element(cx, "yumark-slide-1")?
                && !self.editor_element(cx, "yumark-slide-2")?,
            "Expected two slide titles for three physical pages"
        );
        ensure!(
            self.update(cx, |_, _, cx| view.read(cx).shot_paper_hit(curve))?
                .is_none(),
            "The picture was interactive before the pause"
        );
        self.capture(cx, "yumark-slide-list.png")?;
        self.click(cx, "yumark-next")?;
        let advanced = self.yumark_page(cx, 1, false).await?;
        ensure!(
            initial.as_bytes(0) != advanced.as_bytes(0),
            "Pause did not reveal the next paragraph"
        );
        ensure!(
            self.update(cx, |_, _, cx| view.read(cx).shot_paper_hit(curve))?
                .is_some(),
            "Missing picture after the pause"
        );
        self.capture(cx, "yumark-slide-step.png")?;

        self.click(cx, "yumark-slide-1")?;
        let second = self.yumark_page(cx, 2, false).await?;
        self.capture(cx, "yumark-slide-selected.png")?;
        for (button, page, expected) in [
            ("yumark-prev", 1, &advanced),
            ("yumark-slide-0", 0, &initial),
            ("yumark-slide-1", 2, &second),
            ("yumark-slide-0", 0, &initial),
        ] {
            self.click(cx, button)?;
            let actual = self.yumark_page(cx, page, false).await?;
            ensure!(
                Arc::ptr_eq(expected, &actual),
                "Page {} was rasterized twice in one revision",
                page + 1
            );
        }
        self.click(cx, "yumark-list")?;
        ensure!(
            !self.editor_element(cx, "yumark-slide-list")?,
            "Slide list did not close"
        );
        ensure!(
            self.update(cx, |_, _, cx| {
                let v = view.read(cx);
                v.shot_yumark_revision() == Some(revision) && v.shot_working_source(cx) == source
            })?,
            "Slide navigation changed the input or requested a new build"
        );
        self.click_paper(cx, prose)?;
        self.paste_editor(cx, sample::SLIDE_INSERTION)?;
        self.wait_editor(cx, "reflow around an unrevealed picture", |v, _| {
            v.shot_yumark_local().is_some_and(|(_, shift)| shift > 0.)
        })
        .await?;
        self.capture(cx, "yumark-slide-reserved.png")?;
        self.yumark_page(cx, 0, false).await?;
        self.click(cx, "yumark-next")?;
        self.yumark_page(cx, 1, false).await?;

        // Removing the current step clamps to slide one. Reintroducing it
        // while on slide two must keep the second slide selected.
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, slides)?;
        self.yumark_page(cx, 0, false).await?;
        self.click(cx, "yumark-next")?;
        self.yumark_page(cx, 1, false).await?;
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &source)?;
        let restored = self.yumark_page(cx, 2, false).await?;
        ensure!(
            restored.as_bytes(0) == second.as_bytes(0),
            "Lost slide two after adding a step"
        );
        // Leave the editor on the first page for the companion-file checks.
        self.click(cx, "yumark-list")?;
        self.click(cx, "yumark-slide-0")?;
        self.yumark_page(cx, 0, false).await?;
        self.click(cx, "yumark-list")?;
        Ok(())
    }
}
