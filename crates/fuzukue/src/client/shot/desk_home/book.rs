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
        self.click(cx, "workspace-home")?;
        ensure!(self.update(cx, |v, _, _| v.research.recent().is_empty())?);

        self.edit_chapter(cx, dir, &FIRST, base + 1).await?;
        self.click(cx, "workspace-home")?;
        self.desk_open(cx, base).await?;
        self.wait_editor(cx, "book reference", |v, cx| {
            v.remote_pdf().is_some_and(|p| p.read(cx).page_ready(0))
        })
        .await?;
        self.set_pdf_anchor(cx, REFERENCE_POSITION).await?;
        self.click(cx, "workspace-home")?;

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
        self.click(cx, "workspace-home")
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
        self.click(cx, "workspace-home")?;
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
pub(super) const READINGS: &str = "Tide readings.md";
const OUTLINE_TEXT: &str = "# Shoreline field guide\n\n1. Tides — observe the gauge.\n2. The notebook — compare the readings.\n\nAppendix: equipment.\n";
pub(super) const READINGS_TEXT: &str =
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
    artifact: &'a str,
    step: [&'a str; 3],
    draft: serde_json::Value,
    evidence: &'a str,
    review: &'a str,
    edit: &'a str,
    brief: [&'a str; 5],
    section: [&'a str; 6],
    hypothesis: &'a str,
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
        self.click(cx, "workspace-home")?;
        self.wait_visible(cx, "desk-heading").await?;
        if std::env::var_os("FUZUKUE_SHOT_PLAN_REOPEN").is_some() {
            return self.reopen_textbook(cx).await;
        }
        self.wait(cx, "author desk without a chat or open documents", |v| {
            v.research.overview_ready() && !v.fetching && v.threads.is_empty() && v.tabs.is_empty()
        })
        .await?;
        self.check_lounge_tabs(cx, 0).await?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let snapshot =
            PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("book-layout.json");
        let mut samples: std::collections::HashMap<&str, BookSample<'_>> = serde_json::from_str(
            include_str!("../../../../../../tests/shots/fixtures/research-book.json"),
        )?;
        let locale = self.update(cx, |v, _, _| v.locale.tag())?;
        let sample = samples.remove(locale).context("Missing book locale")?;
        let morning = std::env::var_os("FUZUKUE_SHOT_DESK_MORNING").is_some();
        if !morning {
            self.arrange_book(cx, &root, sample.title, sample.question)
                .await?;
            let layout = self.desk_layout(cx)?;
            ensure!(
                layout["groups"].as_array().unwrap().len() == 1
                    && layout["groups"][0]["cards"].as_array().unwrap().len()
                        == if std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
                            7
                        } else {
                            6
                        }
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
        if std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
            self.check_work_plan(cx, morning, &sample).await?;
        }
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
                        == sample.question))?
            );
            self.click(cx, "note-keep")?;
            // No caret movement on this launch. Check both exact UTF-8 byte
            // offsets, the complete edited text and the actual active file.
            for (pin, chapter, name) in [(2, &SECOND, "second"), (1, &FIRST, "first")] {
                self.desk_open(cx, pin).await?;
                self.check_chapter(cx, &root, chapter, false).await?;
                self.capture(cx, &format!("book-return-{name}.png"))?;
                self.click(cx, "workspace-home")?;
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
            self.click(cx, "workspace-home")?;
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
                self.click(cx, "workspace-home")?;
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
        if morning && std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
            self.check_plan_chat(cx, address, &sample).await?;
        }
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
        let mixed = std::env::var_os("FUZUKUE_SHOT_PLAN").is_some();
        if mixed {
            fs::write(
                root.join(BOOK).join(REFERENCE),
                include_bytes!(
                    "../../../../../../tests/fixtures/reading-companion/synthetic/mixed.pdf"
                ),
            )?;
        }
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
        if mixed {
            self.click(cx, "files-main-back")?;
            self.desk_enter_folder(cx, BOOK).await?;
            self.desk_pin_file(cx, REFERENCE).await?;
        }
        self.click(cx, "workspace-home")?;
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
        if mixed {
            self.choose_move(cx, "desk-move-pin-5", "desk-to-0").await?;
        }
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
            self.click(cx, "workspace-home")?;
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
        self.click(cx, "workspace-home")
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

