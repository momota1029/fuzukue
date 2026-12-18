//! A book author uses the same desk, file picker and editor as the other projects.
use super::*;

const BOOK: &str = "Field Guide";
const REFERENCE: &str = "Averages.pdf";
const REFERENCE_POSITION: gpui_pdf::ReadingPosition = gpui_pdf::ReadingPosition {
    y: 0.27,
    zoom: Some(1.6),
    ..PAPER_POSITION
};

struct Chapter {
    part: &'static str,
    original: &'static str,
    line: usize,
    addition: &'static str,
}

const FIRST: Chapter = Chapter {
    part: "Part 01",
    original: "# Tides\n\nWalk the shore at dawn.\n\nRead the gauge.\n\nPack the field kit.\n",
    line: 5,
    addition: " Mark the water’s edge.",
};
const SECOND: Chapter = Chapter {
    part: "Part 02",
    original: "# The notebook\n\nBring the records back to camp.\n\n## Comparing days\n\n\
               Copy both readings.\n\nCalculate the mean.\n\nCheck the dates.\n",
    line: 9,
    addition: " Compare it with yesterday’s mean.",
};

impl Chapter {
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(BOOK).join(self.part).join("Drafts/Chapter.md")
    }

    fn edited(&self) -> (String, usize) {
        let mut text = self.original.to_owned();
        let at = text.match_indices('\n').nth(self.line - 1).unwrap().0;
        text.insert_str(at, self.addition);
        (text, at + self.addition.len())
    }
}

impl Runner {
    pub(super) async fn write_book(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        for chapter in [&FIRST, &SECOND] {
            let path = chapter.path(dir);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, chapter.original)?;
        }
        fs::write(dir.join(BOOK).join(REFERENCE), MANUSCRIPT_PDF)?;

        // Use temporary pins to open each file. Only actual edits and reading
        // should remain in history after these pins and the chapter tabs go away.
        let base = self.update(cx, |v, _, _| v.research.resources().len())?;
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.desk_enter_folder(cx, BOOK).await?;
        self.desk_pin_file(cx, REFERENCE).await?;
        for chapter in [&FIRST, &SECOND] {
            self.desk_enter_folder(cx, chapter.part).await?;
            self.desk_enter_folder(cx, "Drafts").await?;
            self.desk_pin_file(cx, "Chapter.md").await?;
            self.click(cx, "files-main-back")?;
            self.wait_visible(cx, "files-main-row-Drafts").await?;
            self.click(cx, "files-main-back")?;
        }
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

    async fn edit_chapter(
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

    async fn check_chapter(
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
