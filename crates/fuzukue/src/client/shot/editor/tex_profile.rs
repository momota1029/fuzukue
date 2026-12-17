//! Opt-in local timing for the editable manuscript. A target lookup, polling,
//! PNG capture or writing a row to disk must never be a timing endpoint.
use super::*;
use gpui_kit::{
    App, Focusable as _, Keystroke, OperatingSystem, ScrollDelta, ScrollEvent, Window, px,
};
use std::{collections::HashSet, fmt::Write as _};
use sudare_gpui::profile;

fn memory_kib() -> Result<(usize, usize)> {
    let status = fs::read_to_string("/proc/self/status")?;
    let field = |key: &str| -> Result<usize> {
        Ok(status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .context("RSS")?
            .split_whitespace()
            .next()
            .context("KiB")?
            .parse()?)
    };
    Ok((field("VmRSS:")?, field("VmHWM:")?))
}

impl Runner {
    async fn tex_event(
        &self,
        cx: &mut AsyncApp,
        samples: &mut String,
        action: &str,
        dispatch: impl FnOnce(&mut Window, &mut App),
    ) -> Result<()> {
        let (tx, rx) = smol::channel::bounded(1);
        cx.update_window(self.handle, |_, window, cx| {
            profile::reset();
            let start = Instant::now();
            dispatch(window, cx);
            // A modality switch can synchronously draw the *previous* state
            // before GPUI dispatches the key. Include its cost and counters.
            let seen = if action == "unchanged" {
                0
            } else {
                profile::counters().editable_paints
            };
            window.shot_after_present(move || {
                let elapsed = start.elapsed();
                let stats = profile::counters();
                if stats.editable_paints <= seen {
                    return false;
                }
                let _ = tx.try_send((elapsed, stats));
                true
            });
            if action == "unchanged" {
                window.present_if_needed();
            }
        })?;
        let (elapsed, s) = smol::future::race(async { Ok(rx.recv().await?) }, async {
            smol::Timer::after(Duration::from_secs(20)).await;
            anyhow::bail!("No editable presentation for {action}");
        })
        .await?;
        let (rss, peak) = memory_kib()?;
        writeln!(
            samples,
            "{action}\t{:.4}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{rss}\t{peak}\t{}\t{}\t{}\t{}",
            elapsed.as_secs_f64() * 1000.,
            s.builds,
            s.preview_builds,
            s.layout_hits,
            s.formula_hits,
            s.formula_misses,
            s.glyph_hits,
            s.glyph_misses,
            s.editable_paints,
            s.rows,
            s.width,
            s.formula_entries,
            s.glyph_entries,
            s.cache_bytes,
            s.incremental,
            s.rebuilt,
            s.retained_prefix,
            s.retained_suffix,
        )?;
        Ok(())
    }

