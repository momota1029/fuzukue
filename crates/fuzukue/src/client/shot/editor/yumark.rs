//! Opt-in run against a copy of Yulang's examples/yumark_article.
use std::{fs, path::Path, sync::Arc};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{AsyncApp, RenderImage};

use super::Runner;

impl Runner {
    async fn yumark_page(
        &self,
        cx: &mut AsyncApp,
        page: usize,
        failed: bool,
    ) -> Result<Arc<RenderImage>> {
        let start = std::time::Instant::now();
        self.wait_editor(cx, "Yumark response", |viewer, _| {
            viewer.shot_yumark().is_some() || viewer.shot_yumark_error().is_some()
        })
        .await?;
        eprintln!(
            "Yumark page {} · waited {:?} · diagnostic={failed}",
            page + 1,
            start.elapsed()
        );
        self.update(cx, |client, _, cx| {
            let viewer = client.tabs[client.active_tab.unwrap()]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx);
            let error = viewer.shot_yumark_error();
            ensure!(
                error.is_some() == failed,
                "Unexpected Yumark diagnostic {error:?}"
            );
            if let Some(message) = error {
                let line = viewer
                    .shot_working_source(cx)
                    .lines()
                    .position(|text| text.contains("unknown_article"))
                    .context("Missing invalid call in source")?
                    + 1;
                ensure!(
                    message.starts_with(&format!("main.yu:{line} ·")),
                    "Missing error location in {message}"
                );
            }
            let (index, image) = viewer.shot_yumark().context("No rendered page")?;
            ensure!(index == page, "Wrong page {index}");
            Ok(image)
        })?
    }

    pub(super) async fn verify_yumark(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.resize_scenario(cx, 1600., 1120.).await?;
        self.focus_editor_window(cx).await?;
        ensure!(
            !self.editor_element(cx, "toggle-yumark-preview")?,
            "Yumark action on Markdown"
        );
        let file = dir.join("main.yu");
        let original = fs::read_to_string(&file)?;
        self.open_editor_file(cx, "main.yu").await?;
        self.wait_document_button(cx, "toggle-yumark-preview")
            .await?;
        ensure!(
            !self.editor_element(cx, "yumark-preview")?,
            "Preview opened automatically"
        );
        self.click(cx, "toggle-yumark-preview")?;
        let first = self.yumark_page(cx, 0, false).await?;
        let source = self
            .editor_bounds(cx, "document-source-editor")?
            .context("Missing source")?;
        let pane = self
            .editor_bounds(cx, "yumark-preview")?
            .context("Missing preview")?;
        ensure!(
            source.left() < source.right()
                && source.right() <= pane.left()
                && source.top() == pane.top(),
            "Expected a side-by-side preview {source:?} {pane:?}"
        );
        self.capture(cx, "yumark-split.png")?;
        let scroll = self
            .update(cx, |client, _, cx| {
                client.tabs[client.active_tab?]
                    .viewer
                    .as_ref()?
                    .read(cx)
                    .shot_yumark_scroll()
            })?
            .context("Missing preview viewport")?;
        self.click(cx, "yumark-zoom")?;
        self.capture(cx, "yumark-actual.png")?;
        ensure!(
            scroll.max_offset().x > gpui_kit::px(100.),
            "Expected a scrollable full size page, got {:?}",
            scroll.max_offset()
        );
        self.click(cx, "yumark-zoom")?;
        ensure!(
            self.editor_element(cx, "yumark-sheet")? && scroll.max_offset().x == gpui_kit::px(0.),
            "Fit width left horizontal overflow {:?}",
            scroll.max_offset()
        );
        self.click(cx, "yumark-next")?;
        self.yumark_page(cx, 1, false).await?;
        self.capture(cx, "yumark-second.png")?;
        self.click(cx, "yumark-prev")?;
        self.yumark_page(cx, 0, false).await?;
        self.click(cx, "document-source-editor")?;
        let replace = |cx: &mut AsyncApp, text: &str| -> Result<()> {
            self.key(cx, "ctrl-a")?;
            self.paste_editor(cx, text)?;
            self.key(cx, "ctrl-home")
        };
        let title = |prefix: &str| original.replacen(r"\title: ", &format!(r"\title: {prefix}"), 1);
        let draft = title("改訂版　");
        for text in [title("A"), title("AB"), title("ABC"), draft.clone()] {
            replace(cx, &text)?;
        }
        let changed = self.yumark_page(cx, 0, false).await?;
        ensure!(
            changed.as_bytes(0) != first.as_bytes(0),
            "Unsaved title did not reach the page"
        );
        self.capture(cx, "yumark-draft.png")?;
        replace(cx, &draft.replacen("write_article", "unknown_article", 1))?;
        let retained = self.yumark_page(cx, 0, true).await?;
        ensure!(
            Arc::ptr_eq(&retained, &changed),
            "Lost last successful preview"
        );
        self.capture(cx, "yumark-error.png")?;
        replace(cx, &draft)?;
        let recovered = self.yumark_page(cx, 0, false).await?;
        ensure!(
            recovered.as_bytes(0) == changed.as_bytes(0),
            "Rapid edit or recovery yielded the wrong page"
        );
        self.capture(cx, "yumark-recovered.png")?;
        self.verify_companions(cx, dir, &draft).await?;
        self.resize_scenario(cx, 980., 700.).await?;
        self.capture(cx, "yumark-compact.png")?;
        self.click(cx, "toggle-yumark-preview")?;
        ensure!(
            !self.editor_element(cx, "yumark-preview")?,
            "Preview still open"
        );
        self.wait_editor(cx, "unchanged source draft", |view, cx| {
            view.shot_working_source(cx) == draft
        })
        .await?;
        ensure!(
            fs::read_to_string(file)? == original,
            "Preview saved the draft"
        );
        Ok(())
    }
}

