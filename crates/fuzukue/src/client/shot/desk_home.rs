//! Three launches on one disposable profile and loopback endpoint, with no chat.
use super::*;
use crate::{
    appearance::{select, Appearance},
    research::Resource,
};
use std::{fs, path::Path};

// Invented projects under the harness's disposable root. The manuscript and
// its compiled PDF are a matching pair from the synthetic reading fixture.
const REPO: &str = "Yulang";
const SOURCE: &str = "Yulang/src/resolve.rs";
const PROOF: &str = "Yulang/proofs/Resolve.lean";
const SPEC: &str = "Yulang/spec/Scopes.md";
const TESTS: &str = "Yulang/tests/Notes.md";
const NOTES: &str = "mm-CLT notes/Notes.md";
const PAPER: &str = "mm-CLT/Means.tex";
const PDF: &str = "mm-CLT/Means.pdf";
const PINS: [&str; 7] = [REPO, SOURCE, PROOF, SPEC, TESTS, NOTES, PDF];

fn prepare_projects(dir: &Path) -> Result<()> {
    ensure!(dir.join(REPO).join(".git").is_dir());
    for (path, text) in [
        (
            "Yulang/Cargo.toml",
            "[package]\nname = \"scope-example\"\nversion = \"0.1.0\"\n[lib]\npath = \"src/resolve.rs\"\n",
        ),
        (
            SOURCE,
            "pub fn resolve(depth: usize) -> usize { depth + 1 }\n",
        ),
        (PROOF, "theorem resolve_first : (0 : Nat) + 1 = 1 := rfl\n"),
        (SPEC, "# Scope lookup\n\nA nested scope adds one level.\n"),
        (
            TESTS,
            "# Resolver tests\n\nCheck the empty scope and one nested scope.\n",
        ),
        (
            NOTES,
            "# Sampling notes\n\nCompare the average for two equal samples.\n",
        ),
        (
            PAPER,
            include_str!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.tex"),
        ),
        (
            "Seminar.tex",
            include_str!("../../../../../tests/shots/fixtures/beamer-editor.tex"),
        ),
    ] {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, text)?;
    }
    for path in [PDF, "Means.pdf"] {
        fs::write(
            dir.join(path),
            include_bytes!(
                "../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"
            ),
        )?;
    }
    Ok(())
}

