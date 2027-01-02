use super::*;
use anyhow::{ensure, Context as _};
use board::office;
use std::{io::Write, path::PathBuf};
fn save(path: PathBuf, data: &[u8]) -> Result<String> {
    let path = if path.extension().is_none() {
        path.with_extension("pptx")
    } else {
        path
    };
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pptx")),
        "拡張子は .pptx を指定してね。"
    );
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("保存場所がありません")?)?;
    f.write_all(data)?;
    f.flush()?;
    f.persist_noclobber(&path)
        .context("同じ名前のファイルは上書きできません")?;
    Ok(format!("PowerPoint に書き出しました　{}", path.display()))
}
impl Desk {
    pub(super) fn powerpoint(&mut self, import: bool, w: &mut Window, cx: &mut Cx) {
        if self.exporting || w.has_marked_text(cx) || w.has_active_dialog(cx) {
            return;
        }
        if import {
            let ask = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("PPTX を選ぶ".into()),
            });
            self.exporting = true;
            cx.spawn_in(w, async move |desk, cx| {
                let result = async {
                    let Some(path) = ask.await??.and_then(|v| v.into_iter().next()) else {
                        return Ok(String::new());
                    };
                    let dest = desk.update(cx, |_, cx| {
                        cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("新しい原稿フォルダの保存先".into()),
                        })
                    })?;
                    let Some(dir) = dest.await??.and_then(|v| v.into_iter().next()) else {
                        return Ok(String::new());
                    };
                    smol::unblock(move || office::import_file(&path, &dir)).await
                }
                .await;
                let _ = desk.update(cx, |s, cx| {
                    s.exporting = false;
                    s.status = result.unwrap_or_else(|e| format!("読み込みを中止　{e:#}"));
                    cx.notify()
                });
            })
            .detach();
            return;
        }
        let Some((source, slides)) = self.paper.read(cx).slide_data(cx) else {
            self.status = "組版後にスライドを選んでね。".into();
            return;
        };
        if self.remote || slides.is_empty() || !self.conflicts.is_empty() {
            self.status = "ローカル原稿で競合を解決してから書き出してね。".into();
            return;
        }
        let mut render = Renderer::new(self.config.endpoint.connection());
        let mut draw = engine::Draw {
            file: self.file.clone(),
            source: source.to_string(),
            inputs: self.inputs.clone(),
            revision: self.known.source.clone(),
            remote: false,
            page: 0,
            width_px: Some(1800),
            tone: paper::Tone::Original,
        };
        let size = self.sheet;
        let name = self.file.clone();
        let include = self.navigator.ribbon.notes_export;
        self.exporting = true;
        self.status = "PowerPoint 互換性を確認中…".into();
        cx.spawn_in(w, async move |desk, cx| {
            let data = smol::unblock(move || -> Result<_> {
                let mut deck = office::Deck::new(&source, &slides, size);
                for slide in &slides {
                    draw.page = slide.last;
                    let page = render.draw(&draw)?;
                    deck.add_page(&page, slide, include)?;
                }
                let title = format!(
                    "{}枚　文字枠 {}　表 {}　接続線 {}",
                    slides.len(),
                    deck.texts,
                    deck.tables,
                    deck.wires
                );
                let mut issues = deck.warnings.iter().take(10).cloned().collect::<Vec<_>>();
                if deck.warnings.len() > 10 {
                    issues.push(format!("ほか {} 件", deck.warnings.len() - 10))
                }
                Ok((source, title, issues, deck.build()?))
            })
            .await;
            let _ = desk.update_in(cx, move |s, w, cx| {
                s.exporting = false;
                let (source, title, issues, bytes) = match data {
                    Ok(d) => d,
                    Err(e) => {
                        s.status = format!("書き出しを中止　{e:#}");
                        cx.notify();
                        return;
                    }
                };
                if s.file != name
                    || text(&s.source, cx) != source.as_ref()
                    || w.has_active_dialog(cx)
                {
                    s.status = "原稿か操作が変わったため、もう一度書き出してね。".into();
                    cx.notify();
                    return;
                }
                s.status.clear();
                let owner = cx.weak_entity();
                let bytes = Arc::new(bytes);
                w.open_dialog(cx, move |d, w, _| {
                    let mut col = v_flex()
                        .gap_2()
                        .child(label(&title).font_semibold())
                        .child(label(if include {
                            "発表者ノートを含む"
                        } else {
                            "発表者ノートを含めない"
                        }))
                        .child(label(
                            "日本語の書体や折り返しは PowerPoint で再確認してね。",
                        ));
                    for msg in &issues {
                        col = col.child(label(msg))
                    }
                    let owner = owner.clone();
                    let bytes = bytes.clone();
                    let source = source.clone();
                    let name = name.clone();
                    d.title("PowerPoint 互換性チェック")
                        .w((w.viewport_size().width - px(40.)).min(px(580.)))
                        .child(
                            col.child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("office-cancel")
                                            .p_2()
                                            .cursor_pointer()
                                            .child("戻る")
                                            .on_click(|_, w, cx| w.close_dialog(cx)),
                                    )
                                    .child(
                                        div()
                                            .id("office-save")
                                            .p_2()
                                            .bg(rgb(GREEN))
                                            .rounded_md()
                                            .text_color(rgb(PAPER))
                                            .cursor_pointer()
                                            .child("保存先を選ぶ")
                                            .on_click(move |_, w, cx| {
                                                w.close_dialog(cx);
                                                let _ = owner.update(cx, |s, cx| {
                                                    if text(&s.source, cx) != source.as_ref()
                                                        || s.file != name
                                                    {
                                                        return;
                                                    }
                                                    let base =
                                                        PathBuf::from(&name).with_extension("pptx");
                                                    let ask = cx.prompt_for_new_path(
                                                        &dirs::document_dir().unwrap_or_default(),
                                                        base.file_name().and_then(|n| n.to_str()),
                                                    );
                                                    let bytes = bytes.clone();
                                                    s.exporting = true;
                                                    cx.spawn_in(w, async move |desk, cx| {
                                                        let res = async {
                                                            let Some(path) = ask.await?? else {
                                                                return Ok(String::new());
                                                            };
                                                            smol::unblock(move || {
                                                                save(path, &bytes)
                                                            })
                                                            .await
                                                        }
                                                        .await;
                                                        let _ = desk.update(cx, |s, cx| {
                                                            s.exporting = false;
                                                            s.status = res.unwrap_or_else(|e| {
                                                                format!("書き出しを中止　{e:#}")
                                                            });
                                                            cx.notify()
                                                        });
                                                    })
                                                    .detach();
                                                });
                                            }),
                                    ),
                            ),
                        )
                });
                cx.notify()
            });
        })
        .detach()
    }
}
