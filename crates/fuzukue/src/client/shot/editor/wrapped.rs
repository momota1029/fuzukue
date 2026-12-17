use std::{fs, path::Path};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{px, AppContext as _, AsyncApp, Bounds, Entity, EntityInputHandler, Focusable};
use sudare_gpui::SourceRange;

use super::{Runner, Viewer};

pub(super) const PARAGRAPH: &str = concat!(
    "湖畔の Cafe\u{301} から、か\u{3099}らす越しに北の稜線を眺めた。観測班 A と B は、",
    "朝の気温（12.5 度）と風向を記録した。「昨日と同じ場所で測ろう」と声をかけ、",
    "橋の上から水面の光を追う。午後には雲が東へ流れ、ノートの図と GPS の記録を照合した。",
    "対岸に見える小屋の屋根を基準にすると、朝と夕方の写真でも同じ位置がわかる。",
    "最後に、標高の違う地点のデータを Table 2 にまとめ、気温の変化を比較した。"
);

impl Runner {
    pub(super) async fn verify_wrapped_editors(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.focus_editor_window(cx).await?;
        let mut positions = Vec::new();
        for (tab, name, file) in [(0, "markdown", "introduction.md"), (1, "tex", "notes.tex")] {
            let original = fs::read_to_string(dir.join(file))?;
            if tab == 1 {
                self.open_editor_file(cx, file).await?;
                self.wait(cx, "TeX tab", |view| view.active_tab == Some(tab))
                    .await?;
                self.wait_editor(cx, "TeX manuscript", |viewer, cx| {
                    viewer.shot_working_source(cx) == original && viewer.shot_manuscript().is_some()
                })
                .await?;
            }
            let viewer = self
                .update(cx, |view, _, _| view.tabs[tab].viewer.clone())?
                .context("Missing editor")?;
            if tab == 1 {
                self.click(cx, "document-tex-manuscript")?;
                let manuscript = viewer
                    .read_with(cx, |view, _| view.shot_manuscript())
                    .context("Missing manuscript")?;
                // The opening run touches the masked preamble. The same text
                // between two formulas must use the same body font.
                manuscript.read_with(cx, |state, _| -> Result<()> {
                    let width = |at| {
                        state
                            .source_bounds(SourceRange::new(at, at + "湖畔".len()))
                            .map(|bounds| bounds.size.width)
                            .context("Missing prose bounds")
                    };
                    let first = width(original.find("湖畔").unwrap())?;
                    let inner = width(original.rfind("湖畔").unwrap())?;
                    ensure!(
                        first > px(0.) && (first - inner).abs() < px(1.),
                        "Clipping the preamble changed prose width from {inner:?} to {first:?}"
                    );
                    Ok(())
                })?;
                self.exercise_paragraph(cx, &viewer, &manuscript, "manuscript", &original)
                    .await?;
            }
            self.click(cx, "toggle-document-source")?;
            self.wait_document_button(cx, "document-source-editor").await?;
            let input = viewer
                .read_with(cx, |view, _| view.shot_source_input())
                .context("Missing source input")?;
            self.exercise_paragraph(cx, &viewer, &input, name, &original)
                .await?;
            let position = self
                .update(cx, |_, window, cx| {
                    viewer.read(cx).shot_source_position(window, cx)
                })?
                .context("Source lost focus")?;
            ensure!(position.1, "Undo lost reversed selection in {file}");
            self.click(cx, "toggle-document-source")?;
            ensure!(!self.editor_element(cx, "document-source-editor")?);
            self.click(cx, "toggle-document-source")?;
            self.wait_document_button(cx, "document-source-editor").await?;
            ensure!(
                self.update(cx, |_, window, cx| viewer
                    .read(cx)
                    .shot_source_position(window, cx))?
                    == Some(position.clone()),
                "Preview reset {file}"
            );
            ensure!(
                fs::read_to_string(dir.join(file))? == original,
                "Saved preedit to {file}"
            );
            positions.push((viewer, position));
        }
        for (tab, (viewer, position)) in positions.into_iter().enumerate() {
            self.select_sidebar_tab(cx, tab).await?;
            self.wait_document_button(cx, "document-source-editor").await?;
            ensure!(
                self.update(cx, |_, window, cx| viewer
                    .read(cx)
                    .shot_source_position(window, cx))?
                    == Some(position),
                "Tab switch reset selection or focus in tab {tab}"
            );
        }
        Ok(())
    }

