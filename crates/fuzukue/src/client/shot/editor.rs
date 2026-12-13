use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentRecoveryNotice, DocumentWriteOutcome};
use gpui_kit::{AppContext as _, AsyncApp, Bounds, ClipboardItem, Pixels};

use crate::rich_document::Viewer;

use super::Runner;

const PAPER: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor.tex");
const PAPER_SECTION: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor-section.tex");
const PAPER_EXAMPLE: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor-example.tex");
const PAPER_FORMULA: &str = "a^2 + b^2 = c^2";
const EXAMPLE_FORMULA: &str = r"\(3^2+4^2=5^2\)";

const INTRODUCTION: &str = "# 序論\n\nこの研究では、資料を読みながら文章を組み立てる作業に注目する。関連する議論を整理し、問題の位置づけを明らかにする。\n\n<fuzukue:markdown id=\"question\" origin=\"reference.md#L3\">\nまず先行研究の観点を確認し、次に本稿で扱う問いを述べる。\n</fuzukue:markdown>\n\n数式の例：$a^2 + b^2 = c^2$\n\n## 調査の構成\n\n- 関連する資料から論点を抜き出す。\n- 問いを整理し、次節で比較の方法を述べる。\n";

pub(super) fn prepare_fixture(dir: &Path) -> Result<PathBuf> {
    let introduction = dir.join("introduction.md");
    fs::write(&introduction, INTRODUCTION)?;
    fs::write(
        dir.join("methods.md"),
        "# 方法\n\n対象となる資料を読み、研究ごとに使われている定義と測定条件を記録する。条件が一致する例を比較する。\n\n## 比較の手順\n\n- 記録を定義と測定に分ける。\n- 同じ条件で得られた結果を表にまとめる。\n\n<fuzukue:markdown id=\"method-summary\">\n方法の要約。\n</fuzukue:markdown>\n",
    )?;
    fs::write(
        dir.join("reference.pdf"),
        include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"),
    )?;
    fs::write(dir.join("reference.md"), "# 関連資料\n\n参考文献の要約。\n")?;
    fs::write(
        dir.join("average.rs"),
        "fn average(a: f64, b: f64) -> f64 {\n    (a + b) / 2.0\n}\n",
    )?;
    fs::write(dir.join("paper-editor.tex"), PAPER)?;
    fs::write(dir.join("paper-editor-section.tex"), PAPER_SECTION)?;
    fs::write(dir.join("paper-editor-example.tex"), PAPER_EXAMPLE)?;
    let mut noise = 42u32;
    let image = image::RgbImage::from_fn(640, 400, |x, y| {
        noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
        image::Rgb([
            (x / 3) as u8 ^ (noise >> 24) as u8,
            (y / 2) as u8,
            (noise >> 16) as u8,
        ])
    });
    let image_path = dir.join("reference.png");
    image.save(&image_path)?;
    ensure!(
        fs::metadata(&image_path)?.len() > 384 * 1024,
        "Image must exercise multiple chunks"
    );
    Ok(introduction)
}

impl Runner {
    pub(super) async fn verify_editor_workspace(
        &self,
        introduction: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let dir = introduction
            .parent()
            .context("Missing editor fixture directory")?
            .canonicalize()?;
        self.wait(cx, "editor fixture document", |view| {
            !view.fetching && view.active_tab == Some(0) && view.tabs.len() == 1
        })
        .await?;
        let intro_viewer = self
            .update(cx, |view, _, _| view.tabs[0].viewer.clone())?
            .context("Missing introduction editor")?;
        self.wait_editor(cx, "initial document content", |viewer, _| {
            viewer.shot_content_ready()
        })
        .await?;
        ensure!(
            self.editor_element(cx, "document-toolbar")?
                && self.editor_element(cx, "toggle-document-source")?,
            "Missing Markdown source switch"
        );
        ensure!(
            !self.editor_element(cx, "document-reference-pane")?,
            "Unexpected reference pane"
        );

        self.click(cx, "toggle-document-reference")?;
        let pdf = dir.join("reference.pdf");
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_file(cx, &dir, "reference.pdf").await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "stage2-rendered-with-pdf.png")?;

        let block_offset = INTRODUCTION.find("<fuzukue:markdown").unwrap();
        self.click(cx, &format!("origin-{block_offset}"))?;
        self.wait_document_button(cx, "original-text").await?;
        self.capture(cx, "document-linked-original.png")?;
        self.click(cx, "close-original")?;

