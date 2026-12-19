//! Both kinds of paper keep the original source editor and the same render session.
use std::sync::Arc;

use anyhow::{ensure, Context as _, Result};
use gpui_kit::AsyncApp;

use super::{sample, Runner};

impl Runner {
    pub(super) async fn verify_paper_mode(
        &self,
        cx: &mut AsyncApp,
        text: &str,
        slides: bool,
    ) -> Result<()> {
        let (button, target, insertion, capture) = if slides {
            (
                "yumark-edit-slides",
                sample::SLIDE_OPENING,
                "ここでは",
                "yumark-edit-slides.png",
            )
        } else {
            (
                "yumark-edit-document",
                sample::FIRST_WORD,
                "これが",
                "yumark-edit-document.png",
            )
        };
        let at = text.find(target).context("Missing paper test paragraph")?;
        let bounds = |cx: &mut AsyncApp, id: &str| {
            self.editor_bounds(cx, id)?
                .with_context(|| format!("Missing {id}"))
        };
        let split = bounds(cx, "yumark-preview")?;
        let input = self
            .update(cx, |client, _, cx| {
                client.tabs[client.active_tab?]
                    .viewer
                    .as_ref()?
                    .read(cx)
                    .shot_source_input()
            })?
            .context("Missing native Yumark editor")?;
        let page = self.yumark_page(cx, 0, false).await?;
        self.click(cx, button)?;
        ensure!(
            self.editor_element(cx, "yumark-show-source")?
                && bounds(cx, "yumark-preview")?.size.width > split.size.width * 1.8
                && self.editor_element(cx, "yumark-slide-list")? == slides
                && Arc::ptr_eq(&page, &self.yumark_page(cx, 0, false).await?),
            "Expanding the paper did not preserve the current frame"
        );
        if slides {
            self.click(cx, "yumark-slide-1")?;
            self.yumark_page(cx, 1, false).await?;
            self.click(cx, "yumark-slide-0")?;
            self.yumark_page(cx, 0, false).await?;
        }

        self.click_paper(cx, at)?;
        ensure!(
            self.editor_element(cx, "yumark-caret")?,
            "Missing caret on full paper"
        );
        self.paste_editor(cx, insertion)?;
        let mut changed = text.to_owned();
        changed.insert_str(at, insertion);
        self.wait_editor(cx, "typing into full paper", |v, cx| {
            v.shot_working_source(cx) == changed && v.shot_source_input().as_ref() == Some(&input)
        })
        .await?;
        let edited = self.yumark_page(cx, 0, false).await?;
        ensure!(
            edited.as_bytes(0) != page.as_bytes(0),
            "Paper did not redraw after typing"
        );
        self.capture(cx, capture)?;

        // Undo from the paper, then exercise the same history after restoring
        // the split view. Neither switch may create a second text buffer.
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo on full paper", |v, cx| {
            v.shot_working_source(cx) == text
        })
        .await?;
        let restored = self.yumark_page(cx, 0, false).await?;
        self.click(cx, "yumark-show-source")?;
        ensure!(
            self.editor_element(cx, button)?
                && !self.editor_element(cx, "yumark-slide-list")?
                && bounds(cx, "document-source-editor")?.right()
                    <= bounds(cx, "yumark-preview")?.left()
                && Arc::ptr_eq(&restored, &self.yumark_page(cx, 0, false).await?),
            "Restoring the split view lost the original layout or rebuilt the paper"
        );
        self.key(cx, "ctrl-y")?;
        self.wait_editor(cx, "redo in original source", |v, cx| {
            v.shot_working_source(cx) == changed
        })
        .await?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "restore source after paper editing", |v, cx| {
            v.shot_working_source(cx) == text
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;
        Ok(())
    }
}
