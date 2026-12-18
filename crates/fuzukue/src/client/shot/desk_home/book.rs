//! A book author uses the same desk, file picker and editor as the other projects.
use super::*;

pub(super) const BOOK: &str = "Field Guide";
const REFERENCE: &str = "Averages.pdf";
const REFERENCE_POSITION: gpui_pdf::ReadingPosition = gpui_pdf::ReadingPosition {
    y: 0.27,
    zoom: Some(1.6),
    ..PAPER_POSITION
};

pub(super) struct Chapter {
    part: &'static str,
    original: &'static str,
    line: usize,
    addition: &'static str,
}

pub(super) const FIRST: Chapter = Chapter {
    part: "Part 01",
    original: "# Tides\n\nWalk the shore at dawn.\n\nRead the gauge.\n\nPack the field kit.\n",
    line: 5,
    addition: " Mark the water’s edge.",
};
pub(super) const SECOND: Chapter = Chapter {
    part: "Part 02",
    original: "# The notebook\n\nBring the records back to camp.\n\n## Comparing days\n\n\
               Copy both readings.\n\nCalculate the mean.\n\nCheck the dates.\n",
    line: 9,
    addition: " Compare it with yesterday’s mean.",
};

impl Chapter {
    pub(super) fn path(&self, dir: &Path) -> PathBuf {
        dir.join(BOOK).join(self.part).join("Drafts/Chapter.md")
    }

    pub(super) fn edited(&self) -> (String, usize) {
        let mut text = self.original.to_owned();
        let at = text.match_indices('\n').nth(self.line - 1).unwrap().0;
        text.insert_str(at, self.addition);
        (text, at + self.addition.len())
    }
}

