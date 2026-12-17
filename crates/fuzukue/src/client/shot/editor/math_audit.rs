//! Opt-in, local-only inspection driven by scripts/audit-editable-math.py.
use super::*;
use gpui_kit::px;
use sudare_gpui::SourceRange;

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
            self.wait_editor(cx, "read-only source", |viewer, cx| {
                viewer.shot_content_ready()
                    && viewer.shot_view_text_matches(&original, cx)
                    && !viewer.is_editable_text()
                    && viewer.shot_manuscript().is_none()
            })
            .await?;
            self.capture(cx, "read-only.png")?;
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
        Ok(())
    }
}