const CHAPTER: &str = r#"emit manuscript::get()

...

#:rule 行の分割
一ページの容量を六行とし、段落を分けるときには二行以上を残す\bib("rules")。
"#;

const REFERENCES: &str = r#"@misc{rules,
  author = {Yulang},
  title = {固定行の改ページ},
  journal = {組版の記録},
  year = 2026,
}
"#;

impl Runner {
    // Observe the original viewer before selecting its tab again. A refresh
    // triggered only by switching tabs must fail this check.
    async fn companion_page(
        &self,
        cx: &mut AsyncApp,
        previous: &Arc<RenderImage>,
        stage: &str,
        error: bool,
    ) -> Result<Arc<RenderImage>> {
        let start = std::time::Instant::now();
        loop {
            let (image, message) = self.update(cx, |client, _, cx| {
                let viewer = client.tabs[1].viewer.as_ref().unwrap().read(cx);
                (
                    viewer.shot_yumark(),
                    viewer.shot_yumark_error().map(str::to_owned),
                )
            })?;
            if let Some((0, image)) = image {
                if error {
                    if let Some(message) = &message {
                        ensure!(
                            message.contains("chapter.yu"),
                            "Wrong diagnostic: {message}"
                        );
                        ensure!(Arc::ptr_eq(previous, &image), "Lost the last good page");
                        return Ok(image);
                    }
                } else if message.is_none()
                    && !Arc::ptr_eq(previous, &image)
                    && previous.as_bytes(0) != image.as_bytes(0)
                {
                    return Ok(image);
                }
            }
            ensure!(
                start.elapsed().as_secs() < 15,
                "Waiting for {stage}: {message:?}"
            );
            smol::Timer::after(std::time::Duration::from_millis(25)).await;
        }
    }