    // Drive real key bindings. Only the starting selection and the IME callbacks
    // come directly from the platform input interface, in UTF-16 units.
    async fn exercise_paragraph<T: EntityInputHandler + Focusable>(
        &self,
        cx: &mut AsyncApp,
        viewer: &Entity<Viewer>,
        input: &Entity<T>,
        name: &str,
        original: &str,
    ) -> Result<()> {
        let paragraph = original.find(PARAGRAPH).context("Missing fixture paragraph")?;
        let end = original[..paragraph + PARAGRAPH.len()].encode_utf16().count();
        let after = |word: &str| {
            let byte = original.find(word).unwrap() + word.len();
            original[..byte].encode_utf16().count()
        };
        let start = after("e\u{301}");
        let selection = |cx: &mut AsyncApp| -> Result<_> {
            cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                input.update(cx, |state, cx| {
                    ensure!(state.focus_handle(cx).is_focused(window), "{name} lost focus");
                    let sel = state
                        .selected_text_range(false, window, cx)
                        .context("Missing selection")?;
                    let (anchor, head) = if sel.reversed {
                        (sel.range.end, sel.range.start)
                    } else {
                        (sel.range.start, sel.range.end)
                    };
                    let rect = state
                        .bounds_for_range(head..head, Bounds::default(), window, cx)
                        .context("Missing caret geometry")?;
                    Ok((anchor, head, rect))
                })
            })?
        };
        let draft = |cx: &AsyncApp| viewer.read_with(cx, Viewer::shot_working_source);
        for width in [420, 1280] {
            self.resize_scenario(cx, width as f32, 820.).await?;
            self.check_editor_toolbar(cx)?;
            if name == "manuscript" {
                cx.update_window(self.handle, |_, window, cx| {
                    input.update(cx, |state, cx| -> Result<()> {
                        for opening in ["（", "「"] {
                            let next = after(opening);
                            let mut row = |at| {
                                state
                                    .bounds_for_range(at..at, Bounds::default(), window, cx)
                                    .map(|bounds| bounds.top())
                                    .context("Missing punctuation bounds")
                            };
                            ensure!(row(next - 1)? == row(next)?, "Stranded {opening} at {width}px");
                        }
                        Ok(())
                    })
                })??;
            }
            for cluster in ["か\u{3099}", "e\u{301}"] {
                let at = after(cluster);
                cx.update_window(self.handle, |_, window, cx| {
                    input.update(cx, |state, cx| state.set_selected_text_range(at..at, window, cx))
                })?;
                self.key(cx, "shift-left")?;
                let (a, h, _) = selection(cx)?;
                ensure!(
                    (a, h) == (at, at - cluster.encode_utf16().count()),
                    "{name} split {cluster}"
                );
            }
            self.key(cx, "right")?;
            let (a, h, top) = selection(cx)?;
            ensure!((a, h) == (start, start));
            self.key(cx, "down")?;
            let (a, middle, second) = selection(cx)?;
            self.key(cx, "down")?;
            let (b, bottom, third) = selection(cx)?;
            ensure!(
                a == middle && b == bottom && start < middle && middle < bottom && bottom < end,
                "{name} {width} arrows left paragraph: {start} -> {middle} -> {bottom}"
            );
            for (from, to) in [(top, second), (second, third)] {
                ensure!(
                    (to.top() - from.bottom()).abs() <= px(1.) && (to.left() - top.left()).abs() <= px(10.),
                    "{name} {width} expected adjacent rows near {top:?}, got {from:?} -> {to:?}"
                );
            }
            for (key, anchor, head) in [
                ("up", middle, middle),
                ("up", start, start),
                ("down", middle, middle),
                ("shift-down", middle, bottom),
                ("shift-up", middle, middle),
                ("shift-up", middle, start),
                ("shift-down", middle, middle),
                ("shift-down", middle, bottom),
                ("shift-up", middle, middle),
                ("shift-up", middle, start),
            ] {
                self.key(cx, key)?;
                let (a, h, _) = selection(cx)?;
                ensure!(
                    (a, h) == (anchor, head),
                    "{name} {width} {key}: expected {anchor}->{head}, got {a}->{h}"
                );
            }
            let compose = |cx: &mut AsyncApp| -> Result<()> {
                cx.update_window(self.handle, |_, window, cx| {
                    input.update(cx, |state, cx| {
                        for text in ["か", "かんそく"] {
                            let len = text.encode_utf16().count();
                            state.replace_and_mark_text_in_range(None, text, Some(len..len), window, cx);
                            ensure!(state.marked_text_range(window, cx) == Some(start..start + len));
                            ensure!(
                                state
                                    .text_for_range(start..start + len, &mut None, window, cx)
                                    .as_deref()
                                    == Some(text)
                            );
                        }
                        Ok(())
                    })
                })?
            };
            let composing =
                |cx: &mut AsyncApp| cx.update_window(self.handle, |_, window, cx| window.has_marked_text(cx));
            // Both forms of empty preedit occur in the Windows GPUI backend.
            for empty_mark in [false, true] {
                compose(cx)?;
                if !empty_mark {
                    for key in ["up", "down", "ctrl-s"] {
                        self.key(cx, key)?;
                        let (a, h, _) = selection(cx)?;
                        ensure!((a, h) == (start + 4, start + 4), "{key} moved the IME caret");
                    }
                    self.click(cx, "toggle-document-source")?;
                    self.capture(cx, &format!("{name}-ime-{width}.png"))?;
                    ensure!(
                        composing(cx)? && !viewer.read_with(cx, |view, _| view.saving()),
                        "Preedit ended or saved"
                    );
                }
                cx.update_window(self.handle, |_, window, cx| {
                    input.update(cx, |state, cx| {
                        if empty_mark {
                            state.replace_and_mark_text_in_range(None, "", None, window, cx);
                        } else {
                            state.replace_text_in_range(None, "", window, cx);
                        }
                    })
                })?;
                let (a, h, _) = selection(cx)?;
                ensure!(draft(cx) == original && (a, h) == (middle, start) && !composing(cx)?,
                    "{name} {width} cancel (empty mark={empty_mark}): expected {middle}->{start}, got {a}->{h}");
            }
            self.capture(cx, &format!("{name}-wrap-{width}.png"))?;
            self.key(cx, "ctrl-z")?;
            ensure!(draft(cx) == original, "Cancelled preedit entered undo history");

            compose(cx)?;
            cx.update_window(self.handle, |_, window, cx| {
                input.update(cx, |state, cx| {
                    state.replace_text_in_range(None, "観測", window, cx)
                })
            })?;
            let mut expected = original.encode_utf16().collect::<Vec<_>>();
            expected.splice(start..middle, "観測".encode_utf16());
            let committed = String::from_utf16(&expected)?;
            let (a, h, _) = selection(cx)?;
            ensure!(
                (a, h) == (start + 2, start + 2) && draft(cx) == committed && !composing(cx)?,
                "{name} {width} incorrect commit"
            );
            for (key, expected) in [("ctrl-z", original), ("ctrl-y", &committed), ("ctrl-z", original)] {
                self.key(cx, key)?;
                ensure!(
                    draft(cx) == expected,
                    "{name} {width} {key} exposed intermediate text"
                );
            }
            ensure!(!viewer.read_with(cx, Viewer::has_unsaved_changes));
        }
        Ok(())
    }
}
