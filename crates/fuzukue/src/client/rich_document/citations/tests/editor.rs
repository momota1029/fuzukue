fn prepare_citations(dir: &Path, introduction: &Path) -> Result<()> {
    fs::write(introduction, CITATION_SOURCE)?;
    fs::write(
        dir.join("paper-editor.tex"),
        PAPER.replace(
            r"\begin{document}",
            "\\bibliography{reading}\n\\begin{document}",
        ),
    )?;
    fs::write(
        dir.join("reading.bib"),
        r#"@article{cepeda2006, title={Distributed practice in verbal recall tasks}, author={Nicholas Cepeda and Harold Pashler}, year=2006}
@article{roediger2006, title={The power of testing memory}, author={Henry Roediger and Jeffrey Karpicke}, year=2006}
@article{dunlosky2013, title={Practice testing and distributed study}, author={John Dunlosky and Katherine Rawson}, year=2013}"#,
    )?;
    Ok(())
}

const CITATION_SOURCE: &str = r"# Reading and recall

The timing of a review can change what a reader remembers.
We compare practice sessions of equal length across two conditions.

\bibliography{reading}

See the earlier review \cite{missing2020}";

impl Runner {
    async fn verify_citations(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.focus_editor_window(cx).await?;
        self.wait_document_button(cx, "toggle-document-source")
            .await?;
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "insert-citation").await?;
        self.wait_editor(cx, "automatic citation diagnostics", |v, _| {
            v.shot_notice_mentions("introduction.md:8:30")
                && v.shot_notice_mentions("reading.bib:1")
                && v.shot_notice_mentions("reading.bib:2")
        })
        .await?;
        self.capture(cx, "citation-diagnostics.png")?;
        self.key(cx, "ctrl-end")?;
        self.key(cx, "left")?;
        self.key(cx, "ctrl-shift-k")?;
        self.wait_document_button(cx, "citation-query").await?;
        self.wait_document_button(cx, "citation-result-0").await?;
        self.paste_editor(cx, "practice")?;
        smol::Timer::after(Duration::from_millis(450)).await;
        self.wait_document_button(cx, "citation-result-0").await?;
        self.wait_document_button(cx, "citation-diagnostics")
            .await?;
        self.key(cx, "down")?;
        self.key(cx, "up")?;
        self.capture(cx, "citation-picker.png")?;
        self.key(cx, "enter")?;
        let expected = CITATION_SOURCE.replace("missing2020}", "missing2020,cepeda2006}");
        self.wait_editor(cx, "raw Markdown citation", |v, cx| {
            v.shot_working_source(cx) == expected
        })
        .await?;
        self.capture(cx, "citation-inserted.png")?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "raw citation undo", |v, cx| {
            v.shot_working_source(cx) == CITATION_SOURCE
        })
        .await?;
        self.key(cx, "ctrl-shift-k")?;
        self.wait_document_button(cx, "citation-result-0").await?;
        self.key(cx, "escape")?;
        self.key(cx, "ctrl-o")?;
        self.pick_editor_file(cx, dir, "paper-editor.tex").await?;
        self.wait_tex_fragment(cx, EXAMPLE_FORMULA).await?;
        self.wait_document_button(cx, "insert-citation").await?;
        let view = self
            .update(cx, |v, _, _| v.tabs[v.active_tab.unwrap()].viewer.clone())?
            .unwrap();
        let manuscript = self
            .update(cx, |_, _, cx| view.read(cx).shot_manuscript())?
            .unwrap();
        let bounds = self.wait_tex_fragment(cx, EXAMPLE_FORMULA).await?;
        cx.update_window(self.handle, |_, window, cx| {
            super::click_at(window, cx, bounds.center())
        })?;
        self.key(cx, "escape")?;
        let (mut expected, pos) = self.update(cx, |_, _, cx| {
            let m = manuscript.read(cx);
            (m.source().to_owned(), m.selection().head.byte)
        })?;
        let original = expected.clone();
        expected.insert_str(pos, r"\cite{cepeda2006}");
        self.click(cx, "insert-citation")?;
        self.wait_document_button(cx, "citation-result-0").await?;
        self.click(cx, "citation-result-0")?;
        self.wait_editor(cx, "SudaRe citation in included file", |v, cx| {
            let m = manuscript.read(cx);
            v.has_unsaved_changes(cx)
                && m.source() == expected
                && m.selection().head.byte == pos + r"\cite{cepeda2006}".len()
        })
        .await?;
        self.capture(cx, "citation-sudare.png")?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "SudaRe undo", |v, cx| {
            !v.has_unsaved_changes(cx) && manuscript.read(cx).source() == original
        })
        .await?;
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "document-source-editor")
            .await?;
        self.key(cx, "ctrl-home")?;
        self.key(cx, "ctrl-shift-k")?;
        self.wait_document_button(cx, "citation-result-0").await?;
        self.key(cx, "enter")?;
        self.wait_editor(cx, "raw TeX citation", |v, cx| {
            v.shot_working_source(cx)
                == format!(
                    "{}{}",
                    r"\cite{cepeda2006}",
                    PAPER.replace(
                        r"\begin{document}",
                        "\\bibliography{reading}\n\\begin{document}"
                    )
                )
        })
        .await?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "raw TeX undo", |v, cx| !v.has_unsaved_changes(cx))
            .await?;
        Ok(())
    }
}