    async fn verify_companions(&self, cx: &mut AsyncApp, dir: &Path, draft: &str) -> Result<()> {
        let replace = |cx: &mut AsyncApp, text: &str| -> Result<()> {
            self.click(cx, "document-source-editor")?;
            self.key(cx, "ctrl-a")?;
            self.paste_editor(cx, text)?;
            self.key(cx, "ctrl-home")
        };
        // Create both inputs after opening the preview. Fit the whole
        // chapter and its BibTeX bibliography on one page.
        let chapter = dir.join("chapter.yu");
        let refs = dir.join("refs.bib");
        fs::write(&chapter, CHAPTER)?;
        fs::write(&refs, REFERENCES)?;
        let (header, _) = draft.split_once(r"\contents()").context("Article header")?;
        let manuscript = format!(
            "{header}{}",
            r#"\embed mod chapter

#:works 参考文献
\bibliography("refs.bib")
"#
        );
        let previous = self.yumark_page(cx, 0, false).await?;
        replace(cx, &manuscript)?;
        let original = self
            .companion_page(cx, &previous, "new chapter and bibliography", false)
            .await?;
        self.capture(cx, "yumark-companions.png")?;

        self.open_editor_file(cx, "chapter.yu").await?;
        self.wait_editor(cx, "chapter loaded", |view, cx| {
            view.shot_working_source(cx) == CHAPTER
        })
        .await?;
        let edited = CHAPTER.replace("行の分割", "改訂した章　行の分割と余白");
        replace(cx, &edited)?;
        let section = self
            .companion_page(cx, &original, "unsaved chapter", false)
            .await?;
        ensure!(fs::read_to_string(&chapter)? == CHAPTER);
        self.select_sidebar_tab(cx, 1).await?;
        self.capture(cx, "yumark-chapter.png")?;

        self.open_editor_file(cx, "refs.bib").await?;
        self.wait_editor(cx, "references loaded", |view, cx| {
            view.shot_working_source(cx) == REFERENCES
        })
        .await?;
        let bib = REFERENCES.replace("固定行の改ページ", "編集中の文献　改ページと余白");
        replace(cx, &bib)?;
        let bibliography = self
            .companion_page(cx, &section, "unsaved bibliography", false)
            .await?;
        ensure!(fs::read_to_string(&refs)? == REFERENCES);
        fs::write(
            &refs,
            REFERENCES.replace("固定行の改ページ", "別の端末で保存した文献"),
        )?;
        self.wait_editor(cx, "external edit under a draft", |view, cx| {
            view.shot_notice_contains("fuzukue-client-document-external-edit")
                && view.shot_working_source(cx) == bib
        })
        .await?;
        self.select_sidebar_tab(cx, 1).await?;
        ensure!(
            self.yumark_page(cx, 0, false).await?.as_bytes(0) == bibliography.as_bytes(0),
            "External save overrode an active draft"
        );
        self.capture(cx, "yumark-bibliography.png")?;

        self.close_sidebar_tab(cx, 3).await?;
        self.click(cx, "discard-and-close")?;
        self.wait(cx, "discarded bibliography", |view| {
            !view.tab_busy && view.tabs.len() == 3
        })
        .await?;
        let discarded = self
            .companion_page(cx, &bibliography, "discard", false)
            .await?;
        ensure!(
            discarded.as_bytes(0) != section.as_bytes(0),
            "Discard revived outdated text"
        );
        self.select_sidebar_tab(cx, 1).await?;
        self.capture(cx, "yumark-discard.png")?;
        fs::write(&refs, REFERENCES)?;
        let external = self
            .companion_page(cx, &discarded, "closed file on disk", false)
            .await?;
        ensure!(
            external.as_bytes(0) == section.as_bytes(0),
            "Chapter draft lost after external save"
        );
        self.capture(cx, "yumark-external.png")?;

        self.select_sidebar_tab(cx, 2).await?;
        self.click(cx, "save-document-source")?;
        self.wait_editor(cx, "chapter saved", |view, cx| {
            view.shot_notice_contains("fuzukue-client-document-saved")
                && !view.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(fs::read_to_string(&chapter)? == edited);
        self.close_sidebar_tab(cx, 2).await?;
        self.wait(cx, "chapter closed", |view| {
            !view.tab_busy && view.tabs.len() == 2
        })
        .await?;
        self.select_sidebar_tab(cx, 1).await?;
        let saved = self.yumark_page(cx, 0, false).await?;
        ensure!(
            saved.as_bytes(0) == section.as_bytes(0),
            "Save or close reverted the chapter"
        );

        fs::write(
            &chapter,
            edited.replace("manuscript::get", "missing_chapter"),
        )?;
        self.companion_page(cx, &saved, "chapter error", true)
            .await?;
        self.capture(cx, "yumark-sibling-error.png")?;
        fs::write(&chapter, CHAPTER)?;
        let recovered = self
            .companion_page(cx, &saved, "chapter recovery", false)
            .await?;
        ensure!(
            recovered.as_bytes(0) == original.as_bytes(0),
            "Wrong recovered page"
        );
        self.capture(cx, "yumark-sibling-recovered.png")?;

        fs::remove_file(&chapter)?;
        self.wait_editor(cx, "removed chapter", |view, _| {
            view.shot_yumark_error().is_some() && !view.shot_yumark_has_file("chapter.yu")
        })
        .await?;
        ensure!(
            self.update(cx, |client, _, cx| {
                let viewer = client.tabs[1].viewer.as_ref().unwrap().read(cx);
                viewer
                    .shot_yumark()
                    .is_some_and(|(_, image)| Arc::ptr_eq(&recovered, &image))
            })?,
            "Removing a chapter lost the last good page"
        );
        fs::write(&chapter, &edited)?;
        let restored = self
            .companion_page(cx, &recovered, "recreated chapter", false)
            .await?;
        ensure!(
            restored.as_bytes(0) == section.as_bytes(0),
            "Recreated chapter was not loaded"
        );

        replace(cx, draft)?;
        self.yumark_page(cx, 0, false).await?;
        Ok(())
    }
}
