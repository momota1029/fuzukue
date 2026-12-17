//! Opt-in, local-only inspection driven by scripts/audit-editable-math.py.
use super::*;
use gpui_kit::px;
use sudare_gpui::SourceRange;

pub(super) const MARKER: &str = "推敲テスト ";

#[derive(PartialEq)]
struct MappedFormula {
    file: Option<String>,
    start: usize,
    end: usize,
    kind: &'static str,
    body: String,
}

impl Runner {
    pub(super) async fn audit_math(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use crate::appearance::{select, Appearance};
        self.resize_scenario(cx, 1300., 1020.).await?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        self.focus_editor_window(cx).await?;
        let split = dir.join("audit-split.tex").is_file();
        let mut name = "audit.tex";
        if split {
            // Always check the actual direct opening before the supplemental run.
            let original = fs::read_to_string(dir.join(name))?;
            self.open_editor_file(cx, name).await?;
            if original.len() > fuzukue_server_protocol::MAX_DOCUMENT_BYTES {
                self.wait_editor(cx, "read-only source", |viewer, cx| {
                    viewer.shot_content_ready()
                        && viewer.shot_view_text_matches(&original, cx)
                        && !viewer.is_editable_text()
                        && viewer.shot_manuscript().is_none()
                })
                .await?;
                self.capture(cx, "read-only.png")?;
            } else {
                self.wait_editor(cx, "editable unsplit source", |viewer, cx| {
                    viewer.shot_content_ready()
                        && viewer.is_editable_text()
                        && viewer.shot_working_source(cx) == original
                        && viewer.shot_tex_segments().is_some()
                })
                .await?;
                self.capture(cx, "before-split.png")?;
            }
            name = "audit-split.tex";
        }
        let source = fs::read_to_string(dir.join(name))?;
        self.open_editor_file(cx, name).await?;
        self.wait_editor(cx, "painted editable manuscript", |viewer, cx| {
            viewer.shot_content_ready()
                && viewer.is_editable_text()
                && viewer.shot_working_source(cx) == source
                && viewer.shot_tex_segments().is_some()
                && viewer
                    .shot_manuscript()
                    .is_some_and(|view| view.read(cx).audit_manuscript().is_some())
        })
        .await?;
        self.capture(cx, "math.png")?;
        let pane = self
            .editor_bounds(cx, "document-tex-preview")?
            .context("Missing manuscript pane")?;
        let targets: Vec<usize> = serde_json::from_slice(&fs::read(dir.join("targets.json"))?)?;
        let (scroll, positions) = self.update(cx, |client, _, cx| -> Result<_> {
            let viewer = client.tabs[client.active_tab.context("Missing tab")?]
                .viewer
                .as_ref()
                .context("Missing viewer")?
                .read(cx);
            let segments = viewer
                .shot_tex_segments()
                .context("Incomplete source map")?;
            let editor = viewer.shot_manuscript().context("Missing manuscript")?;
            let editor = editor.read(cx);
            let caret = editor.selection().range();
            ensure!(caret.start == caret.end, "Selection must be collapsed");
            let parts = editor
                .audit_manuscript()
                .context("Missing closed layout")?
                .map(|(span, kind, text)| (span.start, span.end, kind, text))
                .collect::<Vec<_>>();
            // The driver validates every segment against the copied files and
            // discards this temporary source after matching the inventory.
            let record = serde_json::json!({
                "split": split, "caret": caret.start, "segments": segments,
                "source": editor.source(), "parts": parts,
            });
            fs::write(self.output.join("math.json"), serde_json::to_vec(&record)?)?;
            let mut positions = Vec::new();
            for target in targets {
                ensure!(
                    target <= editor.source().len(),
                    "Target beyond projected manuscript"
                );
                let start = (0..=target)
                    .rev()
                    .find(|&i| editor.source().is_char_boundary(i))
                    .unwrap();
                let bounds = editor
                    .source_bounds(SourceRange::new(start, start))
                    .context("Missing target bounds")?;
                positions.push((target, (bounds.top() - pane.top() - px(150.)).max(px(0.))));
            }
            Ok((editor.scroll_handle().clone(), positions))
        })??;
        for (target, offset) in positions {
            self.update(cx, |_, _, _| {
                scroll.set_offset(point(px(0.), -offset.min(scroll.max_offset().y)));
            })?;
            self.capture(cx, &format!("at-{target}.png"))?;
        }
        if std::env::var_os("FUZUKUE_SHOT_MATH_ROUND_TRIP").is_some() {
            ensure!(!split, "Round trips require an unsplit fixture");
            self.verify_manuscript_save(dir, name, &source, cx).await?;
        }
        Ok(())
    }

