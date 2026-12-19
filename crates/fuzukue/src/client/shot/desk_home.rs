//! Four launches on one disposable profile and loopback endpoint, with no chat.
mod book;
mod groups;
mod navigation;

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
const SUITE: &str = "Yulang/tests/resolver_tests.rs";
const TESTS: &str = "Yulang/tests/Notes.md";
const NOTES: &str = "mm-CLT notes/Notes.md";
const PAPER: &str = "mm-CLT/Means.tex";
const PDF: &str = "mm-CLT/Means.pdf";
const PINS: [&str; 7] = [REPO, SOURCE, PROOF, SPEC, TESTS, NOTES, PDF];
const MANUSCRIPT_PDF: &[u8] =
    include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf");
const PAPER_POSITION: gpui_pdf::ReadingPosition = gpui_pdf::ReadingPosition {
    page: 1,
    x: 0.,
    y: 0.18,
    zoom: Some(1.7),
    fit_page: false,
};

// Each fixture has a distinct stopping point, including the two Notes.md files.
fn stopping_line(path: &str) -> usize {
    match path {
        SOURCE => 4,
        PROOF => 7,
        SPEC => 5,
        TESTS => 3,
        SUITE => 5,
        NOTES => 6,
        _ => unreachable!(),
    }
}

fn prepare_projects(dir: &Path) -> Result<()> {
    ensure!(dir.join(REPO).join(".git").is_dir());
    let mut notes = String::from(
        "# Sampling notes\n\nCompare the average for two equal samples.\n\n\
         ## Second example\nCheck the mean of 1 and 3 on page two.\n",
    );
    for n in 1..=48 {
        notes.push_str(&format!(
            "\nSample {n} — mean of {n} and {} is {}.\n",
            n + 2,
            n + 1
        ));
    }
    for (path, text) in [
        (
            "Yulang/Cargo.toml",
            "[package]\nname = \"scope-example\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"src/resolve.rs\"\n",
        ),
        (
            SOURCE,
            "/// Enter a scope.\n\
             pub fn resolve(depth: usize) -> usize {\n    // One extra binding.\n    depth + 1\n}\n",
        ),
        ("Methods.md", "# Methods\n\nCompare the two samples.\n"),
        (
            PROOF,
            "def resolve (depth : Nat) := depth + 1\n\n\
             theorem resolve_first : resolve 0 = 1 := rfl\n\n\
             theorem resolve_next (depth : Nat) :\n    resolve depth = Nat.succ depth := by\n  rfl\n",
        ),
        (SPEC, "# Scope lookup\n\nStart at depth zero.\n\nA nested scope adds one level.\n"),
        (
            TESTS,
            "# Resolver tests\n\nCheck the empty scope and one nested scope.\n",
        ),
        (NOTES, notes.as_str()),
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
        fs::write(dir.join(path), MANUSCRIPT_PDF)?;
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
            self.pin_projects(cx, false).await?;
            ensure!(
                self.update(cx, |v, _, _| {
                    let items = v.research.recent();
                    items.len() == 1
                        && items[0].writing
                        && matches!(items[0].resource, Resource::Memo { .. })
                })?,
                "Pinning or browsing generated a visit"
            );
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "document-tex-preview").await?;
            self.click(cx, "tab-menu-0")?;
            self.wait_visible(cx, "tab-menu-desk").await?;
            self.capture(cx, "desk-tab-menu.png")?;
            self.click(cx, "tab-menu-desk")?;
            self.click(cx, "workspace-home")?;
            self.assert_visible(cx, "desk-open-pin-8", false)?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.click(cx, "desk-remove-7")?;
            self.scroll_area_to(cx, "desk-home", &["desk-add-0"])?;
            self.click(cx, "desk-add-0")?;
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "document-tex-preview").await?;
            self.click(cx, "toggle-document-source")?;
            self.check_unsaved_return(cx, 7, &dir.join(PAPER), "\n% Private unsaved note")
                .await?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.click(cx, "desk-remove-7")?;
            self.scroll_area_to(cx, "desk-home", &["desk-open-work-0"])?;
            self.click(cx, "desk-open-work-0")?;
            self.wait(cx, "return to work", |v| {
                !v.research.active && v.tabs_available()
            })
            .await?;
            self.wait_visible(cx, "document-source-editor").await?;
            self.click(cx, "toggle-document-source")?;
            self.wait_visible(cx, "document-tex-preview").await?;
            self.key(cx, "ctrl-end")?;
            self.check_paper_caret(cx).await?;
            self.click(cx, "workspace-home")?;
            self.scroll_area_to(cx, "desk-home", &["desk-add"])?;
            self.click(cx, "desk-add")?;
            self.desk_choose(cx, &dir.join("Methods.md")).await?;
            self.desk_text(cx, 7, &dir.join("Methods.md")).await?;
            self.click(cx, "toggle-document-source")?;
            self.wait_visible(cx, "document-source-editor").await?;
            self.key(cx, "ctrl-end")?;
            self.wait_editor(cx, "reading caret", |v, cx| {
                v.shot_source_input()
                    .is_some_and(|s| s.read(cx).cursor() > 10)
            })
            .await?;
            self.click(cx, "workspace-home")?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.click(cx, "desk-remove-7")?;
            self.click(cx, "close-tab-1")?;
            self.wait(cx, "closed reading", |v| {
                v.tabs.len() == 1 && v.tabs_available()
            })
            .await?;
            self.scroll_area_to(cx, "desk-home", &["desk-open-reading-0"])?;
            fs::write(
                dir.join("Methods.md"),
                "# Revised methods\n\nThis is a different, longer edition of the reading.\n",
            )?;
            self.desk_text(cx, 5, &dir.join(NOTES)).await?;
            self.wait_visible(cx, "rich-body").await?;
            cx.update_window(self.handle, |_, window, cx| -> Result<()> {
                let position = window
                    .shot_element_bounds("rich-body")
                    .context("missing notebook")?
                    .center();
                window.dispatch_event(
                    PlatformInput::Scroll(gpui_kit::ScrollEvent {
                        position,
                        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-360.))),
                        ..Default::default()
                    }),
                    cx,
                );
                Ok(())
            })??;
            self.check_notebook_scroll(cx).await?;
            self.click(cx, "workspace-home")?;
            self.check_order(cx, &dir, &PINS)?;
        } else if restart == "1" {
            self.check_order(cx, &dir, &PINS)?;
            ensure!(
                self.update(cx, |v, _, _| {
                    let items = v.research.recent();
                    items.len() == 4
                        && matches!(&items[0].resource, Resource::File { file }
                    if file.locator.relative_path.ends_with(NOTES))
                })?,
                "Startup or a watch reordered history"
            );
            self.capture_home(cx, "home").await?;
            self.check_recent_work(cx).await?;
            self.desk_open(cx, 0).await?;
            self.wait_visible(cx, "files-main-row-Cargo.toml").await?;
            self.capture(cx, "desk-repo.png")?;
            self.click(cx, "workspace-home")?;
            for (i, path) in [(1, SOURCE), (5, NOTES), (3, SPEC), (4, TESTS), (2, PROOF)] {
                self.desk_text(cx, i, &dir.join(path)).await?;
                if path == NOTES {
                    self.check_notebook_scroll(cx)
                        .await
                        .context("restored note viewport")?;
                }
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
                    self.desk_text(cx, i, &dir.join(path)).await?;
                }
                self.check_project_line(cx, &dir, path, true).await?;
                self.click(cx, "workspace-home")?;
            }
            self.desk_open(cx, 6).await?;
            self.wait_editor(cx, "compiled PDF", |viewer, cx| {
                viewer
                    .remote_pdf()
                    .is_some_and(|pdf| pdf.read(cx).page_ready(0))
            })
            .await?;
            self.capture(cx, "desk-pdf.png")?;
            self.set_pdf_anchor(cx, PAPER_POSITION).await?;
            self.click(cx, "workspace-home")?;
            self.scroll_area_to(cx, "desk-home", &["desk-add"])?;
            self.click(cx, "desk-add")?;
            self.desk_choose(cx, &dir.join("Seminar.tex")).await?;
            self.desk_open(cx, 7).await?;
            self.wait_visible(cx, "beamer-free").await?;
            self.click(cx, "sudare")?;
            self.key(cx, "ctrl-end")?;
            self.check_beamer_caret(cx)
                .await
                .context("initial Beamer selection")?;
            self.click(cx, "workspace-home")?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.click(cx, "desk-remove-7")?;
            self.scroll_area_to(cx, "desk-home", &["desk-add"])?;
            self.click(cx, "desk-add")?;
            self.desk_choose(cx, &dir.join("Means.pdf")).await?;
            self.scroll_area_to(cx, "desk-home", &["desk-open-pin-7"])?;
            fs::rename(dir.join("Means.pdf"), dir.join("moved.pdf"))?;
            self.scroll_area_to(cx, "desk-home", &["desk-open-pin-7"])?;
            self.click(cx, "desk-open-pin-7")?;
            self.wait_visible(cx, "desk-missing").await?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
            self.capture(cx, "desk-missing.png")?;
            for index in [7, 6, 1] {
                let id = format!("desk-remove-{index}");
                self.scroll_area_to(cx, "desk-home", &[&id])?;
                self.click(cx, &id)?;
            }
            // After restart, reach the source via recent edits and the spec via
            // a closed pin. The proof, two notebooks and PDF stay open.
            for path in [SOURCE, SPEC] {
                self.close_project_tab(cx, &dir.join(path)).await?;
            }
            self.check_order(cx, &dir, &[REPO, PROOF, SPEC, TESTS, NOTES])?;
        } else if restart == "2" {
            let slides = self.project_tab(cx, &dir.join("Seminar.tex"))?;
            self.update(cx, |v, w, cx| v.activate_tab(slides, w, cx))?;
            self.check_beamer_caret(cx).await?;
            self.click(cx, "workspace-home")?;
            self.close_project_tab(cx, &dir.join("Seminar.tex")).await?;
            // Leave just the two projects on the desk. The memo and slides
            // retain their original content when their suggestions are removed.
            for id in ["desk-dismiss-reading-0", "desk-dismiss-writing-1"] {
                self.scroll_area_to(cx, "desk-home", &[id])?;
                self.click(cx, id)?;
            }
            self.scroll_area_to(cx, "desk-home", &["desk-files"])?;
            self.capture_home(cx, "projects").await?;
            self.scroll_area_to(cx, "desk-home", &["desk-remove-0"])?;
            self.click(cx, "desk-remove-0")?;
            self.open_project_source(cx, &dir).await?;
            self.click(cx, "workspace-home")?;
            let index = self.project_tab(cx, &dir.join(PDF))?;
            self.update(cx, |v, w, cx| v.activate_tab(index, w, cx))?;
            self.check_pdf_anchor(cx, PAPER_POSITION).await?;
            self.click(cx, "workspace-home")?;
            for (pin, path) in [(1, SPEC), (3, NOTES), (2, TESTS), (0, PROOF)] {
                self.desk_text(cx, pin, &dir.join(path)).await?;
                self.check_project_line(cx, &dir, path, false).await?;
                self.click(cx, "workspace-home")?;
            }
            let paper = self.project_tab(cx, &dir.join(PAPER))?;
            self.update(cx, |v, w, cx| v.activate_tab(paper, w, cx))?;
            self.check_paper_caret(cx).await?;
            self.click(cx, "workspace-home")?;
            self.check_pdf_rebuild(cx, &dir).await?;
            let (handle, view) = cx.update(|cx| {
                gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                    cx.new(|cx| Client::new(address, None, window, cx))
                })
            })?;
            let second = Runner {
                handle: handle.into(),
                view,
                actions: Default::default(),
                output: self.output.clone(),
            };
            second
                .wait(cx, "second window", |v| v.tabs_available())
                .await?;
            second.update(cx, |v, window, cx| v.open_research(true, window, cx))?;
            second.scroll_area_to(cx, "desk-home", &["desk-clear-history"])?;
            second.click(cx, "desk-clear-history")?;
            second.assert_visible(cx, "desk-clear-history", false)?;
            second.update(cx, |_, w, _| w.remove_window())?;
            self.update(cx, |v, w, cx| v.open_research(true, w, cx))?;
            self.assert_visible(cx, "desk-clear-history", false)?;
            ensure!(self.update(cx, |v, _, _| !v.tabs.is_empty()
                && v.research.recent().is_empty())?);
            self.check_order(cx, &dir, &PINS[2..6])?;
            self.focus_editor_window(cx).await?;
            for path in [SOURCE, PAPER, PDF] {
                self.close_project_tab(cx, &dir.join(path)).await?;
            }
            self.write_book(cx, &dir).await?;
        } else {
            ensure!(restart == "3");
            self.resume_book(cx, &dir).await?;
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

    fn project_tab(&self, cx: &mut AsyncApp, file: &Path) -> Result<usize> {
        self.update(cx, |v, _, _| {
            v.tabs.iter().position(|tab| {
                tab.document
                    .as_ref()
                    .is_some_and(|d| Path::new(&d.locator.relative_path) == file)
            })
        })?
        .with_context(|| format!("Missing tab for {}", file.display()))
    }

    async fn close_project_tab(&self, cx: &mut AsyncApp, file: &Path) -> Result<()> {
        let index = self.project_tab(cx, file)?;
        self.click(cx, &format!("close-tab-{index}"))?;
        self.wait(cx, "closed project tab", |v| {
            v.tabs_available()
                && !v.tabs.iter().any(|tab| {
                    tab.document
                        .as_ref()
                        .is_some_and(|d| Path::new(&d.locator.relative_path) == file)
                })
        })
        .await
    }

    async fn open_project_source(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        self.scroll_area_to(cx, "desk-home", &["desk-open-writing-0"])?;
        self.click(cx, "desk-open-writing-0")?;
        self.check_project_line(cx, dir, SOURCE, false).await
    }

    async fn check_project_line(
        &self,
        cx: &mut AsyncApp,
        dir: &Path,
        path: &str,
        set: bool,
    ) -> Result<()> {
        self.check_source_line(cx, &dir.join(path), stopping_line(path), set)
            .await
    }

    async fn check_source_line(
        &self,
        cx: &mut AsyncApp,
        file: &Path,
        line: usize,
        set: bool,
    ) -> Result<()> {
        let text = fs::read_to_string(file)?;
        let expected = text
            .split_inclusive('\n')
            .take(line)
            .map(str::len)
            .sum::<usize>()
            - 1;
        if set {
            if file.extension().is_some_and(|ext| ext == "md") {
                self.click(cx, "toggle-document-source")?;
            }
            self.end_of_source_line(cx, line).await?;
        }
        self.wait_editor(
            cx,
            &format!("{} line {line} at byte {expected}", file.display()),
            |v, cx| {
                v.shot_source_input().is_some_and(|s| {
                    let input = s.read(cx);
                    input.text() == text.as_str() && input.cursor() == expected
                })
            },
        )
        .await
    }

    async fn end_of_source_line(&self, cx: &mut AsyncApp, line: usize) -> Result<()> {
        self.wait_visible(cx, "document-source-editor").await?;
        self.key(cx, "ctrl-home")?;
        for _ in 1..line {
            self.key(cx, "down")?;
        }
        self.key(cx, "end")
    }

    async fn check_notebook_scroll(&self, cx: &mut AsyncApp) -> Result<()> {
        use crate::research::recent::Spot;
        self.wait_editor(cx, "reading halfway through the rendered notes", |v, cx| {
            matches!(v.desk_place(cx).map(|p| p.spot),
                Some(Spot::Body { offset }) if (f32::from(offset.point().y) + 360.).abs() < 1.)
        })
        .await
    }

    async fn check_paper_caret(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait_editor(cx, "manuscript caret after the second example", |v, cx| {
            v.shot_manuscript().is_some_and(|m| {
                let manuscript = m.read(cx);
                manuscript.source()[..manuscript.selection().head.byte]
                    .trim_end()
                    .ends_with("the result is 2.")
            })
        })
        .await
    }

    async fn check_pdf_rebuild(&self, cx: &mut AsyncApp, dir: &Path) -> Result<()> {
        use sha2::{Digest, Sha256};
        let file = dir.join(PDF);
        let index = self.project_tab(cx, &file)?;
        let source = self.project_tab(cx, &dir.join(SOURCE))?;
        self.update(cx, |v, w, cx| v.activate_tab(source, w, cx))?;
        self.check_project_line(cx, dir, SOURCE, false).await?;
        let history = |v: &Client| serde_json::to_vec(v.research.recent());
        let before = self.update(cx, |v, _, _| history(v))??;
        // The existing PDF watch sees two builds while the user stays in Rust.
        // An unrelated build output must never be discovered by the desk.
        fs::write(dir.join("mm-CLT/Means.aux"), "synthetic auxiliary file")?;
        fs::write(dir.join("mm-CLT/Other.pdf"), MANUSCRIPT_PDF)?;
        // First replace both pages with a one-page draft. Then exercise a
        // metadata-only rebuild with the original two pages still intact.
        let draft = include_bytes!("../../../../../tests/fixtures/pdf-audit/valid.pdf");
        let mut revised = MANUSCRIPT_PDF.to_vec();
        revised.extend_from_slice(b"\n% Synthetic rebuild\n");
        for bytes in [draft.as_slice(), revised.as_slice()] {
            let revision = format!("{:x}", Sha256::digest(bytes));
            fs::write(dir.join("mm-CLT/build.tmp"), bytes)?;
            fs::rename(dir.join("mm-CLT/build.tmp"), &file)?;
            let started = Instant::now();
            while !self.update(cx, |v, _, cx| {
                v.tabs[index]
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.read(cx).desk_revision() == Some(&revision))
            })? {
                ensure!(
                    started.elapsed() < Duration::from_secs(12),
                    "PDF watch missed {revision}"
                );
                smol::Timer::after(Duration::from_millis(20)).await;
            }
            self.check_project_line(cx, dir, SOURCE, false).await?;
            ensure!(
                self.update(cx, |v, _, _| history(v))?? == before,
                "Background build changed an entry, position or visit order"
            );
        }
        self.click(cx, "workspace-home")?;
        self.close_project_tab(cx, &file).await?;
        ensure!(
            self.update(cx, |v, _, _| history(v))?? == before,
            "Closing a rebuilt PDF changed recent work"
        );
        // The new PDF still has page two. Clamping an old page number would
        // silently jump to a plausible but unverified location.
        self.scroll_area_to(cx, "desk-home", &["desk-open-reading-0"])?;
        self.click(cx, "desk-open-reading-0")?;
        let expected = format!("{:x}", Sha256::digest(&revised));
        self.wait_editor(cx, "new PDF edition at its initial position", |v, cx| {
            v.desk_revision() == Some(&expected)
                && v.remote_pdf().is_some_and(|pdf| {
                    let pdf = pdf.read(cx);
                    pdf.page_ready(0)
                        && pdf.page_count() == 2
                        && pdf
                            .reading_position()
                            .is_some_and(|p| p.page == 0 && p.y <= 0.01 && p.zoom != Some(1.7))
                })
        })
        .await?;
        self.capture(cx, "desk-rebuilt-pdf.png")?;
        self.click(cx, "workspace-home")?;
        self.desk_text(cx, 0, &dir.join(PROOF)).await?;
        self.check_project_line(cx, dir, PROOF, false).await?;
        self.click(cx, "workspace-home")
    }

    async fn check_beamer_caret(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait_editor(cx, "second Beamer frame", |v, cx| {
            v.shot_manuscript()
                .is_some_and(|m| m.read(cx).selection().head.byte > 350)
        })
        .await
    }

    async fn set_pdf_anchor(
        &self,
        cx: &mut AsyncApp,
        position: gpui_pdf::ReadingPosition,
    ) -> Result<()> {
        self.update(cx, |v, _, cx| {
            let viewer = v
                .active_document()
                .and_then(Result::ok)
                .context("Missing viewer")?;
            let pdf = viewer.read(cx).remote_pdf().context("Missing PDF")?.clone();
            pdf.update(cx, |pdf, cx| pdf.restore_reading_position(position, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.check_pdf_anchor(cx, position).await
    }

    async fn check_pdf_anchor(
        &self,
        cx: &mut AsyncApp,
        expected: gpui_pdf::ReadingPosition,
    ) -> Result<()> {
        self.wait_editor(cx, "second page and scroll", |viewer, cx| {
            viewer.remote_pdf().is_some_and(|pdf| {
                let pdf = pdf.read(cx);
                pdf.page_ready(expected.page)
                    && pdf.reading_position().is_some_and(|p| {
                        p.page == expected.page
                            && (p.y - expected.y).abs() < 0.02
                            && p.zoom == expected.zoom
                    })
            })
        })
        .await
    }

    async fn check_recent_work(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "desk-open-work-0")?;
        self.check_paper_caret(cx).await?;
        self.click(cx, "workspace-home")?;
        self.click(cx, "desk-add-reading-0")?;
        self.assert_visible(cx, "desk-reading", false)?;
        self.scroll_area_to(cx, "desk-home", &["desk-remove-7"])?;
        self.click(cx, "desk-remove-7")?;
        self.scroll_area_to(cx, "desk-home", &["desk-open-reading-0"])?;
        self.click(cx, "desk-open-reading-0")?;
        self.wait_editor(cx, "different edition starts at zero", |v, cx| {
            v.shot_source_input()
                .is_some_and(|s| s.read(cx).cursor() == 0)
                && v.shot_working_source(cx).starts_with("# Revised methods")
        })
        .await?;
        self.click(cx, "workspace-home")?;
        let index = self
            .update(cx, |v, _, _| v.active_tab)?
            .context("missing active editor")?;
        self.click(cx, &format!("close-tab-{index}"))?;
        self.wait(cx, "close revised file", |v| {
            v.tabs_available() && v.tabs.len() == 2
        })
        .await?;
        self.scroll_area_to(cx, "desk-home", &["desk-dismiss-reading-0"])?;
        self.click(cx, "desk-dismiss-reading-0")?;
        self.assert_visible(cx, "desk-reading", false)?;
        self.click(cx, "desk-open-writing-0")?;
        self.wait(cx, "history reopens memo", |v| {
            v.tabs_available() && !v.research.active
        })
        .await?;
        ensure!(self.update(cx, |v, _, cx| v.tabs[v.active_tab.unwrap()]
            .memo
            .as_ref()
            .is_some_and(
                |m| m.input.read(cx).cursor() == 2 && m.saved_text().starts_with("Morning notes")
            ))?);
        self.click(cx, "workspace-home")?;
        let index = self
            .update(cx, |v, _, _| v.active_tab)?
            .context("missing active editor")?;
        self.click(cx, &format!("close-tab-{index}"))?;
        self.wait(cx, "close restored memo", |v| {
            v.tabs_available() && v.tabs.len() == 2
        })
        .await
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

    async fn pin_projects(&self, cx: &mut AsyncApp, groups: bool) -> Result<()> {
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        if groups {
            self.drag_file(cx, REPO, 1).await?;
        } else {
            self.desk_pin_file(cx, REPO).await?;
        }
        self.desk_enter_folder(cx, REPO).await?;
        for (folder, name) in [
            ("src", "resolve.rs"),
            ("proofs", "Resolve.lean"),
            ("spec", "Scopes.md"),
            (
                "tests",
                if groups {
                    "resolver_tests.rs"
                } else {
                    "Notes.md"
                },
            ),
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
        if groups {
            self.drag_file(cx, "Means.pdf", 7).await?;
        } else {
            self.desk_pin_file(cx, "Means.pdf").await?;
        }
        self.desk_pin_file(cx, "Means.tex").await?;
        self.click(cx, "workspace-home")
    }

    async fn desk_enter_folder(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        let id = format!("files-main-row-{name}");
        self.wait_visible(cx, &id).await?;
        self.click(cx, &id)
    }

    pub(super) async fn desk_open(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        let id = format!("desk-open-pin-{index}");
        // Editing a local question refreshes chat choices. Pin buttons remain
        // disabled until the refresh finishes, even on a desk with no chats.
        self.wait(cx, "desk pin enabled", |v| {
            v.research.active && v.tabs_available()
        })
        .await?;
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
        self.click(cx, "workspace-home")?;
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
        self.click(cx, "workspace-home")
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
        self.key(cx, "ctrl-home")?;
        self.key(cx, "right")?;
        self.key(cx, "right")?;
        ensure!(self.update(cx, |v, _, cx| v.tabs[0]
            .memo
            .as_ref()
            .unwrap()
            .input
            .read(cx)
            .cursor()
            == 2)?);
        self.click(cx, "tab-menu-0")?;
        self.wait_visible(cx, "tab-menu-desk").await?;
        self.click(cx, "tab-menu-desk")?;
        self.click(cx, "workspace-home")?;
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
        self.click(cx, "workspace-home")?;
        self.click(cx, "desk-remove-0")?;
        self.wait_visible(cx, "desk-open-work-0").await?;
        self.click(cx, "close-tab-0")?;
        self.wait(cx, "memo removed from desk", |v| {
            v.tabs.is_empty() && v.tabs_available() && v.research.resources().is_empty()
        })
        .await
    }

    pub(super) async fn desk_pin_file(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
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
                        for group in ["writing", "reading"] {
                            let open = bounds(&format!("desk-open-{group}-0"))?;
                            let pin = bounds(&format!("desk-add-{group}-0"))?;
                            let dismiss = bounds(&format!("desk-dismiss-{group}-0"))?;
                            ensure!(
                                open.right() <= pin.left()
                                    && pin.right() <= dismiss.left()
                                    && dismiss.right() <= w.viewport_size().width
                                    && dismiss.size.height >= px(44.)
                            );
                        }
                        for i in 0..PINS.len() {
                            let Some(open) = w.shot_element_bounds(&format!("desk-open-pin-{i}"))
                            else {
                                continue;
                            };
                            if open.size.height < px(58.) {
                                continue;
                            }
                            let remove = bounds(&format!("desk-remove-{i}"))?;
                            ensure!(
                                open.right() <= remove.left()
                                    && remove.right() <= w.viewport_size().width
                                    && open.size.height >= px(44.),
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
