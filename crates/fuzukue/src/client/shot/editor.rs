use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentRecoveryNotice, DocumentWriteOutcome};
use gpui_kit::{
    point, AppContext as _, AsyncApp, Bounds, ClipboardItem, EntityInputHandler as _, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, TouchPhase,
};

use crate::rich_document::Viewer;

use super::Runner;

mod comments;
mod math_audit;
mod split_tex;
mod tex_profile;
mod wrapped;
mod yumark;
mod yumark_app;

const SLIDES: &str = include_str!("../../../../../tests/shots/fixtures/beamer-editor.tex");
const PAPER: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor.tex");
const PAPER_SECTION: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor-section.tex");
const PAPER_EXAMPLE: &str = include_str!("../../../../../tests/shots/fixtures/paper-editor-example.tex");
const PAPER_FORMULA: &str = "a^2 + b^2 = c^2";
const EXAMPLE_FORMULA: &str = r"\(3^2+4^2=5^2\)";

const INTRODUCTION: &str = "# 序論\n\nこの研究では、資料を読みながら文章を組み立てる作業に注目する。関連する議論を整理し、問題の位置づけを明らかにする。\n\n<fuzukue:markdown id=\"question\" origin=\"reference.md#L3\">\nまず先行研究の観点を確認し、次に本稿で扱う問いを述べる。\n</fuzukue:markdown>\n\n数式の例：$a^2 + b^2 = c^2$\n\n## 調査の構成\n\n- 関連する資料から論点を抜き出す。\n- 問いを整理し、次節で比較の方法を述べる。\n";

pub(super) fn prepare_fixture(dir: &Path) -> Result<PathBuf> {
    let introduction = dir.join("introduction.md");
    if let Some(book) = std::env::var_os("FUZUKUE_SHOT_YUMARK_APP") {
        fs::write(&introduction, INTRODUCTION)?;
        fs::copy(book, dir.join("book.yu"))?;
        return Ok(introduction);
    }
    if let Some(article) = std::env::var_os("FUZUKUE_SHOT_YUMARK_ARTICLE") {
        fs::write(&introduction, INTRODUCTION)?;
        for entry in fs::read_dir(article)? {
            let entry = entry?;
            if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|ext| ext == "yu") {
                fs::copy(entry.path(), dir.join(entry.file_name()))?;
            }
        }
        return Ok(introduction);
    }
    if std::env::var_os("FUZUKUE_SHOT_MATH_AUDIT").is_some() {
        fs::write(&introduction, INTRODUCTION)?;
        return Ok(introduction);
    }
    if std::env::var_os("FUZUKUE_SHOT_EDITOR_WRAP").is_some() {
        fs::write(&introduction, format!("# 観測記録\n\n{}\n", wrapped::PARAGRAPH))?;
        fs::write(
            dir.join("notes.tex"),
            format!(
                "\\documentclass{{article}}\n\\begin{{document}}\n{}\n\n\\(A\\) は湖畔、\\(B\\) は橋の上の記録を使う。\n\\end{{document}}\n",
                wrapped::PARAGRAPH
            ),
        )?;
        return Ok(introduction);
    }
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
    fs::write(dir.join("slides.tex"), SLIDES)?;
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
    if std::env::var_os("FUZUKUE_SHOT_CITATIONS").is_some() {
        prepare_citations(dir, &introduction)?;
    }
    Ok(introduction)
}

impl Runner {
    fn check_editor_toolbar(&self, cx: &mut AsyncApp) -> Result<Bounds<Pixels>> {
        let bar = self
            .editor_bounds(cx, "document-toolbar")?
            .context("Missing toolbar")?;
        let mut targets = Vec::new();
        for id in [
            "toggle-document-source",
            "current-document-mode",
            "toggle-document-reference",
            "more-document-tools",
            "insert-citation",
            "show-in-pdf",
            "show-citing-locations",
            "save-document-source",
        ] {
            let Some(button) = self.editor_bounds(cx, id)? else {
                continue;
            };
            ensure!(
                button.left() >= bar.left()
                    && button.right() <= bar.right()
                    && button.top() >= bar.top()
                    && button.bottom() <= bar.bottom(),
                "{id} clipped at {button:?} in {bar:?}"
            );
            targets.push(button);
        }
        targets.sort_by_key(|b| b.left());
        ensure!(
            targets.windows(2).all(|pair| pair[0].right() <= pair[1].left()),
            "Overlapping tools"
        );
        ensure!(bar.size.height <= gpui_kit::px(46.), "Toolbar wrapped");
        self.editor_bounds(cx, "save-document-source")?
            .context("Missing save status")
    }

    async fn capture_narrow_editor(&self, cx: &mut AsyncApp, file: &str) -> Result<()> {
        let previous = self.update(cx, |_, window, _| window.viewport_size())?;
        self.resize_scenario(cx, 420., 820.).await?;
        self.check_editor_toolbar(cx)?;
        if let Some(pane) = self.editor_bounds(cx, "document-reference-pane")? {
            let bar = self.editor_bounds(cx, "document-toolbar")?.unwrap();
            ensure!(
                pane.top() >= bar.bottom() && pane.size.width == bar.size.width,
                "Narrow reference should sit below the editor"
            );
        }
        self.capture(cx, file)?;
        self.resize_scenario(cx, previous.width.into(), previous.height.into())
            .await
    }