impl Runner {
    async fn check_work_plan(
        &self,
        cx: &mut AsyncApp,
        morning: bool,
        sample: &BookSample<'_>,
    ) -> Result<()> {
        let fill = |cx: &mut AsyncApp, fields: &[&str]| -> Result<()> {
            for (i, text) in fields.iter().enumerate() {
                let input = self
                    .update(cx, |v, _, _| v.research.plan_input(i))?
                    .context("plan input")?;
                self.update(cx, |_, w, cx| {
                    input.update(cx, |i, cx| i.replace_all(text.to_string(), w, cx))
                })?;
            }
            Ok(())
        };
        let press = |cx: &mut AsyncApp, key: &str| -> Result<()> {
            self.scroll_area_to(cx, "desk-plan", &[key])?;
            self.click(cx, key)
        };
        self.scroll_area_to(cx, "desk-home", &["desk-plan-0"])?;
        self.click(cx, "desk-plan-0")?;
        let artifact = sample.artifact;
        if !morning {
            fill(cx, &[artifact])?;
            press(cx, "plan-source-0")?;
            press(cx, "plan-source-4")?;
            press(cx, "book-pdf-all")?;
            press(cx, "plan-save-goal")?;
            self.wait_visible(cx, "plan-add").await?;
            press(cx, "plan-add")?;
            fill(cx, &sample.step)?;
            press(cx, "plan-link-0")?;
            press(cx, "plan-save-step")?;
            press(cx, "plan-import")?;
            fill(cx, &[&sample.draft.to_string()])?;
            press(cx, "plan-preview")?;
            self.capture(cx, "plan-preview.png")?;
            press(cx, "plan-append")?;
            press(cx, "research-edit-1")?;
            press(cx, "plan-after-0")?;
            self.capture(cx, "plan-edit.png")?;
            press(cx, "plan-save-step")?;
            press(cx, "plan-approve")?;
            self.wait_visible(cx, "plan-record-0").await?;
            press(cx, "plan-record-0")?;
            fill(cx, &[sample.evidence])?;
            press(cx, "plan-submit")?;
        }
        self.wait(cx, "plan editions checked", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        self.wait_visible(cx, "plan-review-0").await?;
        let plan = self
            .update(cx, |v, _, _| v.research.plan_snapshot())?
            .context("missing work plan")?;
        ensure!(
            plan["approved"] == true
                && plan["artifact"] == artifact
                && plan["materials"].as_array().unwrap().len() == 4
                && plan["steps"][0]["review"] == "submitted"
                && plan["steps"][0]["link"]["type"] == "note"
                && plan["steps"][1]["after"][0] == plan["steps"][0]["id"]
        );
        let stage = if morning { "return" } else { "day" };
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            self.capture(cx, &format!("plan-{stage}{suffix}.png"))?;
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        if morning {
            press(cx, "plan-resume")?;
            fill(cx, &[sample.review])?;
            self.capture(cx, "plan-review.png")?;
            press(cx, "plan-accept")?;
            self.wait(cx, "accepted first step", |v| {
                v.research
                    .plan_snapshot()
                    .is_some_and(|p| p["steps"][0]["review"]["accepted"].is_string())
            })
            .await?;
            self.scroll_area_to(cx, "desk-plan", &["plan-record-1"])?;
        }
        press(cx, "research-back")?;
        self.wait_visible(cx, "desk-heading").await?;
        Ok(())
    }
}

impl Runner {
    // Only after the chat-free restart checks, use the positional server's
    // deterministic reply. The fixture drops the first post acknowledgement.
    async fn check_plan_chat(
        &self,
        cx: &mut AsyncApp,
        address: SocketAddr,
        sample: &BookSample<'_>,
    ) -> Result<()> {
        use crate::shot::posted_messages;
        let edit = sample.edit;
        self.click(cx, "workspace-home")?;
        let Response::Thread { thread } = wire::command(
            address,
            &Request::CreateThread {
                title: "Shoreline".into(),
            },
        )
        .await?
        else {
            anyhow::bail!("Fixture chat missing");
        };
        let thread = thread.id;
        self.wait(cx, "desk ready", |v| !v.fetching && v.tabs_available())
            .await?;
        self.scroll_area_to(cx, "desk-home", &["desk-plan-0"])?;
        self.click(cx, "desk-plan-0")?;
        self.wait(cx, "checked plan", |v| v.research.plan_snapshot().is_some())
            .await?;
        self.click(cx, "plan-ask")?;
        self.wait_visible(cx, "plan-chat-0").await?;
        self.wait(cx, "chat choices", |v| !v.fetching && v.threads.len() == 1)
            .await?;
        self.capture(cx, "plan-request.png")?;
        self.click(cx, "plan-chat-0")?;
        self.wait(cx, "plan question draft", |v| {
            v.research.ready() && v.research.inputs().is_some()
        })
        .await?;
        let text = self.update(cx, |v, _, cx| {
            v.research.inputs().unwrap()[0].read(cx).value().to_string()
        })?;
        ensure!(
            text.contains(OUTLINE)
                && text.contains(READINGS)
                && !text.contains(OUTLINE_TEXT)
                && !text.contains(READINGS_TEXT)
                && !text.contains("Chapter.md")
                && !text.contains("fuzukue-shot.")
        );
        self.click(cx, "research-save")?;
        self.wait(cx, "saved question", |v| {
            v.research.ready() && v.research.question(&text).is_some()
        })
        .await?;
        let id = self.update(cx, |v, _, _| {
            v.research.question(&text).unwrap().question_id.clone()
        })?;
        self.click(cx, &format!("research-preview-{id}"))?;
        self.capture(cx, "plan-send.png")?;
        ensure!(posted_messages(address, &thread).await?.is_empty());
        self.click(cx, "research-send")?;
        self.wait(cx, "lost draft request receipt", |v| {
            v.research.disconnected_with_post(&id)
        })
        .await?;
        ensure!(posted_messages(address, &thread).await?.len() == 1);
        fs::remove_file(
            PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("offline"),
        )?;
        self.click(cx, "research-refresh")?;
        self.wait(cx, "linked reply", |v| {
            v.research.ready() && v.research.snapshot(&id).is_some()
        })
        .await?;
        ensure!(posted_messages(address, &thread).await? == [text]);
        self.click(cx, "desk-back")?;
        self.scroll_area_to(cx, "desk-home", &["desk-plan-0"])?;
        self.click(cx, "desk-plan-0")?;
        self.wait(cx, "reopened plan", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        self.wait_visible(cx, "plan-use-reply").await?;
        self.click(cx, "plan-use-reply")?;
        let input = self.update(cx, |v, _, _| v.research.plan_input(0).unwrap())?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |i, cx| {
                let mut edited: serde_json::Value =
                    serde_json::from_str(&i.value().to_string()).unwrap();
                edited[0]["title"] = edit.into();
                i.replace_all(edited.to_string(), w, cx);
            })
        })?;
        self.click(cx, "plan-preview")?;
        self.capture(cx, "plan-reply.png")?;
        ensure!(
            self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap()
                ["approved"]
                == true)?
        );
        self.click(cx, "plan-append")?;
        let imported = self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap())?;
        ensure!(imported["approved"] == false && imported["steps"][2]["title"] == edit);
        ensure!(posted_messages(address, &thread).await?.len() == 1);

        // Use the existing chat TODO without a pinned question or a second send.
        let snapshot = || async {
            let Response::OpenWork { thread_id, work } = wire::command(
                address,
                &Request::WatchOpenWork {
                    thread_id: thread.clone(),
                },
            )
            .await?
            else {
                anyhow::bail!("Missing chat work")
            };
            ensure!(thread_id == thread);
            Ok::<_, anyhow::Error>(work["todos"].clone())
        };
        let todos = snapshot().await?;
        let todo = &todos[0];
        let id = todo["id"].as_i64().context("Missing synthetic TODO")?;
        self.click(cx, "plan-from-todo")?;
        self.wait_visible(cx, "plan-chat-0").await?;
        self.wait(cx, "chat ready", |v| !v.fetching).await?;
        self.click(cx, "plan-chat-0")?;
        let pick = format!("plan-pick-{id}");
        self.wait_visible(cx, &pick).await?;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            self.capture(cx, &format!("plan-todo{suffix}.png"))?;
        }
        self.click(cx, &pick)?;
        let fields = self.update(cx, |v, _, cx| {
            [0, 1, 2].map(|i| {
                v.research
                    .plan_input(i)
                    .unwrap()
                    .read(cx)
                    .value()
                    .to_string()
            })
        })?;
        ensure!(todo["text"] == fields[0] && fields[1].is_empty() && todo["spec"] == fields[2]);
        let output = self.update(cx, |v, _, _| v.research.plan_input(1).unwrap())?;
        self.update(cx, |_, w, cx| {
            output.update(cx, |i, cx| i.replace_all("Figures 1–3".to_string(), w, cx))
        })?;
        self.leave_desk_controls(cx)?;
        self.capture(cx, "plan-todo-edit-narrow.png")?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.capture(cx, "plan-todo-edit.png")?;
        self.scroll_area_to(cx, "desk-plan", &["plan-save-step"])?;
        self.click(cx, "plan-save-step")?;
        let linked = self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap())?;
        ensure!(
            linked["steps"][3]["todo_thread"] == thread
                && linked["steps"][3]["todo"] == id
                && linked["steps"][3]["link"].is_null()
                && linked["steps"][3]["criteria"] == todo["spec"]
                && linked["approved"] == false
        );
        ensure!(snapshot().await? == todos);
        ensure!(posted_messages(address, &thread).await?.len() == 1);

        // A change outside the editor must invalidate an earlier acceptance.
        self.click(cx, "plan-approve")?;
        self.wait(cx, "approved imported plan", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                p["approved"] == true && p["steps"][0]["review"]["accepted"].is_string()
            })
        })
        .await?;
        // Reserve three independent steps only after inspecting the exact
        // saved lines. No folder, outline, transcript or TODO is attached.
        let press = |cx: &mut AsyncApp, key: &str| -> Result<()> {
            self.scroll_area_to(cx, "desk-plan", &[key])?;
            self.click(cx, key)
        };
        press(cx, "run-configure")?;
        self.wait(cx, "dispatch chat choices", |v| {
            !v.fetching && v.threads.len() == 1
        })
        .await?;
        press(cx, "run-step-1")?;
        press(cx, "run-step-2")?;
        press(cx, "run-step-3")?;
        press(cx, "run-chat-0")?;
        let input = self.update(cx, |v, _, _| v.research.plan_input(1).unwrap())?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |i, cx| i.replace_all("3-4", w, cx))
        })?;
        press(cx, "run-preview")?;
        self.wait(cx, "dispatch preview", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        ensure!(posted_messages(address, &thread).await?.len() == 1);
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            self.capture(cx, &format!("plan-dispatch{suffix}.png"))?;
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        press(cx, "run-dispatch")?;
        self.wait(cx, "recover lost receipt and show parallel progress", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                [1, 2].into_iter().all(|i: usize| {
                    p["steps"][i]["attempt"]["phase"] == "working"
                        && p["steps"][i]["attempt"]["progress"]
                            .as_str()
                            .is_some_and(|msg| msg.contains("1/2"))
                }) && p["steps"][3]["attempt"]["phase"] == "queued"
            })
        })
        .await?;
        press(cx, "run-pause")?;
        // Resuming a full queue arms the next wave without duplicating work.
        press(cx, "run-continue")?;
        self.wait(cx, "resume while full", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        press(cx, "run-pause")?;
        self.wait_visible(cx, "run-continue").await?;
        self.capture(cx, "plan-progress.png")?;
        // Exercise a passive check while the pointer could be over Stop.
        // Both buttons must stay usable and in place throughout the read.
        let controls = |cx: &mut AsyncApp| {
            self.update(cx, |v, w, _| {
                (
                    v.research.plan_snapshot(),
                    w.shot_element_bounds("run-stop-1"),
                    w.shot_element_bounds("run-continue"),
                )
            })
        };
        let before = controls(cx)?;
        ensure!(before.0.is_some() && before.1.is_some() && before.2.is_some());
        self.update(cx, |v, _, cx| v.poll_plan_jobs(cx))?;
        ensure!(self.update(cx, |v, _, _| v.research.polling_steps())? && controls(cx)? == before);
        self.wait(cx, "idle progress check", |v| !v.research.polling_steps())
            .await?;
        self.capture(cx, "plan-idle.png")?;
        ensure!(
            controls(cx)? == before,
            "passive poll moved controls or rewrote the plan"
        );
        fs::write(
            PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("finish-plan"),
            "",
        )?;
        self.wait(cx, "two verified draft receipts", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                [1, 2].into_iter().all(|i: usize| {
                    p["steps"][i]["attempt"]["phase"] == "complete"
                        && p["steps"][i]["review"] == "open"
                })
            })
        })
        .await?;
        press(cx, "run-stop-3")?;
        ensure!(
            self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap()["steps"]
                [3]["attempt"]["phase"]
                == "cancelled")?
        );
        let messages = posted_messages(address, &thread).await?;
        ensure!(
            messages.len() == 3
                && messages[1..].iter().all(|text| text.contains("Dawn: 1 m")
                    && text.contains("Evening: 3 m")
                    && !text.contains("Both observations")
                    && !text.contains("Shore measurements")
                    && !text.contains("Appendix: equipment")
                    && !text.contains(READINGS))
        );
        ensure!(snapshot().await? == todos);
        self.capture(cx, "plan-workers.png")?;
        press(cx, "run-result-1")?;
        self.wait_visible(cx, "plan-submit").await?;
        // Allow X11 to present the new page even at the current width.
        smol::Timer::after(std::time::Duration::from_millis(100)).await;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            self.capture(cx, &format!("plan-result{suffix}.png"))?;
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        press(cx, "plan-submit")?;
        self.wait(cx, "proposal awaiting review", |v| {
            v.research
                .plan_snapshot()
                .is_some_and(|p| p["steps"][1]["review"] == "submitted")
        })
        .await?;
        press(cx, "plan-resume")?;
        let review = self.update(cx, |v, _, _| v.research.plan_input(0).unwrap())?;
        self.update(cx, |_, w, cx| {
            review.update(cx, |i, cx| i.replace_all("1 m / 3 m", w, cx))
        })?;
        press(cx, "plan-accept")?;
        self.wait(cx, "accepted without adoption", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                p["steps"][1]["review"]["accepted"].is_string()
                    && p["steps"][1]["attempt"]["memo"].is_null()
            })
        })
        .await?;
        press(cx, "run-result-1")?;
        press(cx, "run-adopt")?;
        self.wait_visible(cx, "run-open").await?;
        let saved = self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap())?;
        let attempt = &saved["steps"][1]["attempt"];
        let memo_id = attempt["memo"]
            .as_str()
            .context("No editable draft")?
            .to_owned();
        let Response::Memo { memo } = wire::command(address, &Request::GetMemo { memo_id }).await?
        else {
            anyhow::bail!("Draft missing")
        };
        ensure!(memo.text == attempt["artifact"]["body"] && memo.revision == 1);
        self.capture(cx, "plan-adopted.png")?;
        press(cx, "research-back")?;

        self.check_textbook(cx, sample).await
    }

    async fn reopen_textbook(&self, cx: &mut AsyncApp) -> Result<()> {
        self.scroll_area_to(cx, "desk-home", &["desk-plan-0"])?;
        self.click(cx, "desk-plan-0")?;
        self.wait(cx, "restored PDF review", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                p["steps"][4]["review"] == "submitted"
                    && p["steps"][4]["section"]["passages"][1]["pdf"]["page"] == 2
            })
        })
        .await?;
        self.scroll_area_to(cx, "desk-plan", &["plan-review-4"])?;
        self.click(cx, "plan-review-4")?;
        self.scroll_area_to(cx, "desk-plan", &["book-page-1"])?;
        self.click(cx, "book-page-1")?;
        self.wait_source_page(cx).await?;
        self.capture_textbook(cx, "pdf-page").await?;
        self.wait_visible(cx, "source-back").await?;
        self.click(cx, "source-back")?;
        self.scroll_area_to(cx, "desk-plan", &["book-page-1"])?;
        let pdf = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
            .join(SHARED)
            .join(REFERENCE);
        let mut changed = MANUSCRIPT_PDF.to_vec();
        changed.extend_from_slice(b"\n% changed edition\n");
        fs::write(&pdf, changed)?;
        self.click(cx, "book-page-1")?;
        self.wait_visible(cx, "book-pdf-changed").await?;
        self.assert_visible(cx, "source-pdf-reader", false)?;
        self.capture_textbook(cx, "pdf-changed").await?;
        self.click(cx, "source-back")?;
        self.scroll_area_to(cx, "desk-plan", &["research-back"])?;
        self.click(cx, "research-back")?;
        self.scroll_area_to(cx, "desk-plan", &["plan-refresh"])?;
        let readings = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
            .join(SHARED)
            .join(READINGS);
        ensure!(fs::read_to_string(&readings)? == READINGS_TEXT);
        fs::write(&readings, format!("{READINGS_TEXT}\nUpdated gauge."))?;
        self.click(cx, "plan-refresh")?;
        self.wait(cx, "changed readings reopen the review", |v| {
            v.research.plan_snapshot().is_some_and(|p| {
                p["approved"] == false
                    && p["stale"] == true
                    && p["steps"][0]["review"] == "outdated"
            })
        })
        .await?;
        self.capture(cx, "plan-changed.png")?;
        self.click(cx, "research-back")?;
        self.choose_move(cx, "desk-group-menu-0", "desk-dissolve")
            .await?;
        self.wait_visible(cx, "plan-cancel-dissolve").await?;
        self.click(cx, "plan-cancel-dissolve")?;
        self.wait_visible(cx, "desk-plan-0").await?;
        Ok(())
    }

    async fn check_textbook(&self, cx: &mut AsyncApp, sample: &BookSample<'_>) -> Result<()> {
        let press = |cx: &mut AsyncApp, key: &str| -> Result<()> {
            self.scroll_area_to(cx, "desk-plan", &[key])?;
            self.click(cx, key)
        };
        let fill = |cx: &mut AsyncApp, fields: &[&str]| -> Result<()> {
            for (n, value) in fields.iter().enumerate() {
                let input = self
                    .update(cx, |v, _, _| v.research.plan_input(n))?
                    .context("textbook input")?;
                self.update(cx, |_, w, cx| {
                    input.update(cx, |i, cx| i.replace_all(value.to_string(), w, cx))
                })?;
            }
            Ok(())
        };
        press(cx, "book-settings")?;
        press(cx, "book-planner-run-heavy")?;
        press(cx, "book-writer-run-bulk")?;
        fill(cx, &sample.brief)?;
        self.capture_textbook(cx, "brief").await?;
        press(cx, "book-save")?;
        press(cx, "book-section")?;
        fill(cx, &sample.section)?;
        press(cx, "plan-save-step")?;
        press(cx, "plan-approve")?;
        self.wait(cx, "approved textbook", |v| {
            v.research
                .plan_snapshot()
                .is_some_and(|p| p["approved"] == true)
        })
        .await?;
        press(cx, "book-edit-4")?;
        fill(cx, &["", "sunset inputs", "1"])?;
        press(cx, "book-search")?;
        self.wait(cx, "mixed PDF and same-named paper", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        ensure!(
            self.update(cx, |v, _, _| {
                let pages = v.research.book_pages();
                pages.contains(&(4, 18)) && pages.contains(&(3, 2))
            })?,
            "Expected both named PDFs including page 18 from a later batch"
        );
        press(cx, "book-pdf-source")?;
        self.capture_textbook(cx, "pdf-sources").await?;
        press(cx, "book-pdf-source-3")?;
        press(cx, "book-pdf-add")?;
        self.wait(cx, "image-only page", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        ensure!(self.update(cx, |v, _, _| v.research.book_pages().first()
            == Some(&(4, 1)))?);
        press(cx, "book-pdf-source")?;
        press(cx, "book-pdf-source-2")?;
        fill(cx, &["", "Dawn: Evening"])?;
        press(cx, "book-search")?;
        self.wait(cx, "ranked saved lines", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        press(cx, "book-cite-0")?;
        let draft = self.update(cx, |v, _, cx| {
            v.research
                .plan_input(0)
                .unwrap()
                .read(cx)
                .value()
                .to_string()
        })?;
        ensure!(
            draft.contains("Dawn: 1 m ["),
            "wrong textbook passage: {draft}"
        );
        let note = sample.hypothesis;
        fill(cx, &[&draft, "inputs result", "2"])?;
        press(cx, "book-pdf-read")?;
        self.wait(cx, "PDF page excerpts", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        press(cx, "book-cite-1")?;
        let cited = self.update(cx, |v, _, cx| {
            v.research
                .plan_input(0)
                .unwrap()
                .read(cx)
                .value()
                .to_string()
        })?;
        ensure!(
            cited.contains("For the inputs 1 and 3 the result is 2. ["),
            "wrong page: {cited}"
        );
        fill(cx, &[&format!("{cited}{note}")])?;
        self.scroll_area_to(cx, "desk-plan", &["book-page-1"])?;
        self.capture_textbook(cx, "pdf-draft").await?;
        self.scroll_area_to(cx, "desk-plan", &["research-back"])?;
        self.capture_textbook(cx, "draft").await?;
        press(cx, "book-save-draft")?;
        let plan = self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap())?;
        let source = &plan["steps"][4]["section"]["passages"][0];
        ensure!(
            plan["book"]["planner"] == "heavy"
                && plan["book"]["writer"] == "bulk"
                && source["line"] == 3
                && source["version"] == plan["materials"][1]["version"]
        );
        let pdf = &plan["steps"][4]["section"]["passages"][1];
        ensure!(
            pdf["pdf"]["page"] == 2
                && pdf["version"] == plan["materials"][2]["version"]
                && pdf["pdf"]["document_id"] == plan["materials"][2]["resource"]["file"]["id"]
        );
        press(cx, "book-run-4")?;
        self.wait(cx, "book worker selection", |v| {
            !v.fetching && v.threads.len() == 1
        })
        .await?;
        press(cx, "run-chat-0")?;
        press(cx, "run-preview")?;
        self.wait(cx, "section preview", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        let preview = self
            .update(cx, |v, _, _| v.research.plan_preview())?
            .context("Missing textbook dispatch preview")?;
        let brief = &preview["brief"]["textbook"];
        ensure!(
            preview["role"] == "bulk"
                && brief["audience"] == sample.brief[0]
                && brief["passages"][0]["edition"] == source["version"]
                && brief["passages"][0]["cite"] == source["tag"]
                && brief["passages"][1]["page"] == 2
                && brief["passages"][1]["document_id"] == pdf["pdf"]["document_id"]
                && brief["passages"][1]["edition"] == pdf["version"]
                && !brief.to_string().contains("fuzukue-shot.")
                && brief["current_draft"].as_str().unwrap().contains(note)
        );
        self.scroll_area_to(cx, "desk-plan", &["run-dispatch"])?;
        press(cx, "research-back")?;
        press(cx, "plan-submit-4")?;
        self.wait(cx, "section review", |v| {
            v.research
                .plan_snapshot()
                .is_some_and(|p| p["steps"][4]["review"] == "submitted")
        })
        .await?;
        press(cx, "plan-review-4")?;
        self.capture_textbook(cx, "review").await?;
        self.scroll_area_to(cx, "desk-plan", &["book-page-1"])?;
        self.capture_textbook(cx, "pdf-review").await?;
        press(cx, "research-back")?;
        self.scroll_area_to(cx, "desk-plan", &["plan-refresh"])?;
        Ok(())
    }

    async fn capture_textbook(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            if stage == "pdf-sources" {
                self.scroll_area_to(cx, "desk-plan", &["book-pdf-status", "book-cite-0"])?;
            }
            if matches!(stage, "pdf-draft" | "pdf-review") {
                self.scroll_area_to(cx, "desk-plan", &["book-page-1"])?;
            }
            self.leave_desk_controls(cx)?;
            if stage == "pdf-page" {
                self.wait_source_page(cx).await?;
                ensure!(
                    self.update(cx, |v, _, cx| {
                        let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
                        sheet.read(cx).pdf().unwrap().read(cx).page_visible(1)
                    })?,
                    "Cited page is offscreen at {width}px"
                );
            }
            self.capture(cx, &format!("textbook-{stage}{suffix}.png"))?;
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        Ok(())
    }
}