impl Runner {
    pub(super) fn prepare_chapters(dir: &Path) -> Result<()> {
        for chapter in [&FIRST, &SECOND] {
            let path = chapter.path(dir);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, chapter.original)?;
        }
        Ok(())
    }

    pub(super) async fn pin_chapters(&self, cx: &mut AsyncApp) -> Result<()> {
        for chapter in [&FIRST, &SECOND] {
            self.desk_enter_folder(cx, chapter.part).await?;
            self.desk_enter_folder(cx, "Drafts").await?;
            self.desk_pin_file(cx, "Chapter.md").await?;
            self.click(cx, "files-main-back")?;
            self.wait_visible(cx, "files-main-row-Drafts").await?;
            self.click(cx, "files-main-back")?;
        }
        Ok(())
    }

    pub(super) async fn write_book(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        Self::prepare_chapters(dir)?;
        fs::write(dir.join(BOOK).join(REFERENCE), MANUSCRIPT_PDF)?;

        // Use temporary pins to open each file. Only actual edits and reading
        // should remain in history after these pins and the chapter tabs go away.
        let base = self.update(cx, |v, _, _| v.research.resources().len())?;
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.desk_enter_folder(cx, BOOK).await?;
        self.desk_pin_file(cx, REFERENCE).await?;
        self.pin_chapters(cx).await?;
        self.click(cx, "research-tab")?;
        ensure!(self.update(cx, |v, _, _| v.research.recent().is_empty())?);

        self.edit_chapter(cx, dir, &FIRST, base + 1).await?;
        self.click(cx, "research-tab")?;
        self.desk_open(cx, base).await?;
        self.wait_editor(cx, "book reference", |v, cx| {
            v.remote_pdf().is_some_and(|p| p.read(cx).page_ready(0))
        })
        .await?;
        self.set_pdf_anchor(cx, REFERENCE_POSITION).await?;
        self.click(cx, "research-tab")?;

        self.edit_chapter(cx, dir, &SECOND, base + 2).await?;
        self.save_chapter(cx, dir, &SECOND).await?;
        ensure!(fs::read_to_string(FIRST.path(dir))? == FIRST.original);
        self.desk_open(cx, base + 1).await?;
        self.check_chapter(cx, dir, &FIRST, true).await?;
        self.save_chapter(cx, dir, &FIRST).await?;

        for index in (base..base + 3).rev() {
            let id = format!("desk-remove-{index}");
            self.scroll_area_to(cx, "desk-home", &[&id])?;
            self.click(cx, &id)?;
        }
        for chapter in [&FIRST, &SECOND] {
            self.close_project_tab(cx, &chapter.path(dir)).await?;
        }
        self.check_book_history(cx, dir)
    }

    pub(super) async fn edit_chapter(
        &self,
        cx: &mut AsyncApp,
        dir: &Path,
        chapter: &Chapter,
        pin: usize,
    ) -> Result<()> {
        self.desk_text(cx, pin, &chapter.path(dir)).await?;
        self.click(cx, "toggle-document-source")?;
        self.end_of_source_line(cx, chapter.line).await?;
        self.paste_editor(cx, chapter.addition)?;
        self.check_chapter(cx, dir, chapter, true).await
    }

    async fn save_chapter(&self, cx: &mut AsyncApp, dir: &Path, chapter: &Chapter) -> Result<()> {
        self.click(cx, "save-document-source")?;
        self.check_chapter(cx, dir, chapter, false).await?;
        ensure!(fs::read_to_string(chapter.path(dir))? == chapter.edited().0);
        self.click(cx, "research-tab")
    }

    pub(super) async fn check_chapter(
        &self,
        cx: &mut AsyncApp,
        dir: &Path,
        chapter: &Chapter,
        dirty: bool,
    ) -> Result<()> {
        let (text, caret) = chapter.edited();
        self.wait_editor(
            cx,
            &format!(
                "{} line {} byte {caret}, dirty={dirty}",
                chapter.part, chapter.line
            ),
            |v, cx| {
                !v.saving()
                    && v.has_unsaved_changes(cx) == dirty
                    && v.shot_source_input().is_some_and(|input| {
                        let state = input.read(cx);
                        state.text() == text.as_str() && state.cursor() == caret
                    })
            },
        )
        .await?;
        let index = self.project_tab(cx, &chapter.path(dir))?;
        ensure!(self.update(cx, |v, _, _| !v.research.active
            && v.active_tab == Some(index))?);
        Ok(())
    }

    fn check_book_history(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        self.update(cx, |v, _, _| {
            let items = v.research.recent();
            let expected = [
                (FIRST.path(dir), true),
                (SECOND.path(dir), true),
                (dir.join(BOOK).join(REFERENCE), false),
            ];
            ensure!(items.len() == expected.len());
            for (item, (path, writing)) in items.iter().zip(expected) {
                ensure!(
                    item.writing == writing
                        && matches!(&item.resource,
                    Resource::File { file } if Path::new(&file.locator.relative_path) == path),
                    "Unexpected book history at {}",
                    path.display()
                );
            }
            let metadata = serde_json::to_string(items)?;
            for chapter in [&FIRST, &SECOND] {
                ensure!(!metadata.contains(chapter.addition));
            }
            Ok(())
        })?
    }

    pub(super) async fn resume_book(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        self.check_book_history(cx, dir)?;
        self.capture_home(cx, "book").await?;
        // Reopen in reverse order. The first row stays put when its sibling
        // moves out of Recently edited and into Work in progress.
        self.click(cx, "desk-open-writing-1")?;
        self.check_chapter(cx, dir, &SECOND, false).await?;
        let reference = self.project_tab(cx, &dir.join(BOOK).join(REFERENCE))?;
        self.update(cx, |v, w, cx| v.activate_tab(reference, w, cx))?;
        self.check_pdf_anchor(cx, REFERENCE_POSITION).await?;
        self.click(cx, "research-tab")?;
        self.click(cx, "desk-open-writing-0")?;
        self.check_chapter(cx, dir, &FIRST, false).await?;
        let other = self.project_tab(cx, &SECOND.path(dir))?;
        self.update(cx, |v, w, cx| v.activate_tab(other, w, cx))?;
        self.check_chapter(cx, dir, &SECOND, false).await?;
        Ok(())
    }
}

// A separate empty profile uses just the normal Files, question and group actions.
const OUTLINE: &str = "Outline.md";
const SHARED: &str = "Shared sources";
const READINGS: &str = "Tide readings.md";
const OUTLINE_TEXT: &str = "# Shoreline field guide\n\n1. Tides — observe the gauge.\n2. The notebook — compare the readings.\n\nAppendix: equipment.\n";
const READINGS_TEXT: &str =
    "# Shore measurements\n\nDawn: 1 m\nEvening: 3 m\n\nBoth observations use the same gauge.\n";
const EXAMPLE_PAGE: gpui_pdf::ReadingPosition = gpui_pdf::ReadingPosition {
    y: 0.04,
    zoom: Some(1.3),
    ..PAPER_POSITION
};