impl Runner {
    pub(super) async fn verify_desk_home(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "desk startup", |v| v.tabs_available())
            .await?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.focus_editor_window(cx).await?;
        let dir = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let restart = std::env::var("FUZUKUE_SHOT_HOME_RESTART").unwrap_or_default();
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.wait_visible(cx, "desk-heading").await?;
        self.assert_visible(cx, "research-destination", false)?;
        ensure!(self.update(cx, |v, _, _| v.threads.is_empty() && v.research.active)?);
        if restart.is_empty() {
            ensure!(self.update(cx, |v, _, _| v.tabs.is_empty()
                && v.research.resources().is_empty())?);
            self.capture_home(cx, "empty").await?;
            self.click(cx, "desk-questions")?;
            self.wait_visible(cx, "research-create").await?;
            self.click(cx, "desk-back")?;
            self.desk_memo(cx).await?;
            prepare_projects(&dir)?;
            self.pin_projects(cx).await?;
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "document-tex-preview").await?;
            self.click(cx, "tab-menu-0")?;
            self.wait_visible(cx, "tab-menu-desk").await?;
            self.capture(cx, "desk-tab-menu.png")?;
            self.click(cx, "tab-menu-desk")?;
            self.click(cx, "research-tab")?;
            self.assert_visible(cx, "desk-open-pin-8", false)?;
            self.click(cx, "desk-remove-7")?;
            self.click(cx, "desk-add-0")?;
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "document-tex-preview").await?;
            self.click(cx, "toggle-document-source")?;
            self.check_unsaved_return(cx, 7, &dir.join(PAPER), "\n% Private unsaved note")
                .await?;
            self.click(cx, "desk-remove-7")?;
            self.click(cx, "desk-open-work-0")?;
            self.wait(cx, "return to work", |v| {
                !v.research.active && v.tabs_available()
            })
            .await?;
            self.click(cx, "research-tab")?;
            self.desk_text(cx, 5, &dir.join(NOTES)).await?;
            self.check_order(cx, &dir, &PINS)?;
        } else if restart == "1" {
            self.check_order(cx, &dir, &PINS)?;
            self.capture_home(cx, "home").await?;
            self.desk_open(cx, 0).await?;
            self.wait_visible(cx, "files-main-row-Cargo.toml").await?;
            self.capture(cx, "desk-repo.png")?;
            self.click(cx, "research-tab")?;
            for (i, path) in [(1, SOURCE), (2, PROOF), (3, SPEC), (4, TESTS), (5, NOTES)] {
                self.desk_text(cx, i, &dir.join(path)).await?;
                if matches!(path, SOURCE | PROOF) {
                    self.wait_document_button(cx, "document-source-editor")
                        .await?;
                    self.assert_visible(cx, "toggle-document-source", false)?;
                    self.capture(
                        cx,
                        if path == SOURCE {
                            "desk-rust.png"
                        } else {
                            "desk-lean.png"
                        },
                    )?;
                }
                if path == SOURCE {
                    self.check_unsaved_return(cx, i, &dir.join(path), "\n// Private unsaved test")
                        .await?;
                } else {
                    self.click(cx, "research-tab")?;
                }
            }
            self.desk_open(cx, 6).await?;
            self.wait_editor(cx, "compiled PDF", |viewer, cx| {
                viewer
                    .remote_pdf()
                    .is_some_and(|pdf| pdf.read(cx).page_ready(0))
            })
            .await?;
            self.capture(cx, "desk-pdf.png")?;
            self.click(cx, "research-tab")?;
            self.click(cx, "desk-add")?;
            self.desk_choose(cx, &dir.join("Seminar.tex")).await?;
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "beamer-free").await?;
            self.click(cx, "research-tab")?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.click(cx, "desk-remove-7")?;
            self.scroll_area_to(cx, "desk-home", &["desk-add"])?;
            self.click(cx, "desk-add")?;
            self.desk_choose(cx, &dir.join("Means.pdf")).await?;
            self.wait_visible(cx, "desk-open-pin-7").await?;
            fs::rename(dir.join("Means.pdf"), dir.join("moved.pdf"))?;
            self.scroll_area_to(cx, "desk-home", &["desk-open-pin-7"])?;
            self.click(cx, "desk-open-pin-7")?;
            self.wait_visible(cx, "desk-missing").await?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.capture(cx, "desk-missing.png")?;
            for index in [7, 6, 1, 0] {
                let id = format!("desk-remove-{index}");
                self.scroll_area_to(cx, "desk-home", &[&id])?;
                self.click(cx, &id)?;
            }
        }
        if !restart.is_empty() {
            self.check_order(cx, &dir, &PINS[2..6])?;
        }
        ensure!(dir.join(REPO).is_dir());
        for path in [SOURCE, PROOF, SPEC, TESTS, NOTES, PAPER, PDF] {
            ensure!(dir.join(path).is_file(), "Unpin removed {path}");
        }
        ensure!(
            matches!(wire::command(address, &Request::ListThreads).await?, Response::Threads { threads } if threads.is_empty())
        );
        Ok(())
    }

    fn check_order(&self, cx: &mut AsyncApp, dir: &Path, expected: &[&str]) -> Result<()> {
        let remaining = self.update(cx, |v, _, _| {
            v.research
                .resources()
                .iter()
                .map(|item| match item {
                    Resource::File { file } => PathBuf::from(&file.locator.relative_path),
                    Resource::Folder { path, .. } => PathBuf::from(path),
                    Resource::Memo { .. } => PathBuf::new(),
                })
                .collect::<Vec<_>>()
        })?;
        ensure!(
            remaining
                .iter()
                .cloned()
                .eq(expected.iter().map(|p| dir.join(p))),
            "Unexpected pin order {remaining:?}"
        );
        Ok(())
    }

    async fn pin_projects(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.desk_pin_file(cx, REPO).await?;
        self.desk_enter_folder(cx, REPO).await?;
        for (folder, name) in [
            ("src", "resolve.rs"),
            ("proofs", "Resolve.lean"),
            ("spec", "Scopes.md"),
            ("tests", "Notes.md"),
        ] {
            self.desk_enter_folder(cx, folder).await?;
            self.desk_pin_file(cx, name).await?;
            self.click(cx, "files-main-back")?;
        }
        self.wait_visible(cx, "files-main-row-Cargo.toml").await?;
        self.click(cx, "files-main-back")?;
        self.desk_enter_folder(cx, "mm-CLT notes").await?;
        self.desk_pin_file(cx, "Notes.md").await?;
        self.click(cx, "files-main-back")?;
        self.desk_enter_folder(cx, "mm-CLT").await?;
        self.desk_pin_file(cx, "Means.pdf").await?;
        self.desk_pin_file(cx, "Means.tex").await?;
        self.click(cx, "research-tab")
    }

    async fn desk_enter_folder(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        let id = format!("files-main-row-{name}");
        self.wait_visible(cx, &id).await?;
        self.click(cx, &id)
    }

    async fn desk_open(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        let id = format!("desk-open-pin-{index}");
        self.wait_visible(cx, &id).await?;
        self.scroll_area_to(cx, "desk-home", &[&id])?;
        self.click(cx, &id)?;
        self.wait(cx, &id, |v| !v.research.active && v.tabs_available())
            .await
    }

    async fn desk_text(&self, cx: &mut AsyncApp, index: usize, file: &Path) -> Result<()> {
        self.desk_open(cx, index).await?;
        let text = fs::read_to_string(file)?;
        self.wait_editor(cx, &file.display().to_string(), |viewer, cx| {
            viewer.is_editable_text() && viewer.shot_working_source(cx) == text
        })
        .await
    }

    async fn check_unsaved_return(
        &self,
        cx: &mut AsyncApp,
        index: usize,
        file: &Path,
        edit: &str,
    ) -> Result<()> {
        let before = fs::read_to_string(file)?;
        let (count, viewer) = self.update(cx, |v, _, _| (v.tabs.len(), v.active_document()))?;
        let viewer = viewer.and_then(Result::ok).context("Missing editor")?;
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, edit)?;
        self.wait_editor(cx, "local draft", |v, cx| {
            v.has_unsaved_changes(cx) && v.shot_working_source(cx).contains(edit)
        })
        .await?;
        self.click(cx, "research-tab")?;
        self.desk_open(cx, index).await?;
        ensure!(self.update(cx, |v, _, cx| v.tabs.len() == count
            && v.active_document().and_then(Result::ok).as_ref() == Some(&viewer)
            && viewer.read(cx).has_unsaved_changes(cx)
            && viewer.read(cx).shot_working_source(cx).contains(edit))?);
        ensure!(fs::read_to_string(file)? == before);
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo local draft", |v, cx| {
            v.shot_working_source(cx) == before
        })
        .await?;
        self.click(cx, "research-tab")
    }

    async fn desk_memo(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "memo action available", |v| v.tabs_available())
            .await?;
        self.click(cx, "desk-memo")?;
        self.wait(cx, "new local work", |v| {
            v.tabs_available() && v.tabs.first().is_some_and(|t| t.memo.is_some())
        })
        .await?;
        let text = "Morning notes\nA private memo body";
        self.paste_editor(cx, text)?;
        self.wait(cx, "memo saved", |v| {
            v.tabs[0]
                .memo
                .as_ref()
                .is_some_and(|m| !m.saving && m.saved_text() == text)
        })
        .await?;
        self.click(cx, "tab-menu-0")?;
        self.wait_visible(cx, "tab-menu-desk").await?;
        self.click(cx, "tab-menu-desk")?;
        self.click(cx, "research-tab")?;
        self.click(cx, "close-tab-0")?;
        self.wait(cx, "pinned memo closed", |v| {
            v.tabs.is_empty() && v.tabs_available()
        })
        .await?;
        self.click(cx, "desk-open-pin-0")?;
        self.wait(cx, "memo reopened", |v| {
            v.tabs_available()
                && v.tabs
                    .first()
                    .is_some_and(|t| t.memo.as_ref().is_some_and(|m| m.saved_text() == text))
        })
        .await?;
        self.click(cx, "research-tab")?;
        self.click(cx, "desk-remove-0")?;
        self.wait_visible(cx, "desk-open-work-0").await?;
        self.click(cx, "close-tab-0")?;
        self.wait(cx, "memo removed from desk", |v| {
            v.tabs.is_empty() && v.tabs_available() && v.research.resources().is_empty()
        })
        .await
    }

    async fn desk_pin_file(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        let id = format!("files-main-menu-row-{name}");
        self.wait_visible(cx, &id).await?;
        self.click(cx, &id)?;
        self.wait_visible(cx, "files-main-desk-add").await?;
        if name == REPO {
            self.capture(cx, "desk-folder-menu.png")?;
        }
        self.click(cx, "files-main-desk-add")
    }

    async fn desk_choose(&self, cx: &mut AsyncApp, file: &std::path::Path) -> Result<()> {
        self.wait_document_button(cx, "document-toryo:fixture-toryo")
            .await?;
        self.click(cx, "document-toryo:fixture-toryo")?;
        let id = format!("document-entry:{}", file.display());
        self.wait_document_button(cx, &id).await?;
        self.click(cx, &id)
    }

    async fn capture_home(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            for (theme, label) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("desk-{stage}{suffix}-{label}.png"))?;
                self.update(cx, |_, w, _| {
                    let bounds = |name: &str| {
                        w.shot_element_bounds(name)
                            .with_context(|| format!("Missing {name}"))
                    };
                    ensure!(bounds("desk-work")?.left() == bounds("desk-resources")?.left());
                    for id in ["desk-add", "desk-files", "desk-questions", "desk-resume"] {
                        let b = bounds(id)?;
                        ensure!(
                            b.left() >= px(0.)
                                && b.right() <= w.viewport_size().width
                                && b.size.height >= px(44.),
                            "{id} at {b:?}"
                        );
                    }
                    if stage == "home" {
                        ensure!(
                            bounds("desk-open-work-0")?.left() == bounds("desk-open-pin-0")?.left()
                        );
                        for i in 0..PINS.len() {
                            let open = bounds(&format!("desk-open-pin-{i}"))?;
                            let remove = bounds(&format!("desk-remove-{i}"))?;
                            ensure!(
                                open.right() <= remove.left()
                                    && remove.right() <= w.viewport_size().width
                                    && open.bottom() <= w.viewport_size().height,
                                "Pin {i} at {open:?}, unpin at {remove:?}"
                            );
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.resize_scenario(cx, 1280., 960.).await?;
        self.update(cx, |_, w, cx| select(Appearance::Light, w, cx))?;
        Ok(())
    }
}
