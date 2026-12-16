use std::{fs, io::Write as _, cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use anyhow::{anyhow, bail, ensure, Context as _, Result};
use gpui_kit::{
    point, px, size, AnyWindowHandle, AppContext as _, AsyncApp, Entity, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent,
    WindowingModes,
};

use super::{attr, Document, Origin, Pane, Viewer};
use gpui_kit::{Context, Point};
use crate::{
    shot::{capture, click, click_at},
    window_options,
};

pub(crate) fn arrow_fixture() -> (Viewer, gpui_kit::ScrollHandle) {
    let text = (1..=80).map(|i| format!("Reading note {i} — Observations and references.\n\n")).collect();
    let mut viewer = Viewer::from_source("notes.md".into(), px(0.), text);
    viewer.read_only = true;
    let scroll = viewer.body.clone();
    (viewer, scroll)
}

pub(crate) fn run(path: PathBuf, output: PathBuf) -> Result<()> {
    let corpus = if path.is_dir() {
        Some(corpus_paths(&path)?)
    } else {
        None
    };
    let viewer = Viewer::open(corpus.as_ref().map_or(path, |files| files[0].clone()))?;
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
                let outcome = if let Some(files) = corpus {
                    runner.capture_corpus(files, cx).await
                } else {
                    match runner.read(cx, |view| view.document.reader().is_some()) {
                        Ok(true) => runner.verify_reader(cx).await,
                        Ok(false) => runner.verify(cx).await,
                        Err(error) => Err(error),
                    }
                };
                *completed.borrow_mut() = Some(outcome);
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

fn corpus_paths(dir: &std::path::Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.path().extension().is_some_and(|ext| ext == "md")
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    ensure!(!paths.is_empty(), "Expected Markdown documents in the reader corpus");
    Ok(paths)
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

    async fn capture_corpus(&self, files: Vec<PathBuf>, cx: &mut AsyncApp) -> Result<()> {
        for path in files {
            let source = fs::read(&path)?;
            let stem = path.file_stem().and_then(|stem| stem.to_str()).context("Invalid corpus file name")?;
            let viewer = Viewer::open(path.clone())?;
            ensure!(viewer.study.is_some() || viewer.document.reader().is_some(), "Expected a reader in {stem}");
            ensure!(viewer.document.diagnostics.is_empty(), "Reader parse errors in {stem}: {}", viewer.document.diagnostics.len());
            let assets: std::collections::BTreeSet<_> = viewer
                .document
                .elements()
                .into_iter()
                .filter(|element| element.name == "figure")
                .filter_map(|element| attr(element, "src"))
                .filter(|src| super::figures::relative_reader_path(src)
                    && super::figures::fixture_path(&path, src).is_some())
                .map(str::to_owned)
                .collect();
            cx.update_window(self.handle, |_, window, cx| self.view.update(cx, |current, cx| {
                current.release_study_pdf(window, cx);
                *current = viewer;
                for source in &assets {
                    current.load_figure(source.clone(), window, cx);
                }
                cx.notify();
            }))?;
            for source in &assets {
                self.wait(cx, source, |view| matches!(
                    view.figures.get(source),
                    Some(super::figures::Figure::Ready(_) | super::figures::Figure::Unavailable)
                )).await?;
                ensure!(
                    self.read(cx, |view| matches!(view.figures.get(source), Some(super::figures::Figure::Ready(_))))?,
                    "Could not decode {source} in {stem}"
                );
            }
            eprintln!("{stem}: decoded {} supplied figure assets", assets.len());

            for (layout, width) in [("wide", 1440.), ("narrow", 420.)] {
                cx.update_window(self.handle, |_, window, _| window.resize(size(px(width), px(900.))))?;
                self.wait(cx, "corpus viewport", |view| {
                    if let Some(study) = &view.study {
                        return study.panes_ready(layout == "wide");
                    }
                    let actual = view.body.bounds().size.width;
                    actual > px(0.) && (actual > px(900.)) == (layout == "wide")
                }).await?;
                self.wait(cx, "visible corpus figures", |view| {
                    view.visible_figures().iter().all(|path| matches!(
                        view.figures.get(path),
                        Some(super::figures::Figure::Ready(_) | super::figures::Figure::Unavailable)
                    ))
                }).await?;
                if self.read(cx, |view| view.study.is_some())? {
                    cx.update_window(self.handle, |_, window, _| {
                        ensure!(window.shot_element_bounds("study-edit-export").is_some(),
                            "Missing study export action in {layout} layout");
                        Ok::<_, anyhow::Error>(())
                    })??;
                }
                capture(cx, self.handle, &self.output.join(format!("{stem}-{layout}.png")))?;
                if self.read(cx, Viewer::reader_review_toolbar)? {
                    self.verify_review_focus(cx, &stem, layout).await?;
                }
            }

            if stem == "garden-pdf.study" {
                self.capture_study_pdf(cx, stem).await?;
            }
            ensure!(fs::read(&path)? == source, "Reader modified {stem}");
        }
        Ok(())
    }

    async fn capture_study_pdf(&self, cx: &mut AsyncApp, stem: &str) -> Result<()> {
        cx.update_window(self.handle, |_, window, _| window.resize(size(px(1440.), px(900.))))?;
        click(cx, self.handle, "study-follow")?;
        click(cx, self.handle, "study-contents")?;
        click(cx, self.handle, "study-section-1")?;
        self.wait_study_page(cx, 1, true).await?;
        capture(cx, self.handle, &self.output.join(format!("{stem}-pdf-wide.png")))?;

        cx.update_window(self.handle, |_, _, cx| {
            let pdf = self.view.read(cx).shot_study_pdf(cx).context("Missing native PDF pane")?;
            pdf.update(cx, |pdf, cx| pdf.go_to_page(0, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait_study_page(cx, 0, false).await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let pdf = self.view.read(cx).shot_study_pdf(cx).context("Missing native PDF pane")?;
            let bounds = pdf.read(cx).page_screen_bounds(0, (0., 0., 1., 1.))
                .context("Missing first page bounds")?;
            click_at(window, cx, bounds.origin + point(px(24.), px(64.)));
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait(cx, "PDF click to follow the first lesson", |view| view.shot_study_section("dawn")).await?;

        cx.update_window(self.handle, |_, window, _| window.resize(size(px(420.), px(900.))))?;
        self.wait_study_page(cx, 0, false).await?;
        capture(cx, self.handle, &self.output.join(format!("{stem}-pdf-narrow.png")))?;
        click(cx, self.handle, "study-contents")?;
        click(cx, self.handle, "study-section-2")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("study-pdf-unavailable").is_some(), "Missing PDF fallback");
            Ok::<_, anyhow::Error>(())
        })??;
        capture(cx, self.handle, &self.output.join(format!("{stem}-pdf-missing.png")))?;
        Ok(())
    }

    async fn wait_study_page(&self, cx: &mut AsyncApp, page: usize, quote: bool) -> Result<()> {
        for _ in 0..80 {
            if cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                self.view.read(cx).shot_study_pdf(cx).is_some_and(|pdf| {
                    let pdf = pdf.read(cx);
                    pdf.page_ready(page) && pdf.reading_position().is_some_and(|position| {
                        position.page == page && (!quote || position.y > 0.15)
                    })
                })
            })? {
                return Ok(());
            }
            smol::Timer::after(Duration::from_millis(25)).await;
        }
        bail!("Timed out waiting for study PDF page {}", page + 1);
    }

    async fn verify_review_focus(&self, cx: &mut AsyncApp, stem: &str, layout: &str) -> Result<()> {
        let closed = self.focus_sequence(cx)?;
        click(cx, self.handle, "rich-reader-outline-toggle")?;
        let outline = self.focus_sequence(cx)?;
        let expected_outline_stops = self.read(cx, |view| {
            let views = view.document.reader().unwrap().children.iter()
                .find(|element| element.name == "views")
                .map_or(0, |views| views.children.iter().filter(|view| view.name == "view").count());
            views + view.reader_outline().len()
        })?;
        ensure!(
            outline.len() == closed.len() + expected_outline_stops,
            "TOC inserted {} stops instead of {expected_outline_stops}",
            outline.len().abs_diff(closed.len())
        );
        ensure!(
            outline.iter().take(9).eq(closed.iter().take(9))
                && outline.iter().skip(9 + expected_outline_stops).eq(closed.iter().skip(9)),
            "Opening the TOC changed the order of the existing stops"
        );
        click(cx, self.handle, "rich-reader-outline-toggle")?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let reader = view.document.reader().unwrap();
            let paragraph = view.document.parts(reader.content_range.clone(), &reader.children)
                .into_iter()
                .find_map(|part| match part {
                    super::Part::Markdown(range) if !view.document.source[range.clone()].trim().is_empty() => Some(range.start),
                    _ => None,
                }).context("Review reader needs an introductory paragraph")?;
            let block = view.geometry.borrow().blocks[&paragraph].1;
            let start = point(block.left() + px(1.), block.top() + px(12.));
            let end = start + point(px(135.), px(0.));
            Self::drag_selection(window, cx, start, end);
            Ok::<_, anyhow::Error>(())
        })??;
        click(cx, self.handle, "reader-add-comment")?;
        click(cx, self.handle, "reader-save-comment")?;
        let comment = self.focus_sequence(cx)?;
        ensure!(
            comment.len() == closed.len() + 3 && comment.starts_with(&closed),
            "With one comment, Delete, Clear all, and Close should follow the closed reader stops"
        );
        eprintln!(
            "{stem} {layout}: forward and reverse focus agree, closed/TOC/comment {}/{}/{} (browser 374/402/377)",
            closed.len(), outline.len(), comment.len()
        );
        click(cx, self.handle, "reader-delete-comment-0")?;
        click(cx, self.handle, "reader-close-comments")?;
        Ok(())
    }

    fn focus_sequence(&self, cx: &mut AsyncApp) -> Result<Vec<gpui_kit::FocusHandle>> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.blur(cx);
            let mut forward = Vec::new();
            loop {
                window.focus_next(cx);
                let focus = window.focused(cx).context("Reader has no Tab stop")?;
                if forward.contains(&focus) {
                    ensure!(forward.first() == Some(&focus), "Tab cycled before returning to the first stop");
                    break;
                }
                forward.push(focus);
            }
            window.blur(cx);
            for expected in forward.iter().rev() {
                window.focus_prev(cx);
                ensure!(window.focused(cx).as_ref() == Some(expected), "Shift+Tab did not reverse Tab order");
            }
            window.blur(cx);
            Ok(forward)
        })?
    }

    async fn verify_reader(&self, cx: &mut AsyncApp) -> Result<()> {
        let (path, disclosure) = self.read(cx, |view| {
            let key = view.document.by_id("proof-details").unwrap().range.start;
            (view.path.clone(), format!("reader-details-{key}"))
        })?;
        let before = fs::read(&path)?;
        ensure!(
            self.read(cx, |view| !view.is_editable_text())?,
            "Reader permits editing"
        );
        self.wait(cx, "reader body and collapsed proof", |view| {
            bounds(view, "overview").is_some() && bounds(view, "expansion").is_none()
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-reader-wide.png"))?;

        click(cx, self.handle, "reader-outline-proof")?;
        self.wait(cx, "outline jump to proof", |view| {
            reader_target_visible(view, "proof") && view.body.offset().y < px(0.)
        })
        .await?;
        click(cx, self.handle, &disclosure)?;
        self.wait(cx, "expanded proof", |view| {
            bounds(view, "expansion").is_some()
        })
        .await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(
                window.shot_element_bounds("edit-expansion").is_none(),
                "Reader exposed a block editor"
            );
            Ok::<_, anyhow::Error>(())
        })??;
        capture(cx, self.handle, &self.output.join("rich-reader-proof.png"))?;
        click(cx, self.handle, &disclosure)?;
        self.wait(cx, "collapsed proof", |view| {
            bounds(view, "expansion").is_none()
        })
        .await?;
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "return to start", |view| view.body.offset().y == px(0.))
            .await?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let link = view.document.by_id("proof-link").unwrap();
            let text = view.geometry.borrow().blocks[&link.content_range.start].1;
            click_at(window, cx, text.origin + point(px(28.), px(9.)));
        })?;
        self.wait(cx, "link reveals a hidden proof step", |view| {
            reader_target_visible(view, "expansion")
        })
        .await?;
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "return restores disclosure and scroll", |view| {
            bounds(view, "expansion").is_none() && view.body.offset().y == px(0.)
        })
        .await?;

        cx.update_window(self.handle, |_, window, _| {
            window.resize(size(px(420.), px(900.)));
        })?;
        self.wait(cx, "narrow reader layout", |view| {
            view.body.bounds().size.width <= px(420.)
        })
        .await?;
        cx.update_window(self.handle, |_, window, cx| {
            let focus = self.view.read(cx).outline_focus.clone().unwrap();
            focus.focus(window, cx);
            window.draw(cx).clear(cx);
            let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
            window.dispatch_event(
                PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            window.dispatch_event(PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }), cx);
        })?;
        self.wait(cx, "keyboard opens compact outline", |view| {
            view.outline_open
        })
        .await?;
        capture(cx, self.handle, &self.output.join("rich-reader-narrow.png"))?;
        click(cx, self.handle, "reader-outline-appendix")?;
        self.wait(cx, "compact outline closes after jump", |view| {
            !view.outline_open && reader_target_visible(view, "appendix")
        })
        .await?;
        let returned_focus = cx.update_window(self.handle, |_, window, cx| {
            self.view
                .read(cx)
                .outline_focus
                .as_ref()
                .unwrap()
                .is_focused(window)
        })?;
        ensure!(
            returned_focus,
            "Compact outline did not restore focus after a jump"
        );
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "return before testing the filters", |view| {
            view.body.offset().y == px(0.)
        })
        .await?;
        let (filter, last_filter, clear, view_link, panel) = self.read(cx, |view| {
            let elements = view.document.elements();
            let filter = elements
                .iter()
                .find(|e| attr(e, "tag") == Some("statement"))
                .unwrap();
            let filters = elements.iter().find(|e| e.name == "filters").unwrap();
            let sibling = elements
                .iter()
                .find(|e| attr(e, "target") == Some("reader-linked.md#extra-example"))
                .unwrap();
            (
                format!("reader-filter-{}", filter.range.start),
                format!(
                    "reader-filter-{}",
                    filters.children.last().unwrap().range.start
                ),
                format!("reader-filter-clear-{}", filters.range.start),
                format!("reader-view-{}", sibling.range.start),
                filters.range.start,
            )
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let body = self.view.read(cx).body.clone();
            let viewport = body.bounds();
            let button = window
                .shot_element_bounds(filter.as_str())
                .context("Long filter label is missing")?;
            ensure!(
                button.right() <= viewport.right(),
                "Long filter button overflows the reading pane"
            );
            ensure!(
                button.size.height > px(24.),
                "Long filter button did not wrap its label"
            );
            let before = body.offset();
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: viewport.center(),
                    delta: ScrollDelta::Pixels(point(px(-400.), px(0.))),
                    ..Default::default()
                }),
                cx,
            );
            window.draw(cx).clear(cx);
            ensure!(
                body.offset() == before,
                "A horizontal gesture moved the reading pane"
            );
            Ok::<_, anyhow::Error>(())
        })??;
        self.tab_to(cx, &filter)?;
        self.key(cx, "tab")?;
        ensure!(
            self.control_focused(cx, &last_filter)?,
            "Tab skipped the last tag"
        );
        self.key(cx, "shift-tab")?;
        ensure!(
            self.control_focused(cx, &filter)?,
            "Shift+Tab skipped the first tag"
        );
        self.key(cx, "enter")?;
        self.wait(cx, "filter hides the example", |view| {
            view.reader_filters.contains("statement") && bounds(view, "appendix").is_none()
        })
        .await?;
        capture(
            cx,
            self.handle,
            &self.output.join("rich-reader-narrow-tag-focus.png"),
        )?;
        self.key(cx, "tab")?;
        self.key(cx, "tab")?;
        ensure!(self.control_focused(cx, &clear)?, "Tab skipped Clear");
        self.key(cx, "space")?;
        self.wait(cx, "clear restores the example", |view| {
            bounds(view, "appendix").is_some()
        })
        .await?;
        click(cx, self.handle, &filter)?;
        ensure!(
            self.read(cx, |view| view.reader_filters.contains("statement"))?,
            "Mouse did not select the tag"
        );
        click(cx, self.handle, &filter)?;
        ensure!(
            self.read(cx, |view| view.reader_filters.is_empty())?,
            "Mouse did not deselect the tag"
        );

        let edit = format!("reader-comparison-edit-{panel}");
        let all = format!("reader-comparison-all-{panel}");
        let cancel = format!("reader-comparison-cancel-{panel}");
        let show = format!("reader-comparison-show-{panel}");
        click(cx, self.handle, &edit)?;
        click(cx, self.handle, &all)?;
        click(cx, self.handle, &last_filter)?;
        ensure!(
            self.read(cx, |view| bounds(view, "appendix").is_some())?,
            "Draft changed the displayed list"
        );
        capture(
            cx,
            self.handle,
            &self.output.join("rich-reader-narrow-comparison-edit.png"),
        )?;
        click(cx, self.handle, &edit)?;
        self.wait(cx, "saved comparison filters the list", |view| {
            view.comparison.enabled && bounds(view, "appendix").is_none()
        })
        .await?;
        click(cx, self.handle, &edit)?;
        click(cx, self.handle, &all)?;
        click(cx, self.handle, &cancel)?;
        ensure!(
            self.read(cx, |view| view.comparison.enabled
                && bounds(view, "appendix").is_none())?,
            "Cancel changed the saved comparison"
        );
        click(cx, self.handle, &show)?;
        self.wait(cx, "hide comparison restores the list", |view| {
            bounds(view, "appendix").is_some()
        })
        .await?;

        click(cx, self.handle, "reader-font-size")?;
        click(cx, self.handle, "reader-width")?;
        click(cx, self.handle, "reader-paper")?;
        click(cx, self.handle, "reader-fold-all")?;
        self.wait(cx, "open all reveals the proof", |view| {
            bounds(view, "expansion").is_some()
        })
        .await?;
        click(cx, self.handle, "reader-fold-all")?;
        self.wait(cx, "close all hides the proof", |view| {
            bounds(view, "expansion").is_none()
        })
        .await?;

        self.tab_to(cx, &view_link)?;
        self.key(cx, "space")?;
        ensure!(
            self.read(cx, |view| view.origin.is_none())?,
            "Space activated a view link"
        );
        let source_offset = self.read(cx, |view| view.body.offset())?;
        self.key(cx, "enter")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let view = self.view.read(cx);
            let Some(Origin::Remote(sibling)) = view.origin.as_ref() else {
                bail!("View link did not open the linked document");
            };
            let sibling = sibling.read(cx);
            ensure!(
                sibling.selected.as_deref() == Some("extra-example"),
                "Linked view did not select the fragment"
            );
            ensure!(
                bounds(sibling, "extra-example").is_some(),
                "Linked view did not reveal the fragment"
            );
            Ok::<_, anyhow::Error>(())
        })??;
        self.key(cx, "alt-left")?;
        self.wait(cx, "return to the source document", |view| {
            view.origin.is_none() && view.body.offset() == source_offset
        })
        .await?;
        ensure!(
            self.control_focused(cx, &view_link)?,
            "Back after a linked view lost the link's focus"
        );
        cx.update_window(self.handle, |_, window, cx| {
            self.view.update(cx, |view, cx| {
                view.open_reader_target("missing.html#proof", 0, window, cx);
            });
        })?;
        ensure!(
            self.read(cx, |view| view.notice.as_deref().is_some_and(|notice| {
                notice.contains("missing.html#proof")
            }))?,
            "Unavailable HTML reference lost its destination"
        );
        ensure!(
            fs::read(path)? == before,
            "Reader interactions changed the fixture"
        );
        self.verify_reader_nodes(cx).await?;
        self.verify_reader_selection(cx).await
    }

    async fn verify_reader_selection(&self, cx: &mut AsyncApp) -> Result<()> {
        const SOURCE: &str = r#"<fuzukue:reader title="Proof and code" controls="review" width="wide">

<fuzukue:markdown id="links">
[**First** differently styled link](#example)[Separate link](#example) · [Second](#following)
</fuzukue:markdown>

<fuzukue:markdown id="example">
Corresponding code (3–8 lines)

```
let first = 1; // first line
let second = first + 1;
```
</fuzukue:markdown>

<fuzukue:section id="following" title="Following explanation">
Continue the proof with the next step.
</fuzukue:section>

</fuzukue:reader>
"#;
        cx.update_window(self.handle, |_, window, cx| {
            window.resize(size(px(1000.), px(900.)));
            self.view.update(cx, |view, cx| {
                *view = Viewer::from_source(view.path.clone(), px(0.), SOURCE.to_owned());
                view.focus_reader(window, cx);
                cx.notify();
            });
        })?;
        self.wait(cx, "proof and code fixture", |view| bounds(view, "example").is_some()).await?;
        let second = cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.blur(cx);
            for _ in 0..10 {
                window.focus_next(cx);
            }
            let first = window.focused(cx).context("Formatted Markdown link could not be focused")?;
            window.focus_next(cx);
            let adjacent = window.focused(cx).context("Adjacent Markdown link could not be focused")?;
            ensure!(adjacent != first, "Two links to the same target shared a Tab stop");
            window.focus_next(cx);
            let second = window.focused(cx).context("Following Markdown link could not be focused")?;
            ensure!(second != first, "Adjacent Markdown links shared a Tab stop");
            window.focus_prev(cx);
            ensure!(window.focused(cx).as_ref() == Some(&adjacent), "Shift+Tab did not return to the adjacent Markdown link");
            window.focus_next(cx);
            Ok::<_, anyhow::Error>(second)
        })??;
        self.key(cx, "space")?;
        ensure!(self.read(cx, |view| view.selected.is_none())?, "Space activated a Markdown link");
        self.key(cx, "enter")?;
        ensure!(self.read(cx, |view| view.selected.as_deref() == Some("following"))?, "Enter did not activate the second Markdown link");
        self.key(cx, "alt-left")?;
        ensure!(cx.update_window(self.handle, |_, window, cx| window.focused(cx).as_ref() == Some(&second))?,
            "Back did not restore the Markdown link focus");

        let expected = cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let (_, block) = bounds(self.view.read(cx), "example").context("Missing example bounds")?;
            let from = point(block.left() + px(1.), block.top() + px(10.));
            let to = point(block.left() + px(250.), block.bottom() - px(17.));
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("sentinel".into()));
            Self::drag_selection(window, cx, from, to);
            let selected = gpui_kit::base::TextSelection::clipboard_text(window, cx);
            ensure!(selected.contains("Corresponding code (3–8 lines)"), "Selection lost the heading: {selected:?}");
            ensure!(selected.contains("let first = 1; // first line\nlet second = first + 1;"),
                "Selection lost code or its comment: {selected:?}");
            Ok::<_, anyhow::Error>(selected)
        })??;
        self.key(cx, "ctrl-c")?;
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        ensure!(copied.as_deref() == Some(expected.as_str()), "Clipboard mismatch: {copied:?} ≠ {expected:?}");

        click(cx, self.handle, "reader-add-comment")?;
        click(cx, self.handle, "reader-save-comment")?;
        click(cx, self.handle, "reader-copy-comments")?;
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        ensure!(copied.is_some_and(|text| text.starts_with("Proof and code\n「Corresponding code (3–8 lines)")
            && text.contains("let first = 1; // first line let second = first + 1;")), "Comment copy lost the selected quotation");
        click(cx, self.handle, "reader-delete-comment-0")?;
        click(cx, self.handle, "reader-close-comments")?;
        Ok(())
    }

    fn drag_selection(
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::App,
        from: Point<gpui_kit::Pixels>,
        to: Point<gpui_kit::Pixels>,
    ) {
        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            click_count: 1,
            ..Default::default()
        }), cx);
        window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        }), cx);
        window.draw(cx).clear(cx);
        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            click_count: 1,
            ..Default::default()
        }), cx);
        window.draw(cx).clear(cx);
    }

    fn key(&self, cx: &mut AsyncApp, key: &'static str) -> Result<()> {
        let keystroke = gpui_kit::Keystroke::parse(key).expect("valid fixture key");
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_event(
                PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            window.dispatch_event(PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }), cx);
        })?;
        Ok(())
    }

    fn control_focused(&self, cx: &mut AsyncApp, id: &str) -> Result<bool> {
        Ok(cx.update_window(self.handle, |_, window, cx| {
            self.view
                .read(cx)
                .reader_control_focus
                .borrow()
                .get(id)
                .is_some_and(|focus| focus.handle.is_focused(window))
        })?)
    }

    fn tab_to(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        for _ in 0..32 {
            if self.control_focused(cx, id)? {
                return Ok(());
            }
            self.key(cx, "tab")?;
        }
        bail!("Could not reach {id} with Tab")
    }

    async fn verify_reader_nodes(&self, cx: &mut AsyncApp) -> Result<()> {
        let source = r##"<fuzukue:reader title="Reading a directed graph">
<fuzukue:views>
<fuzukue:view label="Read the proof" target="#argument" />
</fuzukue:views>
<fuzukue:section id="graph" title="The graph">
<fuzukue:mechanism id="diagram" title="Endpoints">
<fuzukue:node id="start" label="Start" />
<fuzukue:node id="end" label="End" />
<fuzukue:edge id="arrow" from="start" to="end" evidence="supported" />
</fuzukue:mechanism>
</fuzukue:section>
<fuzukue:details id="proof" title="Proof">
<fuzukue:markdown id="argument">
A directed edge has a start and an end.
</fuzukue:markdown>
</fuzukue:details>
</fuzukue:reader>
"##;
        let source = source.replace(
            "A directed edge has a start and an end.",
            &"A directed edge has a start and an end.\n\n".repeat(45),
        );
        cx.update_window(self.handle, |_, window, cx| {
            window.blur(cx);
            self.view.update(cx, |view, cx| {
                *view = Viewer::from_source(view.path.clone(), view.horizontal_inset, source);
                cx.notify();
            });
        })?;
        self.wait(cx, "structured diagram", |view| {
            bounds(view, "diagram").is_some()
        })
        .await?;
        click(cx, self.handle, "diagram-highlight-start")?;
        click(cx, self.handle, "diagram-highlight-end")?;
        ensure!(
            self.read(cx, |view| view.highlighted_nodes.len() == 2)?,
            "Selecting the second node cleared the first"
        );
        click(cx, self.handle, "diagram-highlight-start")?;
        ensure!(
            self.read(cx, |view| view.highlighted_nodes.len() == 1
                && view.highlighted_nodes.contains("end"))?,
            "Deselecting the first node changed another node's highlight"
        );
        capture(
            cx,
            self.handle,
            &self.output.join("rich-reader-narrow-node-highlight.png"),
        )?;

        let link = self.read(cx, |view| {
            let key = view
                .document
                .elements()
                .into_iter()
                .find(|element| element.name == "view")
                .unwrap()
                .range
                .start;
            format!("reader-view-{key}")
        })?;
        click(cx, self.handle, &link)?;
        self.wait(cx, "same-document link opens hidden proof", |view| {
            reader_target_visible(view, "argument") && view.body.offset().y < px(0.)
        })
        .await?;
        click(cx, self.handle, "rich-back")?;
        self.wait(cx, "same-document Back restores the origin", |view| {
            view.body.offset().y == px(0.) && bounds(view, "argument").is_none()
        })
        .await?;
        ensure!(
            self.control_focused(cx, &link)?,
            "Same-document Back lost the link's focus"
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

fn reader_target_visible(view: &Viewer, id: &str) -> bool {
    view.pending_jump.is_none()
        && view.selected.as_deref() == Some(id)
        && bounds(view, id).is_some_and(|(pane, target)| {
            let viewport = view.scroll(pane).bounds();
            target.top() >= viewport.top() && target.top() < viewport.bottom()
        })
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

impl Viewer {
    fn open(path: PathBuf) -> Result<Self> {
        let path = path.canonicalize()?;
        let source = fs::read_to_string(&path)?;
        Ok(Self::from_source(path, px(0.), source))
    }

    pub(super) fn save_fixture(&mut self, replace: impl FnOnce(&Document) -> Result<String, String>) -> Result<()> {
        let disk_source = fs::read_to_string(&self.path)?;
        let disk_document;
        let current = if let Some(base) = self
            .workspace
            .as_ref()
            .and_then(|work| work.draft_base.as_ref())
        {
            ensure!(*base == disk_source, "The file changed on disk");
            &self.document
        } else {
            disk_document = Document::parse(disk_source.clone());
            &disk_document
        };
        let updated = replace(current).map_err(|message| anyhow!(message))?;
        let parent = self
            .path
            .parent()
            .context("Document has no parent directory")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.as_file()
            .set_permissions(fs::metadata(&self.path)?.permissions())?;
        file.write_all(updated.as_bytes())?;
        file.as_file().sync_all()?;
        ensure!(
            fs::read_to_string(&self.path)? == disk_source,
            "The file changed while saving"
        );
        file.persist(&self.path).context("Saving document")?;
        if let Some(workspace) = &mut self.workspace {
            workspace.draft_base = None;
        }
        self.update_document(updated);
        Ok(())
    }

    pub(super) fn save_fixture_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let id = edit.id.clone();
        let expected = edit.expected.clone();
        let replacement = edit.replacement(cx);
        let mut conflict = None;
        let saved = self.save_fixture(|document| {
            if let Some(element) = document.by_id(&id) {
                let current = element.raw(&document.source);
                if current != expected {
                    conflict = Some(
                        similar::TextDiff::from_lines(expected.as_str(), current)
                            .unified_diff()
                            .header("Opened block", "On disk")
                            .to_string(),
                    );
                }
            }
            document.replace(&id, &expected, &replacement)
        });
        if let Some(edit) = &mut self.edit {
            edit.conflict = conflict;
        }
        self.notice = match saved {
            Ok(()) => {
                self.edit = None;
                Some(format!("Saved #{id}"))
            }
            Err(error) => Some(error.to_string()),
        };
        cx.notify();
    }

    pub(super) fn open_fixture_origin(&mut self, origin: &str, cx: &mut Context<Self>) {
        match self.load_fixture_origin(origin, cx) {
            Ok(origin) => {
                self.origin = Some(origin);
                self.origin_scroll.set_offset(Point::default());
                self.notice = None;
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        cx.notify();
    }

    fn load_fixture_origin(&self, origin: &str, cx: &mut Context<Self>) -> Result<Origin> {
        let (file, fragment) = origin.split_once('#').unwrap_or((origin, ""));
        let file = self.path.with_file_name(file);
        ensure!(file.is_file(), "Original is unavailable: {origin}");
        if gpui_pdf::is_pdf(&file.to_string_lossy()) {
            let page = fragment
                .strip_prefix("page=")
                .and_then(|page| page.parse::<usize>().ok());
            return Ok(Origin::Pdf(cx.new(|cx| {
                let mut pdf = gpui_pdf::PdfView::new(
                    file,
                    Rc::new(gpui_pdf::PdfStyle::default),
                    Rc::new(|| 1.),
                    cx,
                );
                if let Some(page) = page {
                    pdf.restore_reading_position(
                        gpui_pdf::ReadingPosition {
                            page: page.saturating_sub(1),
                            x: 0.,
                            y: 0.,
                            zoom: None,
                            fit_page: false,
                        },
                        cx,
                    );
                }
                pdf
            })));
        }
        let text = fs::read_to_string(file)?;
        let text = super::original_lines(origin, text);
        Ok(Origin::Text {
            name: origin.into(),
            text,
        })
    }

}