#[derive(serde::Deserialize)]
struct BookSample<'a> {
    title: &'a str,
    question: &'a str,
}

impl Runner {
    pub(in crate::shot) async fn verify_book_group(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "author startup", |v| v.tabs_available())
            .await?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.focus_editor_window(cx).await?;
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.wait_visible(cx, "desk-heading").await?;
        self.wait(cx, "author desk without a chat or open documents", |v| {
            v.research.overview_ready() && !v.fetching && v.threads.is_empty() && v.tabs.is_empty()
        })
        .await?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let snapshot =
            PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("book-layout.json");
        let mut samples: std::collections::HashMap<&str, BookSample<'_>> = serde_json::from_str(
            include_str!("../../../../../../tests/shots/fixtures/research-book.json"),
        )?;
        let locale = self.update(cx, |v, _, _| v.locale.tag())?;
        let BookSample { title, question } = samples.remove(locale).context("Missing book locale")?;
        let morning = std::env::var_os("FUZUKUE_SHOT_DESK_MORNING").is_some();
        if !morning {
            self.arrange_book(cx, &root, title, question).await?;
            let layout = self.desk_layout(cx)?;
            ensure!(
                layout["groups"].as_array().unwrap().len() == 1
                    && layout["groups"][0]["cards"].as_array().unwrap().len() == 6
                    && layout["groups"][0]["cards"][5]["type"] == "note"
                    && layout["loose"].as_array().unwrap().is_empty()
            );
            fs::write(&snapshot, serde_json::to_vec(&layout)?)?;
        }
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(snapshot)?)?;
        let paths = [
            root.join(BOOK).join(OUTLINE),
            FIRST.path(&root),
            SECOND.path(&root),
            root.join(SHARED).join(REFERENCE),
            root.join(SHARED).join(READINGS),
        ];
        for (i, path) in paths.iter().enumerate() {
            ensure!(
                saved["groups"][0]["cards"][i]["resource"]["file"]["locator"]["relative_path"]
                    .as_str()
                    .is_some_and(|p| Path::new(p) == path),
                "wrong book slot {i}"
            );
        }
        ensure!(
            saved == self.desk_layout(cx)?,
            "book layout changed across restart"
        );
        if morning {
            self.capture_book_group(cx, "return").await?;
            self.click(cx, "desk-link-5")?;
            self.wait_visible(cx, "note-keep").await?;
            ensure!(
                self.update(cx, |v, _, cx| v.research.note_target().is_none()
                    && v.research.note_input().is_some_and(|input| input
                        .read(cx)
                        .value()
                        .to_string()
                        == question))?
            );
            self.click(cx, "note-keep")?;
            // No caret movement on this launch. Check both exact UTF-8 byte
            // offsets, the complete edited text and the actual active file.
            for (pin, chapter, name) in [(2, &SECOND, "second"), (1, &FIRST, "first")] {
                self.desk_open(cx, pin).await?;
                self.check_chapter(cx, &root, chapter, false).await?;
                self.capture(cx, &format!("book-return-{name}.png"))?;
                self.click(cx, "research-tab")?;
                if pin == 2 {
                    self.visit_book_reference(cx, true).await?;
                }
            }
            self.visit_book_notes(cx, &paths, true).await?;
            self.desk_open(cx, 2).await?;
            self.check_chapter(cx, &root, &SECOND, false).await?;
        } else {
            self.visit_book_notes(cx, &paths, false).await?;
            self.edit_chapter(cx, &root, &FIRST, 1).await?;
            self.click(cx, "research-tab")?;
            self.visit_book_reference(cx, false).await?;
            self.edit_chapter(cx, &root, &SECOND, 2).await?;
            self.save_chapter(cx, &root, &SECOND).await?;
            ensure!(fs::read_to_string(&paths[1])? == FIRST.original);
            self.desk_open(cx, 1).await?;
            self.check_chapter(cx, &root, &FIRST, true).await?;
            self.save_chapter(cx, &root, &FIRST).await?;
            for (pin, chapter, name) in [(1, &FIRST, "first"), (2, &SECOND, "second")] {
                self.desk_open(cx, pin).await?;
                self.check_chapter(cx, &root, chapter, false).await?;
                self.capture(cx, &format!("book-day-{name}.png"))?;
                self.click(cx, "research-tab")?;
            }
            for path in &paths {
                self.close_project_tab(cx, path).await?;
            }
            self.capture_book_group(cx, "day").await?;
        }
        ensure!(
            saved == self.desk_layout(cx)?,
            "visits changed the book group"
        );
        ensure!(
            fs::read_to_string(&paths[0])? == OUTLINE_TEXT
                && fs::read_to_string(&paths[1])? == FIRST.edited().0
                && fs::read_to_string(&paths[2])? == SECOND.edited().0
                && fs::read(&paths[3])? == MANUSCRIPT_PDF
                && fs::read_to_string(&paths[4])? == READINGS_TEXT
        );
        ensure!(
            matches!(wire::command(address, &Request::ListThreads).await?,
            Response::Threads { threads } if threads.is_empty())
        );
        Ok(())
    }

    async fn arrange_book(
        &self,
        cx: &mut AsyncApp,
        root: &Path,
        title: &str,
        question: &str,
    ) -> Result<()> {
        ensure!(self.desk_layout(cx)?["groups"] == serde_json::json!([]));
        fs::create_dir(root.join(BOOK))?;
        Self::prepare_chapters(root)?;
        fs::write(root.join(BOOK).join(OUTLINE), OUTLINE_TEXT)?;
        fs::create_dir(root.join(SHARED))?;
        fs::write(root.join(SHARED).join(REFERENCE), MANUSCRIPT_PDF)?;
        fs::write(root.join(SHARED).join(READINGS), READINGS_TEXT)?;
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.desk_enter_folder(cx, BOOK).await?;
        self.drag_file(cx, OUTLINE, 1).await?;
        self.pin_chapters(cx).await?;
        self.wait_visible(cx, &format!("files-main-row-{OUTLINE}"))
            .await?;
        self.click(cx, "files-main-back")?;
        self.desk_enter_folder(cx, SHARED).await?;
        self.drag_file(cx, REFERENCE, 4).await?;
        self.desk_pin_file(cx, READINGS).await?;
        self.click(cx, "research-tab")?;
        self.create_desk_group(cx, title, 0).await?;
        for index in 0..5 {
            self.choose_move(cx, &format!("desk-move-pin-{index}"), "desk-to-0")
                .await?;
        }
        self.scroll_area_to(cx, "desk-home", &["desk-new-note"])?;
        self.click(cx, "desk-new-note")?;
        let input = self.update(cx, |v, _, _| v.research.note_input().unwrap())?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |i, cx| i.replace_all(question, w, cx))
        })?;
        self.click(cx, "note-keep")?;
        self.choose_move(cx, "note-move-0", "desk-to-0").await?;
        ensure!(self.update(cx, |v, _, _| v.research.recent().is_empty())?);
        Ok(())
    }

    async fn visit_book_notes(
        &self,
        cx: &mut AsyncApp,
        paths: &[PathBuf],
        morning: bool,
    ) -> Result<()> {
        let stage = if morning { "return" } else { "day" };
        for (index, line, name) in [(0, 4, "outline"), (4, 6, "readings")] {
            self.desk_text(cx, index, &paths[index]).await?;
            self.check_source_line(cx, &paths[index], line, !morning)
                .await?;
            self.capture(cx, &format!("book-{stage}-{name}.png"))?;
            self.click(cx, "research-tab")?;
        }
        Ok(())
    }

    async fn visit_book_reference(&self, cx: &mut AsyncApp, morning: bool) -> Result<()> {
        self.desk_open(cx, 3).await?;
        if morning {
            self.check_pdf_anchor(cx, EXAMPLE_PAGE).await?;
            self.capture(cx, "book-return-reference.png")?;
        } else {
            self.wait_editor(cx, "author reference", |v, cx| {
                v.remote_pdf().is_some_and(|p| p.read(cx).page_ready(0))
            })
            .await?;
            self.set_pdf_anchor(cx, EXAMPLE_PAGE).await?;
            self.capture(cx, "book-day-reference.png")?;
        }
        self.click(cx, "research-tab")
    }

    async fn capture_book_group(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.scroll_area_to(cx, "desk-home", &["desk-group-0", "desk-link-5"])?;
            self.leave_desk_controls(cx)?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("book-{stage}{suffix}-{name}.png"))?;
            }
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        self.update(cx, |_, w, cx| select(Appearance::Light, w, cx))?;
        Ok(())
    }
}