        self.click(cx, "toggle-document-source")?;
        ensure!(
            self.update(cx, |_, _, cx| intro_viewer.read(cx).shot_working_source(cx))?
                == INTRODUCTION,
            "Source mode did not preserve the complete original text"
        );
        self.click(cx, "toggle-document-source")?;
        self.click(cx, "edit-question")?;
        self.key(cx, "down")?;
        self.key(cx, "end")?;
        self.paste_editor(cx, "（下書き）")?;
        self.click(cx, "toggle-document-source")?;
        ensure!(
            self.editor_element(cx, "document-source-editor")?,
            "Source mode did not open"
        );
        ensure!(
            self.update(cx, |_, _, cx| intro_viewer
                .read(cx)
                .shot_working_source(cx)
                .contains("（下書き）"))?,
            "Switching to source lost the rich block draft"
        );
        self.capture(cx, "stage2-source-with-pdf.png")?;

        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, "\n追加の段落。\n")?;
        self.click(cx, "toggle-document-source")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                let viewer = intro_viewer.read(cx);
                let source = viewer.shot_working_source(cx);
                viewer.has_unsaved_changes(cx)
                    && source.contains("（下書き）")
                    && source.ends_with("追加の段落。\n")
            })?,
            "The rendered view did not receive both edits"
        );
        ensure!(
            fs::read_to_string(introduction)? == INTRODUCTION,
            "Switching views saved a draft"
        );
        self.click(cx, "save-document-source")?;
        self.wait_editor(cx, "source save receipt", |viewer, cx| {
            !viewer.saving() && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        let saved = fs::read_to_string(introduction)?;
        ensure!(
            saved.contains("（下書き）") && saved.ends_with("追加の段落。\n"),
            "Shared draft was not saved"
        );
        ensure!(
            !self.update(cx, |_, _, cx| intro_viewer.read(cx).has_unsaved_changes(cx))?,
            "Saved draft stayed dirty"
        );
        self.click(cx, "toggle-document-source")?;
        let saved = format!("{saved}\nA clean remote update.\n");
        fs::write(introduction, &saved)?;
        self.wait_editor(cx, "clean source refreshed by WatchFile", |viewer, cx| {
            !viewer.has_unsaved_changes(cx) && viewer.shot_working_source(cx) == saved
        })
        .await?;

        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, &dir, "methods.md").await?;
        self.wait(cx, "second document", |view| view.active_tab == Some(1))
            .await?;
        self.wait_editor(cx, "second document content", |viewer, _| {
            viewer.shot_content_ready()
        })
        .await?;
        ensure!(
            !self.editor_element(cx, "document-source-editor")?,
            "Second document inherited source mode"
        );
        ensure!(
            !self.editor_element(cx, "document-reference-pane")?,
            "Second document inherited an open pane"
        );
        self.click(cx, "edit-method-summary")?;
        self.key(cx, "down")?;
        self.key(cx, "end")?;
        self.paste_editor(cx, "（ブロック保存）")?;
        self.click(cx, "save-rich-block")?;
        self.wait_editor(cx, "block save receipt", |viewer, cx| {
            viewer.shot_notice_contains("fuzukue-client-document-saved")
                && !viewer.saving()
                && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        let methods = fs::read_to_string(dir.join("methods.md"))?;
        ensure!(
            methods.contains("（ブロック保存）"),
            "Block save did not reach Toryo"
        );

        self.click(cx, "toggle-document-reference")?;
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_file(cx, &dir, "reference.md").await?;
        self.wait_editor(cx, "Markdown reference", |viewer, cx| {
            viewer.shot_document_reference_ready(cx)
        })
        .await?;
        self.capture(cx, "stage2-rich-reference.png")?;
        self.click(cx, "toggle-document-reference")?;
        self.capture(cx, "stage2-switched-document.png")?;
        self.close_sidebar_tab(cx, 1).await?;
        self.wait(cx, "second document closed", |view| {
            !view.tab_busy && view.tabs.len() == 1
        })
        .await?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "second document restored", |view| {
            !view.tab_busy && view.active_tab == Some(1)
        })
        .await?;
        ensure!(
            !self.editor_element(cx, "document-reference-pane")?,
            "Reopening lost the closed pane state"
        );

        self.select_sidebar_tab(cx, 0).await?;
        ensure!(
            self.editor_element(cx, "document-source-editor")?,
            "First document lost source mode"
        );
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "stage2-switched-back.png")?;
        self.close_sidebar_tab(cx, 0).await?;
        self.wait(cx, "first document closed", |view| {
            !view.tab_busy && view.tabs.len() == 1
        })
        .await?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "first document restored", |view| {
            !view.tab_busy && view.tabs.len() == 2 && view.active_tab == Some(0)
        })
        .await?;
        self.wait_for_pdf(cx).await?;
        ensure!(
            self.editor_element(cx, "document-source-editor")?,
            "Reopening lost source mode"
        );

        // A write conflict keeps the source draft and the external file intact.
        let external = format!("{saved}\nAn external edit.\n");
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, "\nLocal draft.")?;
        fs::write(introduction, &external)?;
        self.click(cx, "save-document-source")?;
        self.wait_editor(cx, "source save conflict", |viewer, cx| {
            viewer.has_unsaved_changes(cx)
                && viewer.shot_notice_contains("fuzukue-client-document-save-conflict")
        })
        .await?;
        self.capture(cx, "document-save-conflict.png")?;
        ensure!(
            fs::read_to_string(introduction)? == external,
            "Source save overwrote an external edit"
        );
        ensure!(
            self.editor_element(cx, "save-document-source")?,
            "Source save lost a conflicting draft"
        );

        self.close_sidebar_tab(cx, 0).await?;
        self.click(cx, "discard-and-close")?;
        self.wait(cx, "document closed after discard", |view| {
            !view.tab_busy && view.tabs.len() == 1
        })
        .await?;
        fs::remove_file(&pdf)?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "document restored with missing reference", |view| {
            !view.tab_busy && view.tabs.len() == 2
        })
        .await?;
        self.wait_editor(cx, "missing PDF notice", |viewer, cx| {
            viewer.shot_reference_missing(cx)
        })
        .await?;
        fs::write(
            &pdf,
            include_bytes!(
                "../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"
            ),
        )?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "document-reference-recovered.png")?;

        // A recovery receipt leaves the draft in the editor. The next save can
        // proceed after the user has checked the workspace copy.
        let recovery_path = ".fuzukue-recovery-fixture/previous.md";
        fs::create_dir(dir.join(".fuzukue-recovery-fixture"))?;
        fs::write(dir.join(recovery_path), &external)?;
        let outcome_file = PathBuf::from(
            std::env::var_os("FUZUKUE_SHOT_SAVE_OUTCOME")
                .context("Missing recovery outcome fixture")?,
        );
        let outcome = DocumentWriteOutcome::RecoveryNeeded {
            notice: DocumentRecoveryNotice {
                recovery_path: recovery_path.into(),
                message: "Fixture recovery request".into(),
            },
        };
        fs::write(&outcome_file, serde_json::to_vec(&outcome)?)?;
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, "\nRecovery draft.")?;
        self.click(cx, "save-document-source")?;
        self.wait_editor(cx, "save recovery notice", |viewer, cx| {
            viewer.has_unsaved_changes(cx) && viewer.shot_notice_mentions(recovery_path)
        })
        .await?;
        ensure!(
            fs::read_to_string(introduction)? == external,
            "Recovery receipt changed the original"
        );
        self.capture(cx, "document-save-recovery.png")?;
        self.click(cx, "save-document-source")?;
        self.wait_editor(cx, "save after recovery", |viewer, cx| {
            !viewer.saving() && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(fs::read_to_string(introduction)?.ends_with("Recovery draft."));

        self.click(cx, "pick-document-reference")?;
        self.pick_editor_file(cx, &dir, "reference.png").await?;
        self.wait_document_button(cx, "document-image").await?;
        self.capture(cx, "document-image-reference.png")?;

        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, &dir, "average.rs").await?;
        self.wait(cx, "source-only document", |view| {
            view.active_tab == Some(2)
        })
        .await?;
        self.wait_document_button(cx, "document-source-editor")
            .await?;
        ensure!(
            self.editor_element(cx, "document-source-editor")?,
            "Code did not open in source mode"
        );
        ensure!(
            !self.editor_element(cx, "toggle-document-source")?,
            "Code offered a source switch"
        );
        self.capture(cx, "stage2-source-only.png")?;

        // Keep the last included example in frame with the reference PDF open.
        let previous_size = self.update(cx, |_, window, _| {
            let previous = window.viewport_size();
            window.resize(gpui_kit::size(gpui_kit::px(1140.), gpui_kit::px(880.)));
            previous
        })?;
        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, &dir, "paper-editor.tex").await?;
        self.wait(cx, "TeX document", |view| view.active_tab == Some(3))
            .await?;
        self.wait_document_button(cx, "toggle-document-source")
            .await?;
        ensure!(
            !self.editor_element(cx, "document-source-editor")?,
            "TeX opened in source mode"
        );
        let before = format!("\\[\n{PAPER_FORMULA}\n\\]");
        self.wait_tex_formula(cx, &before).await?;
        self.wait_tex_formula(cx, r"\(\len{u+v}\)").await?;
        self.click(cx, "toggle-document-reference")?;
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_file(cx, &dir, "reference.pdf").await?;
        self.wait_for_pdf(cx).await?;
        self.wait_tex_formula(cx, EXAMPLE_FORMULA).await?;
        self.capture(cx, "paper-editor-preview.png")?;

        let bounds = self.wait_tex_formula(cx, &before).await?;
        cx.update_window(self.handle, |_, window, cx| super::click_at(window, cx, bounds.center()))?;
        self.wait(cx, "included TeX tab", |view| view.active_tab == Some(4)).await?;
        self.wait_editor(cx, "clicked formula mapped to its included source", |viewer, cx| {
            viewer.command_context(cx).is_some_and(|context| {
                context.base.text == PAPER_SECTION && context.selection.is_some_and(|range| {
                    PAPER_SECTION.get(range.start..range.end) == Some(before.as_str())
                })
            })
        }).await?;
        self.focus_editor_window(cx).await?;
        self.capture(cx, "paper-editor-click-to-edit.png")?;

        let edited = "\\[\nx^2 + y^2 = z^2\n\\]";
        let saved = PAPER_SECTION.replace(&before, edited);
        ensure!(
            self.update(cx, |view, window, cx| {
                view.active_tab
                    .and_then(|index| view.tabs[index].viewer.as_ref())
                    .and_then(|viewer| viewer.read(cx).edit_focus(cx))
                    .is_some_and(|focus| focus.is_focused(window))
            })?,
            "Clicking the TeX formula did not focus its source editor"
        );
        self.paste_editor(cx, edited)?;
        self.wait_editor(cx, "the edited TeX draft", |viewer, cx| {
            viewer.has_unsaved_changes(cx) && viewer.shot_working_source(cx) == saved
        })
        .await?;
        ensure!(fs::read_to_string(dir.join("paper-editor-section.tex"))? == PAPER_SECTION, "TeX draft reached disk before save");
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "TeX save receipt", |viewer, cx| {
            viewer.shot_notice_contains("fuzukue-client-document-saved")
                && !viewer.saving() && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(fs::read_to_string(dir.join("paper-editor-section.tex"))? == saved, "TeX save changed bytes outside the selected range");
        ensure!(fs::read_to_string(dir.join("paper-editor.tex"))? == PAPER, "TeX save changed the main manuscript");
        ensure!(fs::read_to_string(dir.join("paper-editor-example.tex"))? == PAPER_EXAMPLE, "TeX save changed a sibling include");
        // Switch back to the existing preview without reopening the manuscript.
        self.click(cx, "tab-3")?;
        self.wait(cx, "main TeX tab", |view| view.active_tab == Some(3)).await?;
        self.wait_tex_formula(cx, edited).await?;
        self.wait_tex_formula(cx, EXAMPLE_FORMULA).await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "paper-editor-saved.png")?;
        self.update(cx, |_, window, _| window.resize(previous_size))?;

        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, &dir, "reference.png").await?;
        self.wait(cx, "image tab", |view| view.active_tab == Some(5))
            .await?;
        self.wait_document_button(cx, "document-image").await?;
        self.capture(cx, "document-image-tab.png")?;
        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, &dir, "reference.pdf").await?;
        self.wait(cx, "PDF tab", |view| view.active_tab == Some(6))
            .await?;
        self.wait_editor(cx, "PDF tab rendered", |viewer, cx| {
            viewer
                .remote_pdf()
                .is_some_and(|pdf| pdf.read(cx).page_ready(0))
        })
        .await?;
        self.capture(cx, "document-pdf-tab.png")?;
        Ok(())
    }

    pub(super) fn editor_element(&self, cx: &mut AsyncApp, id: &str) -> Result<bool> {
        Ok(self.editor_bounds(cx, id)?.is_some())
    }

    fn editor_bounds(&self, cx: &mut AsyncApp, id: &str) -> Result<Option<Bounds<Pixels>>> {
        Ok(cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.shot_element_bounds(id)
        })?)
    }

    pub(super) fn paste_editor(&self, cx: &mut AsyncApp, text: &str) -> Result<()> {
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.into()))
        })?;
        self.key(cx, "ctrl-v")
    }

    pub(super) async fn pick_reference_file(&self, cx: &mut AsyncApp, path: &str) -> Result<()> {
        self.click(cx, "pick-document-reference")?;
        self.select_fixture_toryo(cx).await?;
        let id = format!("document-entry:{path}");
        self.wait_document_button(cx, &id).await?;
        self.click(cx, &id)
    }

    async fn select_fixture_toryo(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait_document_button(cx, "document-toryo:fixture-toryo").await?;
        self.click(cx, "document-toryo:fixture-toryo")
    }

    async fn pick_editor_file(&self, cx: &mut AsyncApp, dir: &Path, name: &str) -> Result<()> {
        self.select_fixture_toryo(cx).await?;
        // Wait for a row near the top before scrolling to the requested entry.
        let introduction = format!("document-entry:{}", dir.join("introduction.md").display());
        self.wait_document_button(cx, &introduction).await?;
        let id = format!("document-entry:{}", dir.join(name).display());
        self.scroll_area_to(cx, "document-folder-list", &[&id])?;
        self.click(cx, &id)
    }

    async fn wait_editor(
        &self,
        cx: &mut AsyncApp,
        description: &str,
        ready: impl Fn(&Viewer, &gpui_kit::App) -> bool,
    ) -> Result<()> {
        let started = Instant::now();
        loop {
            if self.update(cx, |view, _, cx| {
                view.active_tab
                    .and_then(|index| view.tabs[index].viewer.as_ref())
                    .is_some_and(|viewer| ready(viewer.read(cx), cx))
            })? {
                return Ok(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Waiting for {description}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    // Xvfb has no window manager. GPUI only paints selection paths for
    // an active window, even when the input itself already has focus.
    async fn focus_editor_window(&self, cx: &mut AsyncApp) -> Result<()> {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        let xid = cx.update_window(self.handle, |_, window, _| -> Result<_> {
            Ok(match window.window_handle()?.as_raw() {
                RawWindowHandle::Xcb(handle) => u64::from(handle.window.get()),
                RawWindowHandle::Xlib(handle) => handle.window as u64,
                _ => anyhow::bail!("Expected an X11 window"),
            })
        })??;
        let status = std::process::Command::new("python3")
            .args(["-c", include_str!("../../../../../tests/shots/x11-focus.py")])
            .arg(xid.to_string())
            .status()?;
        ensure!(status.success(), "Failed to focus the Xvfb editor window");
        let start = Instant::now();
        while !cx.update_window(self.handle, |_, window, _| window.is_window_active())? {
            ensure!(start.elapsed() < Duration::from_secs(3), "Editor window stayed inactive");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        Ok(())
    }

    async fn wait_tex_formula(&self, cx: &mut AsyncApp, source: &str) -> Result<Bounds<Pixels>> {
        let started = Instant::now();
        loop {
            let bounds = cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                let preview = window.shot_element_bounds("document-tex-preview")?;
                let client = self.view.read(cx);
                client.active_tab
                    .and_then(|index| client.tabs[index].viewer.as_ref())
                    .and_then(|viewer| viewer.read(cx).shot_tex_bounds(source, cx))
                    .filter(|b| b.top() >= preview.top() && b.bottom() <= preview.bottom()
                        && b.left() >= preview.left() && b.right() <= preview.right())
            })?;
            if let Some(bounds) = bounds {
                return Ok(bounds);
            }
            if started.elapsed() >= Duration::from_secs(12) {
                self.capture(cx, "paper-error.png")?;
                anyhow::bail!("Waiting for SudaRe formula {source}");
            }
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    async fn wait_for_pdf(&self, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            let pane = self.editor_bounds(cx, "document-reference-pane")?;
            if self.update(cx, |view, _, cx| {
                let viewer = view
                    .active_tab
                    .and_then(|index| view.tabs[index].viewer.as_ref());
                viewer
                    .zip(pane)
                    .is_some_and(|(viewer, pane)| viewer.read(cx).shot_pdf_ready(pane, cx))
            })? {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Waiting for reference PDF"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }
}