    // Compare rendered occurrences across a real edit and a fresh reopen.
    // Masked front matter can change length on reload, so use file offsets.
    fn mapped_formulas(&self, cx: &mut AsyncApp, root: &str) -> Result<Vec<MappedFormula>> {
        self.editor_bounds(cx, "document-tex-preview")?;
        self.update(cx, |client, _, cx| {
            let viewer = client.tabs[client.active_tab.context("Missing tab")?]
                .viewer.as_ref().context("Missing viewer")?.read(cx);
            let segments = viewer.shot_tex_segments().context("Missing source map")?;
            let editor = viewer.shot_manuscript().context("Missing editor")?;
            let view = editor.read(cx);
            let mut result = Vec::new();
            let marker = root.find(MARKER);
            for (span, kind, body) in view.audit_manuscript().context("Missing layout")? {
                if !matches!(kind, "math" | "failed") {
                    continue;
                }
                let &(base, _, offset, file) = segments.iter()
                    .find(|(a, b, _, _)| *a <= span.start && span.end <= *b)
                    .context("Unmapped formula after edit")?;
                let mut start = offset + (span.start - base);
                let mut end = offset + (span.end - base);
                if file.is_none() {
                    ensure!(root.get(start..end) == span.slice(view.source()), "Formula source mismatch");
                    if let Some(at) = marker {
                        if start >= at + MARKER.len() {
                            start -= MARKER.len();
                            end -= MARKER.len();
                        } else {
                            ensure!(end <= at, "Insertion overlaps a formula");
                        }
                    }
                }
                result.push(MappedFormula {
                    file: file.map(str::to_owned), start, end, kind, body: body.to_owned(),
                });
            }
            Ok(result)
        })?
    }

    // Called only on the isolated workspace copied by shot.sh, after recording
    // all math with the caret away. Do not include source text in failures.
    pub(super) async fn verify_manuscript_save(
        &self,
        dir: &Path,
        name: &str,
        source: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let paper = self
            .update(cx, |v, window, cx| -> Option<_> {
                let index = v.active_tab?;
                let paper = v.tabs[index].viewer.clone()?;
                paper.read(cx).edit_focus(cx)?.focus(window, cx);
                Some(paper)
            })?
            .context("Missing manuscript editor")?;
        self.key(cx, "ctrl-home")?;
        let marker = MARKER;
        ensure!(!source.contains(marker));
        let formulas = self.mapped_formulas(cx, source)?;
        self.paste_editor(cx, marker)?;
        let draft = self.update(cx, |_, _, cx| paper.read(cx).shot_working_source(cx))?;
        ensure!(
            draft.len() == source.len() + marker.len() && draft.replacen(marker, "", 1) == source,
            "Insertion changed other source bytes"
        );
        ensure!(self.mapped_formulas(cx, &draft)? == formulas, "Formulas changed on insert");
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "byte-exact undo", |v, cx| {
            v.shot_working_source(cx) == source && !v.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(self.mapped_formulas(cx, source)? == formulas, "Formulas changed on undo");
        self.key(cx, "ctrl-y")?;
        self.wait_editor(cx, "restored draft", |v, cx| {
            v.shot_working_source(cx) == draft
                && v.has_unsaved_changes(cx)
                && v.command_context(cx)
                    .is_some_and(|edit| edit.is_valid() && edit.base.text == draft)
        })
        .await?;
        ensure!(self.mapped_formulas(cx, &draft)? == formulas, "Formulas changed on redo");
        if draft.len() == fuzukue_server_protocol::MAX_DOCUMENT_BYTES {
            self.paste_editor(cx, "!")?;
            self.key(cx, "ctrl-s")?;
            self.wait_editor(cx, "over-limit draft retained", |v, cx| {
                v.shot_notice_contains("fuzukue-client-document-invalid-text")
                    && v.has_unsaved_changes(cx)
                    && !v.saving()
                    && v.shot_working_source(cx).len() == draft.len() + 1
            })
            .await?;
            self.capture(cx, "oversized-draft.png")?;
            self.key(cx, "ctrl-z")?;
            self.wait_editor(cx, "undo to inclusive limit", |v, cx| {
                v.shot_working_source(cx) == draft
            })
            .await?;
        }
        self.save_and_reopen(dir, name, source, &draft, cx).await?;
        ensure!(self.mapped_formulas(cx, &draft)? == formulas, "Formulas changed on reopen");
        self.capture(cx, "reopened.png")
    }

    pub(super) async fn save_and_reopen(
        &self,
        dir: &Path,
        name: &str,
        source: &str,
        draft: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let path = dir.join(name);
        let (index, count) = self.update(cx, |v, _, _| (v.active_tab, v.tabs.len()))?;
        let index = index.context("Missing manuscript tab")?;
        ensure!(
            fs::read_to_string(&path)? == source,
            "Draft changed disk before save"
        );
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "confirmed manuscript save", |v, cx| {
            !v.saving() && !v.has_unsaved_changes(cx) && v.shot_working_source(cx) == draft
        })
        .await?;
        ensure!(
            fs::read_to_string(&path)? == draft,
            "Saved bytes differ from draft"
        );
        self.close_sidebar_tab(cx, index).await?;
        self.wait(cx, "closed manuscript", |v| {
            !v.tab_busy && v.tabs.len() + 1 == count
        })
        .await?;
        self.open_editor_file(cx, name).await?;
        self.wait_editor(cx, "reopened editable manuscript", |v, cx| {
            v.shot_content_ready()
                && v.is_editable_text()
                && !v.has_unsaved_changes(cx)
                && v.shot_working_source(cx) == draft
                && v.shot_tex_segments().is_some()
                && v.shot_manuscript()
                    .is_some_and(|m| m.read(cx).audit_manuscript().is_some())
        })
        .await
    }
}
