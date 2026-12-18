//! Explicit source attachment with the temporary server's documents only.
use super::*;
use crate::appearance::{select, Appearance};
use fuzukue_server_protocol::{source_reference::SourceLocation, DocumentLocator};
use gpui_kit::{MouseButton, MouseMoveEvent};

pub(super) const PASSAGE: &str = "北斜面 · $n=42$";

impl Runner {
    pub(super) async fn wait_source_page(&self, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            self.wait_visible(cx, "source-pdf-reader").await?;
            if self.update(cx, |v, _, cx| {
                v.research
                    .sheet
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .pdf()
                    .unwrap()
                    .read(cx)
                    .page_ready(1)
            })? {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(15),
                "Second page did not render"
            );
            smol::Timer::after(Duration::from_millis(40)).await;
        }
    }
    async fn source_captures(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1200., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 900.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, window, cx| select(theme, window, cx))?;
                if stage == "region" {
                    self.wait_source_page(cx).await?;
                }
                self.capture(cx, &format!("sources-{stage}{suffix}-{name}.png"))?;
            }
        }
        self.resize_scenario(cx, 1200., 1000.).await
    }

    pub(super) async fn verify_sources(
        &self,
        address: SocketAddr,
        thread: &str,
        question: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let path = root.join("field.tex");
        let quote = PASSAGE;
        let mut saved = format!("\\section{{Field notes}}\r\n{quote}\r\n");
        for n in 1..=50 {
            saved += &format!("Station {n:02} · altitude {} m\r\n", 1200 + n * 5);
        }
        let range = saved.len()..saved.len() + quote.len();
        saved += &format!("{quote}\r\n\\label{{ridge}}\r\n");
        std::fs::write(&path, &saved)?;
        std::fs::write(
            root.join("study.pdf"),
            include_bytes!(
                "../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"
            ),
        )?;
        for name in ["study.pdf", "field.tex"] {
            let locator = DocumentLocator {
                toryo_id: "fixture-toryo".into(),
                root_id: "documents".into(),
                relative_path: name.into(),
            };
            let file = crate::document_content::DocumentFile::resolve(address, locator).await?;
            ensure!(matches!(
                wire::command(
                    address,
                    &Request::RecordDocumentPreview {
                        document_id: file.id
                    }
                )
                .await?,
                Response::DocumentPreviewRecorded
            ));
        }
        self.click(cx, "research-new")?;
        let input = self.update(cx, |v, _, _| v.research.inputs().unwrap()[0].clone())?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |i, cx| i.replace_all(question, w, cx))
        })?;
        self.click(cx, "source-add")?;
        self.wait_visible(cx, "source-file-0").await?;
        self.click(cx, "source-file-0")?;
        self.wait_visible(cx, "source-text-reader").await?;
        self.click(cx, "source-text")?;
        self.wait_visible(cx, "research-source-select").await?;
        self.update(cx, |v, _, cx| {
            let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
            let editor = sheet.read(cx).text().unwrap();
            editor.update(cx, |i, cx| {
                i.set_selected_range_with_direction(range.clone(), true, cx)
            });
        })?;
        self.click(cx, "source-text")?;
        self.wait_visible(cx, "source-remove-0").await?;
        ensure!(
            self.update(cx, |_, w, cx| input.read(cx).focus_handle(cx).is_focused(w)
                && input.read(cx).value().as_ref() == question)?
        );
        for region in [false, true] {
            if region {
                self.resize_scenario(cx, 420., 900.).await?;
            }
            self.click(cx, "source-add")?;
            self.wait_visible(cx, "source-file-1").await?;
            self.click(cx, "source-file-1")?;
            self.wait_visible(cx, "source-pdf-reader").await?;
            self.click(cx, "pdf-next")?;
            let pdf = self.update(cx, |v, _, cx| {
                v.research
                    .sheet
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .pdf()
                    .unwrap()
            })?;
            let start = Instant::now();
            while !self.update(cx, |_, _, cx| pdf.read(cx).page_ready(1))? {
                ensure!(start.elapsed() < Duration::from_secs(10));
                smol::Timer::after(Duration::from_millis(30)).await;
            }
            if region {
                cx.update_window(self.handle, |_, w, cx| {
                    let bounds = pdf
                        .read(cx)
                        .page_screen_bounds(1, (0.13, 0.14, 0.45, 0.11))
                        .unwrap();
                    let position = bounds.bottom_right();
                    for event in [
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: bounds.origin,
                            click_count: 1,
                            ..Default::default()
                        }),
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: Some(MouseButton::Left),
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            click_count: 1,
                            ..Default::default()
                        }),
                    ] {
                        w.dispatch_event(event, cx);
                    }
                })?;
                self.capture(cx, "sources-box.png")?;
                self.click(cx, "source-region")?;
                self.wait_visible(cx, "source-remove-2").await?;
                self.resize_scenario(cx, 1200., 1000.).await?;
            } else {
                self.click(cx, "source-page")?;
                self.wait_visible(cx, "source-remove-1").await?;
            }
        }
        self.click(cx, "research-save")?;
        self.wait(cx, "three saved links", |v| {
            v.research.ready() && v.research.question(question).is_some()
        })
        .await?;
        let q = self.update(cx, |v, _, _| v.research.question(question).unwrap().clone())?;
        let id = &q.question_id;
        let refs = q.content.sources;
        ensure!(refs.len() == 3 && refs[0].utf8_selection(saved.as_bytes()) == Some(quote));
        ensure!(matches!(refs[1].location(),SourceLocation::PdfPage{page} if page.get()==2));
        let SourceLocation::PdfRegion { page, bounds } = refs[2].location() else {
            bail!("expected region")
        };
        ensure!(
            page.get() == 2
                && bounds
                    .edges()
                    .map(f32::from)
                    .iter()
                    .zip([0.13, 0.14, 0.58, 0.25])
                    .all(|(a, b)| (a - b).abs() < 0.005)
        );
        ensure!(posted_messages(address, thread).await?.is_empty());
        self.source_captures(cx, "question").await?;
        self.click(cx, &format!("source-desk-{id}-0"))?;
        self.wait_visible(cx, "source-text-reader").await?;
        self.source_captures(cx, "text").await?;
        ensure!(
            self.update(cx, |v, _, cx| {
                let input = v
                    .research
                    .sheet
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .text()
                    .unwrap();
                let editor = input.read(cx);
                editor.selected_range() == range && editor.scroll_offset().y < px(0.)
            })?,
            "Expected the second identical TeX passage, scrolled into view"
        );
        self.click(cx, "source-back")?;
        if std::env::var_os("FUZUKUE_SHOT_RESUME").is_some() {
            return Ok(());
        }
        self.click(cx, &format!("source-desk-{id}-1"))?;
        self.wait_visible(cx, "source-pdf-reader").await?;
        self.wait_source_page(cx).await?;
        self.capture(cx, "sources-page.png")?;
        self.click(cx, "source-back")?;
        self.click(cx, &format!("research-edit-{id}"))?;
        self.wait_visible(cx, "source-remove-2").await?;
        self.click(cx, "source-remove-1")?;
        self.assert_visible(cx, "source-remove-2", false)?;
        self.click(cx, "research-discard")?;
        self.wait_visible(cx, &format!("source-desk-{id}-2"))
            .await?;
        self.click(cx, &format!("research-preview-{id}"))?;
        self.click(cx, "research-send")?;
        self.wait(cx, "linked message", |v| {
            v.research.ready() && v.research.snapshot(id).is_some()
        })
        .await?;
        let cursor = self.update(cx, |v, _, _| v.research.snapshot(id).unwrap().2)?;
        self.click(cx, &format!("research-chat-{id}-{cursor}"))?;
        let source = format!("source-chat-{id}-2");
        self.wait_visible(cx, &source).await?;
        self.update(cx, |v, w, cx| {
            v.drafts[thread].input.update(cx, |i, cx| {
                i.replace_all("unsent draft", w, cx);
                i.focus(w, cx);
            })
        })?;
        ensure!(self.update(cx, |v, _, _| v
            .transcript
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .any(|line| line.cursor == cursor
                && line.text == question
                && line.attachments.is_empty()))?);
        self.capture(cx, "sources-chat.png")?;
        let before = self.update(cx, |v, _, _| v.scroll.logical_scroll_top())?;
        self.click(cx, &source)?;
        self.wait_visible(cx, "source-pdf-reader").await?;
        self.source_captures(cx, "region").await?;
        self.wait_source_page(cx).await?;
        ensure!(self.update(cx, |v, w, cx| {
            let pdf = v
                .research
                .sheet
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap()
                .read(cx)
                .pdf()
                .unwrap();
            let pdf = pdf.read(cx);
            pdf.page_ready(1)
                && pdf
                    .page_screen_bounds(1, (0.13, 0.14, 0.45, 0.11))
                    .is_some_and(|b| {
                        w.shot_element_bounds("source-pdf-reader")
                            .unwrap()
                            .contains(&b.center())
                    })
        })?);
        self.click(cx, "source-back")?;
        ensure!(
            self.update(cx, |v, w, cx| {
                let input = v.drafts[thread].input.read(cx);
                let after = v.scroll.logical_scroll_top();
                input.focus_handle(cx).is_focused(w)
                    && input.value().as_ref() == "unsent draft"
                    && before.item_ix == after.item_ix
                    && before.offset_in_item == after.offset_in_item
            })?,
            "Chat draft, focus or scroll changed"
        );
        std::fs::write(&path, format!("{saved}changed"))?;
        self.click(cx, &format!("source-chat-{id}-0"))?;
        self.wait_visible(cx, "research-source-changed").await?;
        self.assert_visible(cx, "source-text-reader", false)?;
        self.capture(cx, "sources-changed.png")?;
        self.click(cx, "source-back")?;
        ensure!(posted_messages(address, thread).await? == [question]);
        Ok(())
    }
}
