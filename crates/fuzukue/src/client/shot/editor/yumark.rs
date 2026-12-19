//! Opt-in run against a copy of Yulang's examples/yumark_article.
use std::{fs, path::Path, sync::Arc};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{AppContext as _, AsyncApp, RenderImage};

use super::Runner;
use crate::shot::manuscripts::yumark as sample;

mod mode;
mod picture;
mod placement;
mod slides;

impl Runner {
    fn click_paper(&self, cx: &mut AsyncApp, offset: usize) -> Result<()> {
        let (x, y) = self
            .update(cx, |client, _, cx| {
                let viewer = client.tabs[client.active_tab?].viewer.as_ref()?.read(cx);
                let (x, y) = viewer.shot_paper_hit(offset)?;
                // Shot bounds are clipped by the viewport. In fit-width mode
                // derive the full paper height from its current aspect ratio.
                let size = viewer.shot_yumark()?.1.size(0);
                Some((x, y * size.height.0 as f32 / size.width.0 as f32))
            })?
            .with_context(|| format!("No current paper target at {offset}"))?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = window
                .shot_element_bounds("yumark-sheet")
                .context("No Yumark sheet")?;
            let point = gpui_kit::point(
                bounds.left() + bounds.size.width * x,
                bounds.top() + bounds.size.width * y,
            );
            crate::shot::click_at(window, cx, point);
            Ok(())
        })?
    }

    async fn edit_paper(&self, cx: &mut AsyncApp) -> Result<()> {
        let text = sample::PAPER;
        let at = |needle| text.find(needle).unwrap();
        self.click(cx, "document-source-editor")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, text)?;
        self.key(cx, "ctrl-home")?;
        self.yumark_page(cx, 0, false).await?;
        self.verify_paper_mode(cx, text, false).await?;
        self.click_paper(cx, at(sample::FIRST_WORD))?;
        ensure!(
            self.editor_element(cx, "yumark-caret")?,
            "No paper caret after clicking prose"
        );
        self.paste_editor(cx, sample::INSERTION)?;
        self.yumark_page(cx, 0, false).await?;
        let edited = text.replace(sample::FIRST_WORD, sample::EDITED_START);
        self.wait_editor(cx, "paper prose at the original UTF-8 offset", |v, cx| {
            v.shot_working_source(cx) == edited
        })
        .await?;
        self.capture(cx, "yumark-paper.png")?;
        self.key(cx, "ctrl-z")?;
        self.yumark_page(cx, 0, false).await?;
        self.wait_editor(cx, "source undo after typing on paper", |v, cx| {
            v.shot_working_source(cx) == text
        })
        .await?;

        if !self.editor_element(cx, "yumark-tex")? {
            ensure!(
                std::env::var_os("FUZUKUE_SHOT_YUMARK_EDIT").is_none(),
                "Missing Yumark TeX support"
            );
            return Ok(());
        }
        self.click_paper(cx, at("$sqrt"))?;
        self.yumark_page(cx, 0, false).await?;
        self.wait_editor(cx, "formula source", |v, _| v.shot_paper_spelling())
            .await?;
        let view = self
            .update(cx, |client, _, _| {
                client.tabs[client.active_tab.unwrap()].viewer.clone()
            })?
            .context("Missing Yumark tab")?;
        let revision = self
            .update(cx, |_, _, cx| view.read(cx).shot_yumark_revision())?
            .context("Missing revision for the open formula")?;

        // An unmatched parenthesis would fail a real build. The paper must
        // wrap the open expression and move the triangle below it immediately.
        self.click_paper(cx, at("3^2"))?;
        let fragment =
            "1^2 + 2^2 + 3^2 + 4^2 + 5^2 + 6^2 + 7^2 + 8^2 + 9^2 + 10^2 + 11^2 + 12^2 + sqrt(";
        let expanded = text.replacen("3^2", &format!("{fragment}3^2"), 1);
        // Hold the second stage explicitly, even on a fast local engine.
        let drafts = self.update(cx, |_, _, cx| {
            view.update(cx, |v, _| v.shot_pause_draft(true))
        })?;
        ensure!(
            drafts || std::env::var_os("FUZUKUE_SHOT_YUMARK_DRAFT").is_none(),
            "Missing provisional layout support"
        );
        self.paste_editor(cx, fragment)?;
        self.wait_editor(cx, "local reflow of an unfinished formula", |v, cx| {
            v.shot_working_source(cx) == expanded
                && v.shot_yumark_local()
                    .is_some_and(|(id, shift)| id == revision && shift > 0.)
        })
        .await?;
        self.capture(cx, "yumark-instant.png")?;

        self.update(cx, |_, _, cx| {
            view.update(cx, |v, _| v.shot_pause_draft(false))
        })?;
        if drafts {
            self.wait_editor(
                cx,
                "provisional layout of an unfinished expression",
                |v, cx| {
                    v.shot_deferred().is_some()
                        && v.shot_yumark_local().is_none()
                        && v.shot_paper_spelling()
                        && v.shot_working_source(cx) == expanded
                        && v.shot_yumark_revision() == Some(revision)
                },
            )
            .await?;
            self.capture(cx, "yumark-deferred.png")?;
        }

        // A temporary typeset page must still keep export disabled.
        let blocked = self
            .output
            .join(format!("yumark-blocked-{}.tex", std::process::id()));
        self.update(cx, |_, _, cx| {
            view.update(cx, |v, _| v.shot_save_tex(blocked.clone()))
        })?;
        self.click(cx, "yumark-tex")?;
        smol::Timer::after(std::time::Duration::from_millis(400)).await;
        ensure!(
            self.update(cx, |_, _, cx| {
                let v = view.read(cx);
                v.shot_yumark_revision() == Some(revision)
                    && (v.shot_deferred().is_some()
                        || v.shot_yumark_local()
                            .is_some_and(|(id, shift)| id == revision && shift > 0.))
                    && v.shot_yumark_error().is_none()
                    && v.shot_tex_result().is_none()
            })? && !blocked.exists(),
            "Unfinished formula reached the worker or enabled TeX export"
        );
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo inside the open formula", |v, cx| {
            v.shot_paper_spelling() && v.shot_working_source(cx) == text
        })
        .await?;

        self.paste_editor(cx, "2+")?;
        let changed = text.replace("3^2", "2+3^2");
        self.wait_editor(cx, "edit in revealed expression", |v, cx| {
            v.shot_paper_spelling()
                && v.shot_yumark_revision() == Some(revision)
                && (!drafts || v.shot_deferred().is_some())
                && v.shot_working_source(cx) == changed
        })
        .await?;
        self.capture(cx, "yumark-formula.png")?;
        self.key(cx, "escape")?;
        self.wait_editor(cx, "commit formula on Escape", |v, _| {
            v.shot_yumark_revision().is_some_and(|id| id > revision)
                && v.shot_yumark_local().is_none()
                && !v.shot_paper_spelling()
        })
        .await?;
        self.yumark_page(cx, 0, false).await?;

        let path = self.output.join("yumark-snapshot.tex");
        self.update(cx, |_, _, cx| {
            view.update(cx, |v, _| v.shot_save_tex(path.clone()))
        })?;
        self.click(cx, "yumark-tex")?;
        self.wait_editor(cx, "save as TeX", |v, _| v.shot_tex_result().is_some())
            .await?;
        let status = self.update(cx, |_, _, cx| {
            view.read(cx).shot_tex_result().map(str::to_owned)
        })?;
        let tex = fs::read_to_string(&path).with_context(|| format!("Export failed {status:?}"))?;
        ensure!(
            tex.contains(r"\begin{document}")
                && tex.contains(sample::TITLE_FRAGMENT)
                && tex.contains(r"\sqrt{2 + 3^{2}")
                && tex.contains(r"\begin{tikzpicture}")
                && !tex.contains("std::"),
            "Unexpected TeX output"
        );
        self.capture(cx, "yumark-tex.png")?;
        // Refocus the real source input after export without opening the formula.
        self.click_paper(cx, at(sample::FIRST_WORD))?;
        self.key(cx, "ctrl-z")?;
        self.yumark_page(cx, 0, false).await?;
        self.wait_editor(cx, "restored formula", |v, cx| {
            !v.shot_paper_spelling() && v.shot_working_source(cx) == text
        })
        .await?;
        for target in [r#"\hello("#, "$$x"] {
            self.click_paper(cx, at(target))?;
            self.yumark_page(cx, 0, false).await?;
            self.wait_editor(cx, target, |v, _| v.shot_paper_spelling())
                .await?;
            self.capture(
                cx,
                if target == "$$x" {
                    "yumark-display.png"
                } else {
                    "yumark-command.png"
                },
            )?;
            self.key(cx, "ctrl-home")?;
            self.yumark_page(cx, 0, false).await?;
            self.wait_editor(cx, "caret outside the expression", |v, _| {
                !v.shot_paper_spelling()
            })
            .await?;
        }
        if drafts {
            // Use a separate document: a page-aware defer is not a TeX
            // expression and cannot be part of the export fixture.
            let with_defer = text.replace("write_article manuscript::get()",
                "my folio() = layout::here().show + \" / \" + layout::pages().show\nwrite_article manuscript::get()")
                + "\n\\defer(sample=\"8 / 8\",html=\"\",folio)\n";
            self.click(cx, "document-source-editor")?;
            self.key(cx, "ctrl-a")?;
            self.paste_editor(cx, &with_defer)?;
            self.key(cx, "ctrl-home")?;
            self.yumark_page(cx, 0, false).await?;
            self.click_paper(cx, with_defer.find("$sqrt").unwrap())?;
            self.yumark_page(cx, 0, false).await?;
            self.click_paper(cx, with_defer.find("3^2").unwrap())?;
            let held = self.update(cx, |_, _, cx| view.read(cx).shot_yumark_revision())?;
            self.paste_editor(cx, fragment)?;
            self.wait_editor(cx, "provisional page with deferred folio", |v, _| {
                v.shot_deferred().is_some_and(|calls| calls > 0)
                    && v.shot_yumark_revision() == held
                    && v.shot_yumark_local().is_none()
                    && v.shot_paper_spelling()
            })
            .await?;
            self.capture(cx, "yumark-deferred-folio.png")?;
            self.key(cx, "ctrl-z")?;
            self.wait_editor(cx, "provisional undo with deferred folio", |v, cx| {
                v.shot_deferred().is_some_and(|calls| calls > 0)
                    && v.shot_yumark_revision() == held
                    && v.shot_working_source(cx) == with_defer
            })
            .await?;
            self.key(cx, "escape")?;
            self.yumark_page(cx, 0, false).await?;
        }
        if let Some(slides) = std::env::var_os("FUZUKUE_SHOT_YUMARK_SLIDES") {
            let slides = fs::read_to_string(slides)?;
            let prose = slides
                .find(sample::SLIDE_OPENING)
                .context("Missing slide body")?;
            let curve = slides.find(r"\curve()").context("Missing placed curve")?;
            self.click(cx, "document-source-editor")?;
            self.key(cx, "ctrl-a")?;
            self.paste_editor(cx, &slides)?;
            self.key(cx, "ctrl-home")?;
            self.yumark_page(cx, 0, false).await?;
            self.click_paper(cx, prose)?;
            let before = self
                .update(cx, |_, _, cx| view.read(cx).shot_paper_hit(curve))?
                .context("Missing curve on the first slide")?;
            self.capture(cx, "yumark-slide.png")?;
            let extra = sample::SLIDE_INSERTION;
            self.paste_editor(cx, extra)?;
            let mut edited = slides.clone();
            edited.insert_str(prose, extra);
            self.wait_editor(cx, "instant text wrapping around a fixed curve", |v, cx| {
                v.shot_working_source(cx) == edited
                    && v.shot_yumark_local().is_some_and(|(_, shift)| shift > 0.)
                    && v.shot_paper_hit(curve) == Some(before)
            })
            .await?;
            self.capture(cx, "yumark-slide-instant.png")?;
            self.yumark_page(cx, 0, false).await?;
            ensure!(
                self.update(cx, |_, _, cx| view.read(cx).shot_paper_hit(curve))? == Some(before),
                "The fixed curve moved after typesetting"
            );
            self.capture(cx, "yumark-slide-final.png")?;
            self.key(cx, "ctrl-z")?;
            self.yumark_page(cx, 0, false).await?;
            self.wait_editor(cx, "restored slide", |v, cx| {
                v.shot_working_source(cx) == slides
            })
            .await?;
            self.verify_paper_mode(cx, &slides, true).await?;
            if std::env::var_os("FUZUKUE_SHOT_TORYO_WORKSPACE").as_deref()
                == Some(std::ffi::OsStr::new("1"))
            {
                self.verify_picture(cx, &slides).await?;
            }
            self.verify_placement(cx, &slides).await?;
            self.verify_steps(cx, &slides).await?;
        }
        Ok(())
    }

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
        ensure!(
            !self.editor_element(cx, "yumark-list")?,
            "An article exposed the slide list"
        );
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
        let draft = title(sample::REVISION);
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
        self.edit_paper(cx).await?;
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
        fs::write(&chapter, sample::CHAPTER)?;
        fs::write(&refs, sample::REFERENCES)?;
        let (header, _) = draft.split_once(r"\contents()").context("Article header")?;
        let manuscript = format!("{header}{}", sample::COMPANION_BODY);
        let previous = self.yumark_page(cx, 0, false).await?;
        replace(cx, &manuscript)?;
        let original = self
            .companion_page(cx, &previous, "new chapter and bibliography", false)
            .await?;
        self.capture(cx, "yumark-companions.png")?;

        self.open_editor_file(cx, "chapter.yu").await?;
        self.wait_editor(cx, "chapter loaded", |view, cx| {
            view.shot_working_source(cx) == sample::CHAPTER
        })
        .await?;
        let edited = sample::CHAPTER.replace(sample::CHAPTER_TITLE, sample::EDITED_TITLE);
        replace(cx, &edited)?;
        let section = self
            .companion_page(cx, &original, "unsaved chapter", false)
            .await?;
        ensure!(fs::read_to_string(&chapter)? == sample::CHAPTER);
        self.select_sidebar_tab(cx, 1).await?;
        self.capture(cx, "yumark-chapter.png")?;

        self.open_editor_file(cx, "refs.bib").await?;
        self.wait_editor(cx, "references loaded", |view, cx| {
            view.shot_working_source(cx) == sample::REFERENCES
        })
        .await?;
        let bib = sample::REFERENCES.replace(sample::REFERENCE_TITLE, sample::DRAFT_TITLE);
        replace(cx, &bib)?;
        let bibliography = self
            .companion_page(cx, &section, "unsaved bibliography", false)
            .await?;
        ensure!(fs::read_to_string(&refs)? == sample::REFERENCES);
        fs::write(
            &refs,
            sample::REFERENCES.replace(sample::REFERENCE_TITLE, sample::EXTERNAL_TITLE),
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
        fs::write(&refs, sample::REFERENCES)?;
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
        fs::write(&chapter, sample::CHAPTER)?;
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