    pub(super) async fn profile_tex(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        use super::super::click_at;
        use crate::appearance::{Appearance, select};
        let rounds: usize = std::env::var("FUZUKUE_SHOT_TEX_PROFILE")?.parse()?;
        let captures = std::env::var_os("FUZUKUE_SHOT_TEX_CAPTURES").is_some();
        let source = fs::read_to_string(dir.join("audit.tex"))?;
        self.resize_scenario(cx, 1300., 1020.).await?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        self.focus_editor_window(cx).await?;
        self.key(cx, "ctrl-o")?;
        self.wait_document_button(cx, "folder-root-0").await?;
        self.click(cx, "folder-root-0")?;
        let id = "folder-row-1-audit.tex";
        self.wait_document_button(cx, id).await?;
        let at = self
            .editor_bounds(cx, id)?
            .context("Missing file row")?
            .center();
        let mut samples = String::from(
            "action\tms\tbuilds\tpreview_builds\tlayout_hits\tformula_hits\tformula_misses\tglyph_hits\tglyph_misses\tpaints\trows\twidth\tformulas\tglyphs\tcache_bytes\trss_kib\tpeak_kib\tincremental\trebuilt\tretained_prefix\tretained_suffix\n",
        );
        let (before, _) = memory_kib()?;
        self.tex_event(cx, &mut samples, "cold", |w, cx| click_at(w, cx, at))
            .await?;
        let (editor, includes, projected) = self.update(cx, |client, _, cx| -> Result<_> {
            ensure!(client.active_tab == Some(1));
            let viewer = client.tabs[1]
                .viewer
                .as_ref()
                .context("Missing viewer")?
                .read(cx);
            ensure!(viewer.is_editable_text() && viewer.shot_working_source(cx) == source);
            let editor = viewer.shot_manuscript().context("Missing manuscript")?;
            let text = editor.read(cx).source();
            ensure!(editor.read(cx).audit_manuscript().is_some());
            let mut children = HashSet::new();
            for (a, b, offset, path) in viewer.shot_tex_segments().context("Missing source map")? {
                let bytes = match path {
                    None => source.as_bytes().to_vec(),
                    Some(path) => {
                        let file = dir.join(path).canonicalize()?;
                        ensure!(file.starts_with(dir));
                        children.insert(path);
                        fs::read(file)?
                    }
                };
                ensure!(
                    bytes.get(offset..offset + b - a) == text.as_bytes().get(a..b)
                        && a < b
                        && b <= text.len()
                );
            }
            Ok((editor.clone(), children.len(), text.len()))
        })??;
        if captures {
            self.capture(cx, "math.png")?;
        }
        for _ in 0..rounds {
            self.select_sidebar_tab(cx, 0).await?;
            let at = self
                .editor_bounds(cx, "tab-1")?
                .context("Missing paper tab")?
                .center();
            self.tex_event(cx, &mut samples, "warm", |w, cx| click_at(w, cx, at))
                .await?;
            self.wait(cx, "warm return", |v| {
                v.active_tab == Some(1) && !v.tab_busy
            })
            .await?;
            ensure!(self.update(cx, |v, _, cx| {
                v.tabs[1]
                    .viewer
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .shot_manuscript()
                    .as_ref()
                    == Some(&editor)
            })?);
        }
        let scroll = self.update(cx, |_, window, cx| {
            let view = editor.read(cx);
            let scroll = view.scroll_handle().clone();
            view.focus_handle(cx).focus(window, cx);
            scroll
        })?;
        let at = self
            .editor_bounds(cx, "document-tex-preview")?
            .context("Missing pane")?
            .center();
        for _ in 0..rounds {
            self.tex_event(cx, &mut samples, "unchanged", |w, cx| w.draw(cx).clear(cx))
                .await?;
        }
        for i in 0..rounds {
            let old = scroll.offset();
            self.tex_event(cx, &mut samples, "scroll", |w, cx| {
                w.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: at,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-132.))),
                        touch_phase: TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .await?;
            ensure!(scroll.offset().y < old.y, "Scroll did not advance");
            if captures && i == 1 {
                self.capture(cx, "scroll.png")?;
            }
        }
        scroll.set_offset(Default::default());
        self.editor_bounds(cx, "document-tex-preview")?;
        for action in ["caret", "typing"] {
            for i in 0..rounds {
                let key = if action == "typing" {
                    "x"
                } else if i % 2 == 0 {
                    "right"
                } else {
                    "left"
                };
                let stroke = Keystroke::parse_with_os(key, OperatingSystem::Linux)
                    .map_err(|err| anyhow::anyhow!("{err}"))?;
                let old = self.update(cx, |_, _, cx| editor.read(cx).selection().head.byte)?;
                self.tex_event(cx, &mut samples, action, |w, cx| {
                    w.dispatch_keystroke(stroke, cx);
                })
                .await?;
                self.update(cx, |v, _, cx| -> Result<()> {
                    let view = editor.read(cx);
                    ensure!(view.active_formula().is_none());
                    let new = view.selection().head.byte;
                    ensure!(if key == "left" { new < old } else { new > old });
                    if action == "typing" {
                        let viewer = v.tabs[1].viewer.as_ref().unwrap().read(cx);
                        ensure!(
                            view.source().get(old..new) == Some("x")
                                && viewer.shot_working_source(cx).len() == source.len() + i + 1
                        );
                    }
                    Ok(())
                })??;
            }
        }
        fs::write(self.output.join("profile.tsv"), samples)?;
        let weak = editor.downgrade();
        drop(editor);
        for _ in 0..rounds {
            self.key(cx, "ctrl-z")?;
        }
        self.wait_editor(cx, "byte-exact undo", |v, cx| {
            v.shot_working_source(cx) == source && !v.has_unsaved_changes(cx)
        })
        .await?;
        self.close_sidebar_tab(cx, 1).await?;
        self.wait(cx, "manuscript closed", |v| {
            !v.tab_busy && v.tabs.len() == 1
        })
        .await?;
        // Advance frame-owned input handlers and observers past the old tab.
        for _ in 0..3 {
            self.editor_bounds(cx, "document-toolbar")?;
        }
        ensure!(weak.upgrade().is_none(), "Closed editor still retained");
        let (closed, peak) = memory_kib()?;
        fs::write(
            self.output.join("memory.tsv"),
            format!(
                "root\tprojected\tincludes\tbefore_kib\tclosed_kib\tpeak_kib\n{}\t{projected}\t{includes}\t{before}\t{closed}\t{peak}\n",
                source.len()
            ),
        )?;
        Ok(())
    }
}