    pub(super) async fn verify_editor_workspace(&self, introduction: &Path, cx: &mut AsyncApp) -> Result<()> {
        let dir = introduction
            .parent()
            .context("Missing editor fixture directory")?
            .canonicalize()?;
        if std::env::var_os("FUZUKUE_SHOT_QUESTION_RESTART").is_some() {
            return self.verify_question_restart(cx).await;
        }
        self.wait(cx, "editor fixture document", |view| {
            !view.fetching && view.active_tab == Some(0) && view.tabs.len() == 1
        })
        .await?;
        if std::env::var_os("FUZUKUE_SHOT_CITATIONS").is_some() {
            return self.verify_citations(&dir, cx).await;
        }
        let intro_viewer = self
            .update(cx, |view, _, _| view.tabs[0].viewer.clone())?
            .context("Missing introduction editor")?;
        self.wait_editor(cx, "initial document content", |viewer, _| {
            viewer.shot_content_ready()
        })
        .await?;
        if std::env::var_os("FUZUKUE_SHOT_YUMARK_APP").is_some() {
            return self.verify_yumark_app(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_YUMARK_ARTICLE").is_some() {
            return self.verify_yumark(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_MATH_AUDIT").is_some() {
            if std::env::var_os("FUZUKUE_SHOT_TEX_PROFILE").is_some() {
                return self.profile_tex(&dir, cx).await;
            }
            return self.audit_math(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_MANUSCRIPT_COMMENTS").is_some() {
            return self.verify_manuscript_comments(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_EDITOR_WRAP").is_some() {
            return self.verify_wrapped_editors(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_TEX_INPUTS").is_some() {
            return self.verify_split_tex(&dir, cx).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_TEX_PDF").is_some() {
            return self.verify_tex_pdf(&dir, cx).await;
        }
        ensure!(
            self.editor_element(cx, "document-toolbar")?
                && self.editor_element(cx, "toggle-document-source")?,
            "Missing Markdown source switch"
        );
        ensure!(
            !self.editor_element(cx, "document-reference-pane")?,
            "Unexpected reference pane"
        );

        self.capture(cx, "markdown-review.png")?;
        self.focus_editor_window(cx).await?;
        self.click(cx, "toggle-document-source")?;
        self.capture(cx, "markdown-source.png")?;
        self.capture_narrow_editor(cx, "markdown-source-narrow.png")
            .await?;
        let clean = self.check_editor_toolbar(cx)?;
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, &"日本語の段落を推敲する。\n".repeat(48))?;
        self.key(cx, "left")?;
        self.key(cx, "shift-left")?;
        self.key(cx, "shift-left")?;
        ensure!(
            self.check_editor_toolbar(cx)? == clean,
            "Save moved on first edit"
        );
        let position = self
            .update(cx, |_, window, cx| {
                intro_viewer.read(cx).shot_source_position(window, cx)
            })?
            .context("Markdown source lost focus")?;
        ensure!(
            position.1 && position.2.y < gpui_kit::px(0.),
            "Expected a reversed selection in scrolled text"
        );
        self.click(cx, "toggle-document-source")?;
        self.click(cx, "toggle-document-source")?;
        self.capture(cx, "markdown-resumed.png")?;
        ensure!(
            self.update(cx, |_, window, cx| intro_viewer
                .read(cx)
                .shot_source_position(window, cx))?
                == Some(position),
            "Preview reset source selection, focus or scroll"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(
            self.update(cx, |_, _, cx| intro_viewer.read(cx).shot_working_source(cx))? == INTRODUCTION,
            "Undo after preview lost the original text"
        );
        self.click(cx, "toggle-document-source")?;
        self.click(cx, "toggle-document-reference")?;
        let pdf = dir.join("reference.pdf");
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_reference(cx, &dir, "reference.pdf").await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "stage2-rendered-with-pdf.png")?;

        let block_offset = INTRODUCTION.find("<fuzukue:markdown").unwrap();
        self.click(cx, &format!("origin-{block_offset}"))?;
        self.wait_document_button(cx, "original-text").await?;
        self.capture(cx, "document-linked-original.png")?;
        self.click(cx, "close-original")?;

        self.click(cx, "toggle-document-source")?;
        ensure!(
            self.update(cx, |_, _, cx| intro_viewer.read(cx).shot_working_source(cx))? == INTRODUCTION,
            "Source mode did not preserve the complete original text"
        );
        self.click(cx, "toggle-document-source")?;
        self.click(cx, "edit-question")?;
        self.key(cx, "down")?;
        self.key(cx, "end")?;
        self.paste_editor(cx, "（下書き）")?;
        self.wait_document_button(cx, "save-rich-block").await?;
        smol::Timer::after(Duration::from_millis(100)).await;
        self.capture(cx, "markdown-block.png")?;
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
        self.capture_narrow_editor(cx, "markdown-reference-narrow.png").await?;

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
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, "編集中の段落")?;
        self.key(cx, "shift-left")?;
        self.key(cx, "shift-left")?;
        self.check_editor_toolbar(cx)?;
        let tab_position = self.update(cx, |_, window, cx| intro_viewer.read(cx).shot_source_position(window, cx))?
            .context("Expected focused draft before switching tabs")?;

        self.open_editor_file(cx, "methods.md").await?;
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
        self.pick_editor_reference(cx, &dir, "reference.md").await?;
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
        ensure!(
            self.update(cx, |_, window, cx| intro_viewer
                .read(cx)
                .shot_source_position(window, cx))?
                == Some(tab_position),
            "Tab switch reset a Markdown draft"
        );
        self.paste_editor(cx, "原稿")?;
        ensure!(
            self.update(cx, |_, _, cx| intro_viewer.read(cx).shot_working_source(cx))?
                == format!("{saved}編集中の原稿"),
            "Returning to the tab edited the wrong range"
        );
        self.key(cx, "ctrl-z")?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo edits across tabs", |viewer, cx| {
            !viewer.has_unsaved_changes(cx) && viewer.shot_working_source(cx) == saved
        })
        .await?;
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
        self.wait_document_button(cx, "document-compare").await?;
        self.capture(cx, "document-save-conflict.png")?;
        self.click(cx, "document-compare")?;
        self.wait_document_button(cx, "document-conflict-diff").await?;
        self.capture(cx, "document-save-compare.png")?;
        self.click(cx, "document-copy")?;
        self.wait_editor(cx, "local copy receipt", |viewer, cx| {
            viewer.has_unsaved_changes(cx) && viewer.shot_notice_mentions("draft-introduction-")
        }).await?;
        let copies = dirs::download_dir().filter(|dir| dir.is_dir()).or_else(dirs::home_dir)
            .context("Missing isolated copy directory")?;
        let copy = fs::read_dir(copies)?.flatten()
            .find(|file| file.file_name().to_string_lossy().starts_with("draft-introduction-"))
            .context("Missing local draft copy")?;
        ensure!(fs::read_to_string(copy.path())? == format!("{saved}\nLocal draft."));
        self.capture(cx, "document-save-copy.png")?;
        self.click(cx, "document-reload")?;
        self.wait_editor(cx, "reload the external revision", |viewer, cx| {
            !viewer.has_unsaved_changes(cx) && viewer.shot_working_source(cx) == external
        }).await?;
        ensure!(!self.editor_element(cx, "document-compare")?);
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, "\nDiscard me.")?;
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
            include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"),
        )?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "document-reference-recovered.png")?;

        // A recovery receipt leaves the draft in the editor. The next save can
        // proceed after the user has checked the workspace copy.
        let recovery_path = ".fuzukue-recovery-fixture/previous.md";
        fs::create_dir(dir.join(".fuzukue-recovery-fixture"))?;
        fs::write(dir.join(recovery_path), &external)?;
        let outcome_file = PathBuf::from(
            std::env::var_os("FUZUKUE_SHOT_SAVE_OUTCOME").context("Missing recovery outcome fixture")?,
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
        self.key(cx, "ctrl-s")?;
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
        self.pick_editor_reference(cx, &dir, "reference.png").await?;
        self.wait_document_button(cx, "document-image").await?;
        self.capture(cx, "document-image-reference.png")?;

        self.open_editor_file(cx, "average.rs").await?;
        self.wait(cx, "source-only document", |view| view.active_tab == Some(2))
            .await?;
        self.wait_document_button(cx, "document-source-editor").await?;
        ensure!(
            self.editor_element(cx, "document-source-editor")?,
            "Code did not open in source mode"
        );
        ensure!(
            !self.editor_element(cx, "toggle-document-source")?,
            "Code offered a source switch"
        );
        self.capture(cx, "stage2-source-only.png")?;

        self.verify_paper_editor(&dir, cx).await?;

        self.open_editor_file(cx, "reference.png").await?;
        self.wait(cx, "image tab", |view| view.active_tab == Some(4))
            .await?;
        self.wait_document_button(cx, "document-image").await?;
        self.capture(cx, "document-image-tab.png")?;
        self.open_editor_file(cx, "reference.pdf").await?;
        self.wait(cx, "PDF tab", |view| view.active_tab == Some(5))
            .await?;
        self.wait_editor(cx, "PDF tab rendered", |viewer, cx| {
            viewer.remote_pdf().is_some_and(|pdf| pdf.read(cx).page_ready(0))
        })
        .await?;
        self.capture(cx, "document-pdf-tab.png")?;
        self.verify_slides(&dir, cx).await?;

        // Exercise real multi-frame UTF-8 reads and the transition back to editable size.
        let paragraph = "資料を読み、草稿と照らし合わせる。\n";
        let long = "# 調査記録\n\n".to_owned()
            + &paragraph.repeat(fuzukue_server_protocol::MAX_DOCUMENT_BYTES / paragraph.len() + 1);
        let path = dir.join("long.md");
        fs::write(&path, &long)?;
        self.open_editor_file(cx, "long.md").await?;
        self.wait_editor(cx, "read-only manuscript", |viewer, cx| {
            viewer.shot_view_text_matches(&long, cx) && !viewer.is_editable_text()
                && viewer.command_context(cx).is_none()
        }).await?;
        self.wait_document_button(cx, "document-view-text").await?;
        ensure!(!self.editor_element(cx, "toggle-document-source")?);
        self.capture(cx, "document-view-only.png")?;
        self.click(cx, "document-view-text")?;
        self.paste_editor(cx, "attempted change")?;
        self.key(cx, "ctrl-s")?;
        ensure!(self.update(cx, |view, _, cx| view.active_tab
            .and_then(|index| view.tabs[index].viewer.as_ref())
            .is_some_and(|viewer| viewer.read(cx).shot_view_text_matches(&long, cx)))?);
        ensure!(fs::read_to_string(&path)? == long);
        fs::write(&path, INTRODUCTION)?;
        self.wait_editor(cx, "shorter manuscript", |viewer, cx| {
            viewer.is_editable_text() && viewer.shot_working_source(cx) == INTRODUCTION
        }).await?;
        self.verify_long_paper(&dir, cx).await?;
        self.verify_tex_percent_comments(&dir, cx).await?;
        self.verify_lists_and_tables(&dir, cx).await?;
        self.verify_inline_math(&dir, cx).await?;
        self.verify_large_root(&dir, cx).await
    }

    async fn verify_tex_pdf(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::DocumentRoot;
        let paper = dir.join("paper");
        fs::create_dir_all(paper.join("output"))?;
        fs::write(
            paper.join("main.tex"),
            r"\documentclass{article}
\begin{document}
\section{観測記録}
\input{body}
\end{document}",
        )?;
        fs::write(paper.join("body.tex"), "湖畔と橋の上で毎朝水温を測った。")?;
        let pdf = paper.join("output/main.pdf");
        fs::copy(dir.join("reference.pdf"), &pdf)?;
        self.resize_scenario(cx, 1280., 880.).await?;
        self.update(cx, |client, window, cx| {
            let root = DocumentRoot {
                toryo_id: "fixture-toryo".into(),
                root_id: "documents".into(),
                name: "Paper".into(),
            };
            client.open_folder_overview(root, "paper".into(), window, cx);
        })?;
        self.wait_visible(cx, "files-main-row-main.tex").await?;
        self.click(cx, "files-main-row-main.tex")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.capture(cx, "tex-pdf-files.png")?;
        self.click(cx, "files-main-show-in-pdf")?;
        self.wait_for_pdf(cx).await?;
        self.wait_editor(cx, "output/main.pdf", |v, cx| {
            v.shot_reference_is("paper/output/main.pdf", cx)
        })
        .await?;
        self.capture(cx, "tex-pdf-output.png")?;
        self.capture_narrow_editor(cx, "tex-pdf-narrow.png").await?;

        // An automatic choice must not turn into a saved preference.
        self.click(cx, "toggle-document-reference")?;
        fs::copy(&pdf, paper.join("main.pdf"))?;
        self.click(cx, "show-in-pdf")?;
        self.wait_editor(cx, "ambiguous output", |v, _| {
            v.shot_pdf_message("fuzukue-client-pdf-ambiguous")
        })
        .await?;
        self.capture(cx, "tex-pdf-ambiguous.png")?;
        self.click(cx, "toggle-document-reference")?;
        fs::remove_file(paper.join("main.pdf"))?;
        fs::remove_file(&pdf)?;
        self.click(cx, "show-in-pdf")?;
        self.wait_editor(cx, "missing output", |v, _| {
            v.shot_pdf_message("fuzukue-client-pdf-missing")
        })
        .await?;
        self.capture(cx, "tex-pdf-missing.png")?;
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_reference(cx, dir, "reference.pdf").await?;
        self.wait_for_pdf(cx).await?;
        self.click(cx, "toggle-document-reference")?;
        fs::copy(dir.join("reference.pdf"), &pdf)?;
        self.click(cx, "show-in-pdf")?;
        let selected = dir.join("reference.pdf");
        self.wait_editor(cx, "explicit choice restored", |v, cx| {
            v.shot_reference_is(selected.to_str().unwrap(), cx)
        })
        .await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "tex-pdf-selected.png")?;

        // Native listings have absolute paths and a separate document root.
        // The configured output must win over the conventional candidate.
        let native = dir.join("native");
        fs::create_dir_all(native.join("release"))?;
        fs::copy(paper.join("main.tex"), native.join("main.tex"))?;
        fs::copy(paper.join("body.tex"), native.join("body.tex"))?;
        fs::copy(&pdf, native.join("main.pdf"))?;
        let configured = native.join("release/print.pdf");
        fs::copy(&pdf, &configured)?;
        fs::write(
            native.join("deck.toml"),
            "outputs = ['release/print.pdf']\n[build]\ntex_root = 'main.tex'\n",
        )?;
        self.update(cx, |client, window, cx| {
            let root = DocumentRoot {
                toryo_id: "fixture-toryo".into(),
                root_id: fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT.into(),
                name: "Native".into(),
            };
            client.open_folder_overview(root, native.to_str().unwrap().into(), window, cx);
        })?;
        self.wait_visible(cx, "files-main-row-main.tex").await?;
        self.click(cx, "files-main-row-main.tex")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.click(cx, "files-main-show-in-pdf")?;
        self.wait_editor(cx, "configured native output", |v, cx| {
            v.shot_reference_is(configured.to_str().unwrap(), cx)
        })
        .await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "tex-pdf-configured.png")
    }

    async fn verify_tex_percent_comments(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use crate::appearance::{select, Appearance};

        let name = "observations.tex";
        let source = r"\documentclass{article}
\title{湖畔の観測記録}
\begin{document}
% Draft 観測日を照合する。
\maketitle
湖畔の各地点で水温を測った。 % 朝の記録を再確認
観測回数は $n=12$ とした。
% 表の見出しに単位を追記する。前日の観測記録と時刻を照合する。
有効な記録は 95\% だった。 % 欠測は除外した
記入例は \verb|50%| とする。
\begin{verbatim}
% literal
\end{verbatim}
次に、地点ごとの平均を比較する。
\end{document}
";
        fs::write(dir.join(name), source)?;
        self.open_editor_file(cx, name).await?;
        let prose = self.wait_tex_fragment(cx, "水").await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, prose.center())
        })?;
        self.capture(cx, "paper-percent-light.png")?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        let comment = self.wait_tex_fragment(cx, "Draft").await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, comment.center())
        })?;
        self.capture(cx, "paper-percent-dark.png")?;
        self.key(cx, "home")?;
        self.key(cx, "shift-end")?;
        self.key(cx, "ctrl-c")?;
        let original = "% Draft 観測日を照合する。";
        ensure!(
            self.update(cx, |_, _, cx| cx
                .read_from_clipboard()
                .and_then(|item| item.text()))?
                .as_deref()
                == Some(original),
            "Copying the comment changed its TeX"
        );
        let revised = "% 観測日を照合した。";
        let draft = source.replace(original, revised);
        self.paste_editor(cx, revised)?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo TeX comment edit", |v, cx| {
            v.shot_working_source(cx) == source
        })
        .await?;
        self.key(cx, "ctrl-y")?;
        self.save_and_reopen(dir, name, source, &draft, cx).await?;
        self.wait_tex_fragment(cx, "$n=12$").await?;
        self.capture_narrow_editor(cx, "paper-percent-narrow.png")
            .await?;
        self.update(cx, |_, window, cx| select(Appearance::Light, window, cx))?;
        Ok(())
    }

    async fn verify_inline_math(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        let name = "orbits.tex";
        let source = r"\documentclass{article}
\usepackage{tikz,hyperref}
\begin{document}
\section{Orbit \texorpdfstring{$r_0$}{initial radius}}
The \emph{period $T_i$} is measured in days.
For $n$ observations see \cite[Table~$k+1$]{survey}.
\begin{figure}
\begin{tikzpicture}
\draw (0,0) -- (2,0) node[right] {$v_x$};
\end{tikzpicture}
\caption{Velocity along the orbit.}
\end{figure}
\begin{thebibliography}{9}
\bibitem{survey} A. Smith, Orbits in $R^3$, 2020.
\end{thebibliography}
\end{document}
";
        fs::write(dir.join(name), source)?;
        self.open_editor_file(cx, name).await?;
        self.wait_tex_fragment(cx, "$R^3$").await?;
        self.capture(cx, "paper-inline.png")?;
        self.capture_narrow_editor(cx, "paper-inline-narrow.png").await?;
        self.edit_formulas(
            dir, name, source, "$n$",
            &[
                ("$r_0$", "$2r_0$", "paper-heading-edit.png"),
                ("$T_i$", "$2T_i$", "paper-emphasis-edit.png"),
                ("$k+1$", "$2k+1$", "paper-note-edit.png"),
                ("$v_x$", "$2v_x$", "paper-label-edit.png"),
                ("$R^3$", "$2R^3$", "paper-entry-edit.png"),
            ],
            cx,
        ).await?;
        self.capture(cx, "paper-inline-reopened.png")
    }

    async fn verify_lists_and_tables(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        let name = "samples.tex";
        let source = r"\documentclass{article}
\usepackage{enumitem,booktabs}
\begin{document}
\section{Sample means}
\begin{enumerate}[label=\textup{(\roman*)}]
\item Measure $x_i$ at each station.
\begin{itemize}
\item Record the time $t_i$.
\item Repeat for $n$ samples.
\end{itemize}
\item Compute the mean $\bar{x}$.
\end{enumerate}
\begin{table}[ht]
\centering
\begin{tabular}{lcr}
\toprule
Station & Samples & Mean \\
\midrule
North & $n_1$ & $a_1$ \\
South & $n_2$ & $a_2$ \\
\bottomrule
\end{tabular}
\caption{Station means for $n_1+n_2$ observations.}
\end{table}
\end{document}
";
        fs::write(dir.join(name), source)?;
        self.open_editor_file(cx, name).await?;
        self.resize_scenario(cx, 1140., 940.).await?;
        self.wait_tex_fragment(cx, "$n_1+n_2$").await?;
        self.capture(cx, "paper-structures.png")?;
        self.capture_narrow_editor(cx, "paper-structures-narrow.png")
            .await?;
        self.edit_formulas(
            dir, name, source, "$n_1$",
            &[
                ("$t_i$", "$2t_i$", "paper-item-edit.png"),
                ("$a_2$", "$2a_2$", "paper-cell-edit.png"),
            ],
            cx,
        ).await?;
        self.wait_tex_fragment(cx, "$n_1+n_2$").await?;
        self.capture(cx, "paper-structures-reopened.png")
    }

    async fn edit_formulas(
        &self,
        dir: &Path,
        name: &str,
        source: &str,
        still_typeset: &str,
        edits: &[(&str, &str, &str)],
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let mut draft = source.to_owned();
        for &(formula, updated, shot) in edits {
            let bounds = self.wait_tex_fragment(cx, formula).await?;
            let left = point(bounds.left() + bounds.size.width / 4., bounds.center().y);
            cx.update_window(self.handle, |_, window, cx| super::click_at(window, cx, left))?;
            self.wait_editor(cx, "open only the selected formula", |v, cx| {
                v.shot_tex_state(cx) == Some((Some(formula), ""))
            })
            .await?;
            self.wait_tex_fragment(cx, still_typeset).await?;
            self.capture(cx, shot)?;
            self.paste_editor(cx, "2")?;
            let next = draft.replace(formula, updated);
            self.wait_editor(cx, "edit within structure", |v, cx| {
                v.shot_working_source(cx) == next
            })
            .await?;
            self.key(cx, "ctrl-z")?;
            self.wait_editor(cx, "restore original formula bytes", |v, cx| {
                v.shot_working_source(cx) == draft
            })
            .await?;
            self.key(cx, "ctrl-y")?;
            self.key(cx, "ctrl-home")?;
            self.wait_tex_fragment(cx, updated).await?;
            draft = next;
        }
        self.save_and_reopen(dir, name, source, &draft, cx).await?;
        for &(_, updated, _) in edits {
            self.wait_tex_fragment(cx, updated).await?;
        }
        Ok(())
    }

    async fn verify_large_root(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        let limit = fuzukue_server_protocol::MAX_DOCUMENT_BYTES - math_audit::MARKER.len();
        let mut source = String::from(
            "\\documentclass{article}\n\\title{観測記録}\n\\begin{document}\n\\maketitle\n\\section{観測}\n",
        );
        let paragraph = "観測した時刻と位置を記録し、二つの測定値の差を調べる。\n".repeat(8)
            + "距離を $d(x,y)$ とする。\n\n";
        let end = "\n\\end{document}\n";
        while source.len() + paragraph.len() + end.len() < limit {
            source.push_str(&paragraph);
        }
        source.push('%');
        source.push_str(&"x".repeat(limit - source.len() - end.len()));
        source.push_str(end);
        fs::write(dir.join("large.tex"), &source)?;
        self.open_editor_file(cx, "large.tex").await?;
        self.wait_editor(cx, "large editable root", |v, cx| {
            v.is_editable_text() && v.shot_working_source(cx) == source
                && v.shot_tex_segments().is_some()
        }).await?;
        self.wait_tex_fragment(cx, "$d(x,y)$").await?;
        self.verify_manuscript_save(dir, "large.tex", &source, cx).await
    }

    async fn verify_long_paper(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use crate::appearance::{select, Appearance};
        use gpui_kit::{px, ScrollDelta, ScrollEvent};

        let mut source = String::from(
            r"\documentclass{article}
\title{Limits of Circular Observations}
\author{Aya Mori}
\begin{document}
\begin{abstract}
We study sequences of observations on a circle. After unwrapping each
trajectory, we compare the distribution of its increments with the
distribution obtained by reversing time. A sample of $n$ observations
retains the direction of travel even in the presence of noise.
\end{abstract}
\maketitle
\section{Introduction}
The sensors record angles at regular intervals. We start with a single path.
",
        );
        for i in 1..=32 {
            source.push_str(&format!(
                "\n\\subsection{{Experiment {i}}}\nWe sample the path at a rate of {i} Hz. \
                 For each pair of successive observations we record the shorter arc and its direction.\n"
            ));
        }
        source.push_str("\\end{document}\n");
        let path = dir.join("circular.tex");
        fs::write(&path, &source)?;
        self.resize_scenario(cx, 1180., 820.).await?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        self.open_editor_file(cx, "circular.tex").await?;
        self.wait_editor(cx, "long editable paper", |viewer, cx| {
            viewer.is_editable_text()
                && viewer.shot_working_source(cx) == source
                && viewer.shot_manuscript().is_some()
        })
        .await?;
        self.wait_tex_fragment(cx, "$n$").await?;
        let prose = self.wait_tex_fragment(cx, "unwrapping").await?;
        let paper = self
            .update(cx, |v, _, _| v.tabs.get(v.active_tab?)?.viewer.clone())?
            .context("Missing paper tab")?;
        let manuscript = self
            .update(cx, |_, _, cx| paper.read(cx).shot_manuscript())?
            .context("Missing mixed editor")?;
        let pane = self
            .editor_bounds(cx, "document-tex-preview")?
            .context("Missing viewport")?;
        let scroll = self.update(cx, |_, _, cx| manuscript.read(cx).scroll_handle().clone())?;
        ensure!(scroll.max_offset().y > pane.size.height && scroll.offset().y == px(0.));
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, prose.center())
        })?;
        self.key(cx, "home")?;
        let location = |cx: &mut AsyncApp| self.update(cx, |_, _, cx| paper.read(cx).shot_synctex_caret(cx));
        ensure!(
            location(cx)? == Some((6, 1)),
            "Wrong SyncTeX position in abstract"
        );
        self.paste_editor(cx, "Draft ")?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))?
                == source.replace("We study", "Draft We study"),
            "Wrong abstract edit"
        );
        self.key(cx, "ctrl-z")?;
        let selection = self.update(cx, |_, _, cx| manuscript.read(cx).selection())?;
        self.capture(cx, "paper-abstract-top.png")?;
        let start = point(pane.right() - px(8.), pane.top() + px(20.));
        let end = point(start.x, pane.center().y);
        for event in [
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                ..Default::default()
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                position: start,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: end,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
        }
        let dragged = scroll.offset().y;
        ensure!(
            (0.4..0.7).contains(&(-dragged / scroll.max_offset().y)),
            "Thumb drag failed: {dragged:?}"
        );
        self.capture(cx, "paper-abstract-dragged.png")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: pane.center(),
                    delta: ScrollDelta::Pixels(point(px(0.), px(90.))),
                    ..Default::default()
                }),
                cx,
            );
            window.draw(cx).clear(cx);
        })?;
        ensure!(scroll.offset().y > dragged, "Wheel failed after drag");
        self.key(cx, "pagedown")?;
        ensure!(scroll.offset().y < dragged, "Page Down failed after wheel");
        ensure!(
            self.update(cx, |_, window, cx| {
                paper
                    .read(cx)
                    .edit_focus(cx)
                    .is_some_and(|f| f.is_focused(window))
                    && manuscript.read(cx).selection() == selection
            })?,
            "Scrolling moved the caret or took focus"
        );
        self.update(cx, |_, window, cx| select(Appearance::Light, window, cx))?;
        self.key(cx, "ctrl-end")?;
        self.editor_bounds(cx, "document-tex-preview")?;
        self.capture(cx, "paper-abstract-light.png")?;
        let caret = self
            .update(cx, |_, _, cx| {
                let editor = manuscript.read(cx);
                editor.source_bounds(editor.selection().range())
            })?
            .context("Missing end caret")?;
        ensure!(
            caret.top() >= pane.top() && caret.bottom() <= pane.bottom(),
            "End caret outside viewport: {caret:?} in {pane:?}"
        );
        self.key(cx, "ctrl-home")?;
        self.wait_tex_fragment(cx, "$n$").await?;
        self.paste_editor(cx, "New ")?;
        ensure!(
            location(cx)? == Some((2, 12)),
            "Wrong SyncTeX position in edited title"
        );
        let expected = source.replace("Limits of", "New Limits of");
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "title save", |v, cx| {
            v.shot_working_source(cx) == expected && !v.saving() && !v.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(
            fs::read_to_string(path)? == expected,
            "Saving rewrote front matter"
        );
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "document-source-editor").await?;
        ensure!(self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))? == expected);
        let title_first = expected
            .replace("\\maketitle\n", "")
            .replace("\\begin{abstract}", "\\maketitle\n\\begin{abstract}");
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &title_first)?;
        self.click(cx, "toggle-document-source")?;
        self.wait_tex_fragment(cx, "$n$").await?;
        ensure!(self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))? == title_first);
        ensure!(
            location(cx)? == Some((2, 12)),
            "Source round trip lost the title caret"
        );
        self.capture(cx, "paper-title-first.png")?;
        Ok(())
    }

    async fn verify_slides(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use gpui_kit::{px, Point};
        let previous = self.update(cx, |_, window, _| {
            let old = window.viewport_size();
            window.resize(gpui_kit::size(px(1180.), px(1040.)));
            old
        })?;
        self.open_editor_file(cx, "slides.tex").await?;
        self.wait(cx, "slides", |v| v.active_tab == Some(6)).await?;
        self.wait_document_button(cx, "beamer-free").await?;
        let viewer = self
            .update(cx, |v, _, _| v.tabs[6].viewer.clone())?
            .context("Missing slide viewer")?;
        let source = |cx: &mut AsyncApp| self.update(cx, |_, _, cx| viewer.read(cx).shot_working_source(cx));
        let drag = |cx: &mut AsyncApp,
                    start: Point<Pixels>,
                    end: Point<Pixels>,
                    capture: Option<&str>|
         -> Result<()> {
            for event in [
                PlatformInput::MouseDown(MouseDownEvent {
                    position: start,
                    click_count: 1,
                    ..Default::default()
                }),
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: end,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    position: end,
                    click_count: 1,
                    ..Default::default()
                }),
            ] {
                let moving = matches!(event, PlatformInput::MouseMove(_));
                cx.update_window(self.handle, |_, window, cx| {
                    window.dispatch_event(event, cx);
                    window.draw(cx).clear(cx);
                })?;
                ensure!(
                    self.update(cx, |_, _, cx| viewer
                        .read(cx)
                        .shot_tex_state(cx)
                        .is_some_and(|(active, _)| active.is_none()))?,
                    "Slide gesture opened a formula"
                );
                if moving {
                    if let Some(name) = capture {
                        self.capture(cx, name)?;
                    }
                }
            }
            Ok(())
        };
        let grip = |r: Bounds<Pixels>| point(r.left() - px(22.), r.top() + px(20.));
        let alpha = self.wait_tex_fragment(cx, "Alpha").await?;
        let charlie = self.wait_tex_fragment(cx, "Charlie").await?;
        self.wait_tex_fragment(cx, "Mercury").await?;
        self.capture(cx, "beamer-slides.png")?;
        let formula = self.wait_tex_fragment(cx, "$x+1$").await?;
        drag(cx, formula.center(), charlie.center(), None)?;
        ensure!(source(cx)? == SLIDES, "Normal selection mutated the slide");
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, formula.center())
        })?;
        self.wait_editor(cx, "slide formula edit", |v, cx| {
            v.shot_tex_state(cx) == Some((Some("$x+1$"), ""))
        })
        .await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, alpha.center())
        })?;
        self.key(cx, "home")?;
        self.paste_editor(cx, "Draft ")?;
        ensure!(
            source(cx)? == SLIDES.replace("Alpha", "Draft Alpha"),
            "Slide prose edit"
        );
        self.key(cx, "ctrl-z")?;
        self.wait_tex_fragment(cx, "$x+1$").await?;
        drag(cx, grip(alpha), charlie.center(), Some("beamer-move.png"))?;
        let moved = SLIDES.replace(
            "Alpha $x+1$ % keep formula\n\nBravo\n\nCharlie",
            "Bravo\n\nCharlie\n\nAlpha $x+1$ % keep formula",
        );
        ensure!(source(cx)? == moved, "Paragraph move damaged source");
        self.key(cx, "ctrl-z")?;
        ensure!(source(cx)? == SLIDES, "Move undo");
        self.key(cx, "ctrl-y")?;
        ensure!(source(cx)? == moved, "Move redo");
        let bravo = self.wait_tex_fragment(cx, "Bravo").await?;
        let alpha = self.wait_tex_fragment(cx, "Alpha").await?;
        drag(
            cx,
            grip(bravo),
            alpha.center() + point(px(380.), px(0.)),
            Some("beamer-swap.png"),
        )?;
        ensure!(
            source(cx)?.contains("Alpha $x+1$ % keep formula\n\nCharlie\n\nBravo"),
            "Swap"
        );
        let pinned = self.wait_tex_fragment(cx, "Pinned").await?;
        drag(cx, grip(pinned), grip(pinned) + point(px(36.), px(14.)), None)?;
        ensure!(
            !source(cx)?.contains("(92mm,55mm)"),
            "Existing position unchanged"
        );
        let bravo = self.wait_tex_fragment(cx, "Bravo").await?;
        drag(cx, grip(bravo), grip(bravo), None)?;
        self.click(cx, "beamer-free")?;
        ensure!(
            source(cx)?.matches("textblock*").count() == 4,
            "Conversion failed"
        );
        let floated = self.wait_tex_fragment(cx, "Bravo").await?;
        ensure!(
            (floated.top() - bravo.top()).abs() < px(1.) && (floated.left() - bravo.left()).abs() < px(1.),
            "Conversion moved paragraph"
        );
        let converted = source(cx)?;
        drag(cx, grip(floated), grip(floated) + point(px(138.), px(52.)), None)?;
        let relocated = self.wait_tex_fragment(cx, "Bravo").await?;
        ensure!(
            (relocated.left() - floated.left() - px(138.)).abs() < px(1.),
            "Converted paragraph could not be moved"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(source(cx)? == converted, "Coordinate undo");
        self.key(cx, "ctrl-y")?;
        self.wait_tex_fragment(cx, "Bravo").await?;
        self.capture(cx, "beamer-positioned.png")?;
        let mercury = self.wait_tex_fragment(cx, "Mercury").await?;
        let venus = self.wait_tex_fragment(cx, "Venus").await?;
        drag(cx, grip(mercury) - point(px(22.), px(0.)), venus.center(), None)?;
        ensure!(
            source(cx)?.contains("\\item<2-> Venus\n\\item<1-> Mercury"),
            "Item move lost overlay"
        );
        let block = self.wait_tex_fragment(cx, "Result").await?;
        let second = self.wait_tex_fragment(cx, "Evidence").await?;
        drag(cx, grip(block), second.center(), None)?;
        ensure!(
            source(cx)?.find("Evidence") < source(cx)?.find("Result"),
            "Block move failed"
        );
        let note = self.wait_tex_fragment(cx, "Note").await?;
        let before = source(cx)?;
        let venus = self.wait_tex_fragment(cx, "Venus").await?;
        drag(cx, grip(note), venus.center(), None)?;
        ensure!(source(cx)? == before, "Incompatible drop wrote source");
        drag(cx, grip(note), grip(note), None)?;
        self.click(cx, "beamer-free")?;
        let free_note = self.wait_tex_fragment(cx, "Note").await?;
        ensure!(
            (free_note.top() - note.top()).abs() < px(1.)
                && source(cx)?.contains(
                    "\\begin{alertblock}<3->{Note}\nPreliminary data\n\\end{alertblock}\n\\end{textblock*}"
                ),
            "Block conversion lost position, overlay or wrapper"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(source(cx)? == before, "Conversion undo");
        let title = self.wait_tex_fragment(cx, "Overview").await?;
        let details = self.wait_tex_fragment(cx, "Details").await?;
        let page = self
            .editor_bounds(cx, "document-tex-manuscript")?
            .context("Slide width")?;
        drag(
            cx,
            point(page.right() - px(46.), title.center().y),
            details.center(),
            None,
        )?;
        let saved = source(cx)?;
        ensure!(
            saved.find("Details") < saved.find("Overview") && saved.contains("% keep this divider"),
            "Frame reorder failed"
        );
        ensure!(
            fs::read_to_string(dir.join("slides.tex"))? == SLIDES,
            "Early save"
        );
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "slide save", |v, cx| {
            !v.saving() && !v.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(
            fs::read_to_string(dir.join("slides.tex"))? == saved,
            "Slide save mismatch"
        );
        self.close_sidebar_tab(cx, 6).await?;
        self.wait(cx, "closed slides", |v| !v.tab_busy && v.tabs.len() == 6)
            .await?;
        self.open_editor_file(cx, "slides.tex").await?;
        self.wait_editor(cx, "saved slides", |v, cx| v.shot_working_source(cx) == saved)
            .await?;
        self.wait_tex_fragment(cx, "Pinned").await?;
        self.capture(cx, "beamer-reopened.png")?;
        self.update(cx, |_, window, _| window.resize(previous))?;
        Ok(())
    }

    async fn verify_paper_editor(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        // Keep the last included example in frame with the reference PDF open.
        let previous_size = self.update(cx, |_, window, _| {
            let previous = window.viewport_size();
            window.resize(gpui_kit::size(gpui_kit::px(1140.), gpui_kit::px(880.)));
            previous
        })?;
        self.open_editor_file(cx, "paper-editor.tex").await?;
        self.wait(cx, "TeX document", |view| view.active_tab == Some(3))
            .await?;
        self.wait_document_button(cx, "toggle-document-source").await?;
        ensure!(
            !self.editor_element(cx, "document-source-editor")?,
            "TeX opened in source mode"
        );
        let before = format!("\\begin{{equation}}\n{PAPER_FORMULA}\n\\label{{eq:lengths}}\\end{{equation}}");
        self.wait_tex_fragment(cx, &before).await?;
        self.wait_tex_fragment(cx, r"\(\len{u+v}\)").await?;
        self.wait_tex_fragment(cx, r"\(\spread(\Family)=\Tensor{n}\)").await?;
        self.wait_tex_fragment(cx, r"\eqref{eq:lengths}").await?;
        self.wait_tex_fragment(cx, r"\ref{sec:example}").await?;
        self.capture(cx, "paper-editor-numbering.png")?;
        self.capture_narrow_editor(cx, "paper-manuscript-narrow.png").await?;
        self.click(cx, "toggle-document-reference")?;
        self.click(cx, "pick-document-reference")?;
        self.pick_editor_reference(cx, dir, "reference.pdf").await?;
        self.wait_for_pdf(cx).await?;
        self.wait_tex_fragment(cx, EXAMPLE_FORMULA).await?;
        self.capture(cx, "paper-editor-preview.png")?;

        self.focus_editor_window(cx).await?;
        let bounds = self.wait_tex_fragment(cx, &before).await?;
        let left = point(bounds.left() + bounds.size.width / 4., bounds.center().y);
        let right = point(bounds.right() - bounds.size.width / 4., bounds.center().y);
        let paper = self
            .update(cx, |view, _, _| view.tabs[3].viewer.clone())?
            .context("Missing manuscript")?;
        let parent_time = fs::metadata(dir.join("paper-editor.tex"))?.modified()?;
        let sibling_time = fs::metadata(dir.join("paper-editor-example.tex"))?.modified()?;

        // Paint and check each phase, including the initial press. Waiting until
        // release would miss a transient switch to TeX and the resulting reflow.
        for (event, selected) in [
            (
                PlatformInput::MouseDown(MouseDownEvent {
                    position: left,
                    click_count: 1,
                    ..Default::default()
                }),
                "",
            ),
            (
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: right,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                before.as_str(),
            ),
            (
                PlatformInput::MouseUp(MouseUpEvent {
                    position: right,
                    click_count: 1,
                    ..Default::default()
                }),
                before.as_str(),
            ),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
            ensure!(
                self.update(cx, |view, _, cx| {
                    view.active_tab == Some(3)
                        && paper.read(cx).shot_tex_state(cx) == Some((None, selected))
                        && paper.read(cx).shot_tex_bounds(&before, cx).is_some()
                })?,
                "A selection gesture expanded the formula or changed the active tab"
            );
        }
        self.capture(cx, "paper-editor-selection.png")?;
        self.key(cx, "ctrl-c")?;
        ensure!(
            self.update(cx, |_, _, cx| cx
                .read_from_clipboard()
                .and_then(|item| item.text()))?
                .as_deref()
                == Some(before.as_str()),
            "Copy lost the formula delimiters"
        );
        self.key(cx, "left")?;
        self.key(cx, "shift-right")?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_tex_state(cx)
                == Some((None, &before)))?,
            "Keyboard selection opened the formula"
        );
        self.key(cx, "left")?;
        let shift = gpui_kit::Modifiers {
            shift: true,
            ..Default::default()
        };
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position: right,
                modifiers: shift,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: right,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::LongPress(gpui_kit::LongPressEvent {
                phase: TouchPhase::Started,
                start_position: left,
                position: left,
            }),
            PlatformInput::LongPress(gpui_kit::LongPressEvent {
                phase: TouchPhase::Moved,
                start_position: left,
                position: right,
            }),
            PlatformInput::LongPress(gpui_kit::LongPressEvent {
                phase: TouchPhase::Ended,
                start_position: left,
                position: right,
            }),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
            ensure!(
                self.update(cx, |_, _, cx| {
                    paper.read(cx).shot_tex_state(cx) == Some((None, before.as_str()))
                        && paper.read(cx).shot_tex_bounds(&before, cx).is_some()
                })?,
                "Shift or touch selection opened the formula"
            );
        }

        // Move away and return to the exact hit. The final empty selection is
        // still the result of a drag, never a new editing gesture.
        let prose = self.wait_tex_fragment(cx, "perpendicular").await?;
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position: right,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: prose.center(),
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: right,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: right,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
            ensure!(
                self.update(cx, |_, _, cx| {
                    paper
                        .read(cx)
                        .shot_tex_state(cx)
                        .is_some_and(|(active, _)| active.is_none())
                })?,
                "Returning drag opened the formula"
            );
        }
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "invalid cross-file replacement")?;
        ensure!(
            self.update(cx, |_, _, cx| !paper.read(cx).has_unsaved_changes(cx))?,
            "Cross-file replacement modified a draft"
        );

        // Edit prose directly and undo it before the child-only formula save.
        let prose = self.wait_tex_fragment(cx, "perpendicular").await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, prose.center())
        })?;
        let manuscript = self
            .update(cx, |_, _, cx| paper.read(cx).shot_manuscript())?
            .context("Missing mixed editor")?;
        cx.update_window(self.handle, |_, window, cx| {
            manuscript.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, "ほんぶん", Some(4..4), window, cx);
            });
        })?;
        self.key(cx, "ctrl-s")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                let viewer = paper.read(cx);
                manuscript.read(cx).is_composing() && !viewer.has_unsaved_changes(cx) && !viewer.saving()
            })?,
            "A provisional IME edit changed the draft or triggered a save"
        );
        cx.update_window(self.handle, |_, window, cx| {
            manuscript.update(cx, |editor, cx| {
                editor.replace_text_in_range(None, "本文", window, cx)
            });
        })?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).has_unsaved_changes(cx))?,
            "Typing in manuscript prose did not create a draft"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(
            self.update(cx, |_, _, cx| !paper.read(cx).has_unsaved_changes(cx))?,
            "Undo of prose did not restore the clean state"
        );

        self.key(cx, "ctrl-home")?;
        self.paste_editor(cx, "Draft ")?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))?
                == PAPER.replace("A Geometric", "Draft A Geometric"),
            "Editing the title changed the wrong preamble bytes"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))? == PAPER,
            "Undo of title edit did not restore the exact parent"
        );

        // GPUI synthesizes a click only after recognizing a tap. A source
        // round trip blurs the open formula and returns focus to the manuscript.
        let inline = r"\(\len{u+v}\)";
        let tap = self.wait_tex_fragment(cx, inline).await?.center();
        for phase in [TouchPhase::Started, TouchPhase::Ended] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Touch(gpui_kit::TouchEvent {
                        phase,
                        position: tap,
                        ..Default::default()
                    }),
                    cx,
                );
                window.draw(cx).clear(cx);
            })?;
            let active = (phase == TouchPhase::Ended).then_some(inline);
            ensure!(
                self.update(cx, |_, _, cx| {
                    paper
                        .read(cx)
                        .shot_tex_state(cx)
                        .is_some_and(|(open, _)| open == active)
                })?,
                "Tap activated TeX at the wrong phase"
            );
        }
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "document-source-editor").await?;
        self.click(cx, "toggle-document-source")?;
        self.wait_tex_fragment(cx, inline).await?;
        ensure!(
            self.update(cx, |_, window, cx| {
                paper
                    .read(cx)
                    .edit_focus(cx)
                    .is_some_and(|focus| focus.is_focused(window))
            })?,
            "Returning from source did not focus the manuscript"
        );

        let bounds = self.wait_tex_fragment(cx, &before).await?;
        let left = point(bounds.left() + bounds.size.width / 4., bounds.center().y);
        cx.update_window(self.handle, |_, window, cx| super::click_at(window, cx, left))?;
        self.wait_editor(cx, "only the clicked formula opens inline", |viewer, cx| {
            viewer.shot_tex_state(cx) == Some((Some(before.as_str()), ""))
        })
        .await?;
        ensure!(
            !self.editor_element(cx, "document-source-editor")?
                && self.update(cx, |view, window, cx| {
                    view.active_tab == Some(3)
                        && view.tabs.len() == 4
                        && paper
                            .read(cx)
                            .edit_focus(cx)
                            .is_some_and(|focus| focus.is_focused(window))
                })?,
            "Clicking a formula left the manuscript or lost focus"
        );
        self.wait_tex_fragment(cx, EXAMPLE_FORMULA).await?;
        self.capture(cx, "paper-editor-inline-tex.png")?;

        // Left-half click enters immediately after the opening delimiter.
        self.key(cx, "right")?;
        for _ in 0..PAPER_FORMULA.len() {
            self.key(cx, "shift-right")?;
        }
        ensure!(
            self.update(cx, |_, _, cx| {
                paper.read(cx).shot_tex_state(cx) == Some((Some(before.as_str()), PAPER_FORMULA))
            })?,
            "Selecting already open TeX collapsed the formula"
        );
        let replacement = match std::env::var("FUZUKUE_SHOT_FORMULA").as_deref() {
            Ok("japanese") => r"\frac{\text{分子の説明}}{2}",
            Ok("matrix") => r"\begin{pmatrix}a&b\\c&d\end{pmatrix}",
            _ => "x+y=2",
        };
        let edited = before.replace(PAPER_FORMULA, replacement);
        let saved = PAPER_SECTION.replace(&before, &edited);
        self.paste_editor(cx, replacement)?;
        self.capture(cx, "paper-editor-replacement.png")?;
        self.key(cx, "ctrl-z")?;
        ensure!(
            self.update(cx, |_, _, cx| !paper.read(cx).has_unsaved_changes(cx))?,
            "Undo of formula did not restore the clean child"
        );
        self.key(cx, "ctrl-y")?;
        self.wait_editor(cx, "the edited TeX draft", |viewer, cx| {
            viewer.has_unsaved_changes(cx)
                && viewer.shot_working_source(cx) == PAPER
                && viewer.shot_tex_state(cx) == Some((Some(edited.as_str()), ""))
        })
        .await?;
        let prose = self.wait_tex_fragment(cx, "perpendicular").await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, prose.center())
        })?;
        self.wait_tex_fragment(cx, &edited).await?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_tex_state(cx)
                == Some((None, "")))?,
            "Leaving the formula did not re-typeset it"
        );
        self.capture(cx, "paper-editor-retypeset.png")?;
        self.capture_narrow_editor(cx, "paper-reference-narrow.png")
            .await?;
        let manuscript = self
            .update(cx, |_, _, cx| paper.read(cx).shot_manuscript())?
            .unwrap();
        let selection = self.update(cx, |_, _, cx| manuscript.read(cx).selection())?;
        self.select_sidebar_tab(cx, 1).await?;
        self.select_sidebar_tab(cx, 3).await?;
        self.wait_tex_fragment(cx, &edited).await?;
        ensure!(
            self.update(cx, |_, window, cx| {
                let viewer = paper.read(cx);
                viewer.edit_focus(cx).is_some_and(|f| f.is_focused(window))
                    && viewer.shot_manuscript().as_ref() == Some(&manuscript)
                    && manuscript.read(cx).selection() == selection
            })?,
            "Tab switch lost the TeX draft or caret"
        );
        let dirty_button = self.check_editor_toolbar(cx)?;
        let dirty_page = self.editor_bounds(cx, "document-tex-manuscript")?;
        ensure!(
            fs::read_to_string(dir.join("paper-editor-section.tex"))? == PAPER_SECTION,
            "TeX draft reached disk before save"
        );
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "TeX save receipt", |viewer, cx| {
            viewer.shot_notice_contains("fuzukue-client-document-saved")
                && !viewer.saving()
                && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(
            fs::read_to_string(dir.join("paper-editor-section.tex"))? == saved,
            "TeX save changed bytes outside the selected range"
        );
        ensure!(
            fs::read_to_string(dir.join("paper-editor.tex"))? == PAPER,
            "TeX save changed the main manuscript"
        );
        ensure!(
            fs::read_to_string(dir.join("paper-editor-example.tex"))? == PAPER_EXAMPLE,
            "TeX save changed a sibling include"
        );
        ensure!(
            fs::metadata(dir.join("paper-editor.tex"))?.modified()? == parent_time
                && fs::metadata(dir.join("paper-editor-example.tex"))?.modified()? == sibling_time,
            "Ctrl+S rewrote an unmodified file"
        );
        ensure!(
            self.update(cx, |view, _, _| view.active_tab == Some(3))?,
            "Saving left the original paper tab"
        );
        self.wait_tex_fragment(cx, &edited).await?;
        self.wait_tex_fragment(cx, EXAMPLE_FORMULA).await?;
        self.wait_for_pdf(cx).await?;
        self.capture(cx, "paper-editor-saved.png")?;
        ensure!(
            self.check_editor_toolbar(cx)? == dirty_button
                && self.editor_bounds(cx, "document-tex-manuscript")? == dirty_page,
            "Successful save shifted the toolbar or manuscript"
        );
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "document-source-editor").await?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx) == PAPER)?,
            "Explicit source lost the preamble or include commands"
        );
        self.capture(cx, "paper-source.png")?;
        self.capture_narrow_editor(cx, "paper-source-narrow.png").await?;
        // Change the root before the selected child. The assembled manuscript
        // must resume inside that child, taking the new byte offsets into account.
        self.key(cx, "ctrl-home")?;
        for _ in 0..9 {
            self.key(cx, "down")?;
        }
        self.key(cx, "home")?;
        let paragraph =
            "直交する二つのベクトルを考える。ここでは長さの二乗に着目し、成分ごとの関係から等式を導く。\n";
        self.paste_editor(cx, paragraph)?;
        self.key(cx, "shift-left")?;
        self.check_editor_toolbar(cx)?;
        let raw = self
            .update(cx, |_, window, cx| {
                paper.read(cx).shot_source_position(window, cx)
            })?
            .context("Expected a focused TeX source draft")?;
        self.click(cx, "toggle-document-source")?;
        self.wait_tex_fragment(cx, &edited).await?;
        self.capture(cx, "paper-japanese.png")?;
        ensure!(
            self.update(cx, |_, window, cx| {
                let viewer = paper.read(cx);
                let current = viewer.shot_manuscript().unwrap();
                let state = current.read(cx);
                state.source().contains(paragraph)
                    && state.selection().head.byte == selection.head.byte + paragraph.len()
                    && viewer.edit_focus(cx).is_some_and(|f| f.is_focused(window))
            })?,
            "Rebuilding the TeX projection lost the child caret"
        );
        self.click(cx, "toggle-document-source")?;
        self.check_editor_toolbar(cx)?;
        ensure!(
            self.update(cx, |_, window, cx| paper
                .read(cx)
                .shot_source_position(window, cx))?
                == Some(raw),
            "Manuscript preview reset TeX source selection or focus"
        );
        self.key(cx, "ctrl-z")?;
        ensure!(
            self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))? == PAPER,
            "TeX source undo lost the original preamble or includes"
        );
        self.click(cx, "toggle-document-source")?;
        self.wait_tex_fragment(cx, &edited).await?;
        // The next save must compare against the child's own revision. A watch
        // update must not replace a draft while the conflict is outstanding.
        let prose = self.wait_tex_fragment(cx, "perpendicular").await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, prose.center())
        })?;
        self.paste_editor(cx, "local")?;
        let external = saved.replace(&edited, r"\[t=42\]");
        fs::write(dir.join("paper-editor-section.tex"), &external)?;
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "child save conflict", |viewer, cx| {
            viewer.has_unsaved_changes(cx)
                && !viewer.saving()
                && viewer.shot_notice_contains("fuzukue-client-document-save-conflict")
        })
        .await?;
        ensure!(
            fs::read_to_string(dir.join("paper-editor-section.tex"))? == external,
            "A stale draft overwrote the external child's changes"
        );
        self.wait_tex_fragment(cx, &edited).await?;
        self.wait_document_button(cx, "document-compare").await?;
        self.click(cx, "document-compare")?;
        self.wait_document_button(cx, "document-conflict-diff").await?;
        self.capture(cx, "paper-editor-child-conflict.png")?;
        self.key(cx, "ctrl-z")?;
        self.wait_tex_fragment(cx, r"\[t=42\]").await?;
        ensure!(
            self.update(cx, |_, _, cx| !paper.read(cx).has_unsaved_changes(cx))?,
            "Undo left a stale child marked dirty"
        );
        self.update(cx, |_, window, _| window.resize(previous_size))?;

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
        self.wait_document_button(cx, "document-toryo:fixture-toryo")
            .await?;
        self.click(cx, "document-toryo:fixture-toryo")
    }

    async fn open_editor_file(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        self.key(cx, "ctrl-o")?;
        self.wait_document_button(cx, "folder-root-0").await?;
        self.click(cx, "folder-root-0")?;
        let id = format!("folder-row-1-{name}");
        self.wait_document_button(cx, &id).await?;
        self.click(cx, &id)
    }

    async fn pick_editor_reference(&self, cx: &mut AsyncApp, dir: &Path, name: &str) -> Result<()> {
        self.select_fixture_toryo(cx).await?;
        // Wait for a row near the top before scrolling to the requested entry.
        let introduction = format!("document-entry:{}", dir.join("introduction.md").display());
        self.wait_document_button(cx, &introduction).await?;
        let id = format!("document-entry:{}", dir.join(name).display());
        self.scroll_area_to(cx, "document-folder-list", &[&id])?;
        self.click(cx, &id)
    }

    pub(super) async fn wait_editor(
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
    pub(super) async fn focus_editor_window(&self, cx: &mut AsyncApp) -> Result<()> {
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
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "Editor window stayed inactive"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        Ok(())
    }

    async fn wait_tex_fragment(&self, cx: &mut AsyncApp, source: &str) -> Result<Bounds<Pixels>> {
        let started = Instant::now();
        loop {
            let bounds = cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                let preview = window.shot_element_bounds("document-tex-preview")?;
                let client = self.view.read(cx);
                client
                    .active_tab
                    .and_then(|index| client.tabs[index].viewer.as_ref())
                    .and_then(|viewer| viewer.read(cx).shot_tex_bounds(source, cx))
                    .filter(|b| {
                        b.top() >= preview.top()
                            && b.bottom() <= preview.bottom()
                            && b.left() >= preview.left()
                            && b.right() <= preview.right()
                    })
            })?;
            if let Some(bounds) = bounds {
                return Ok(bounds);
            }
            if started.elapsed() >= Duration::from_secs(12) {
                self.capture(cx, "paper-error.png")?;
                anyhow::bail!("Waiting for SudaRe fragment {source}");
            }
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    pub(super) async fn wait_for_pdf(&self, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            let pane = self.editor_bounds(cx, "document-reference-pane")?;
            if self.update(cx, |view, _, cx| {
                let viewer = view.active_tab.and_then(|index| view.tabs[index].viewer.as_ref());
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

include!("../rich_document/citations/tests/editor.rs");
