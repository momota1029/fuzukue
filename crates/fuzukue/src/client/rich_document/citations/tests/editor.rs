include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/citation-kyogo.rs"
));

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/citation-review.rs"
));

fn prepare_citations(dir: &Path, introduction: &Path) -> Result<()> {
    fs::write(introduction, CITATION_SOURCE)?;
    install_citation_store(dir)?;
    install_review_cards(dir, 4)?;
    for folder in ["src", "pool/records", "pool/claims"] {
        fs::create_dir_all(dir.join(folder))?;
    }
    fs::write(
        dir.join("src/spacing-review.md"),
        "---\nid: spacing-review\nkind: source\nbibkey: cepeda2006\nrelease: '2'\n---\n",
    )?;
    fs::write(
        dir.join("src/retest.md"),
        "---\nid: retest\nkind: source\nbibkey: roediger2006\nrelease: '1'\n---\n",
    )?;
    fs::write(dir.join("pool/records/reading.yaml"),
        "- {id: interval, src: spacing-review, src_release: '1', loc: Table 2}\n- {id: shorter, src: retest, src_release: '1', loc: Figure 4}\n- {id: background, src: retest}\n")?;
    fs::write(dir.join("pool/claims/timing.md"),
        "---\nid: timing\nkind: claim\nrequires: [method:compare]\ncontext: [background]\n---\n## Statement\nTest timing may affect recall.\n")?;
    let statement = if std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja") {
        "復習に適した間隔は、テストまでの期間によって変わる。"
    } else {
        "The best spacing between reviews depends on the time until the test."
    };
    fs::write(
        dir.join("pool/claims/recall.md"),
        format!(
            "---\nid: recall\nkind: claim\nsupports: [interval]\nagainst: [shorter]\nsearches: [spacing]\n---\n## Statement\n{statement}\n"
        ),
    )?;
    fs::write(
        dir.join("pool/reviews.yaml"),
        "recall: {date: 2026-05-01, result: pass, report: 92fc6a7d168b}\n",
    )?;
    fs::write(
        dir.join("analysis.tex"),
        r"\documentclass{article}
\bibliography{reading}
\begin{document}
We compare two reviews \cite{dunlosky2013,cepeda2006}
\input{chapter}
\nocite{*}
\end{document}",
    )?;
    fs::write(
        dir.join("chapter.tex"),
        r"\section{Spacing and retrieval}

How long should we wait between sessions?
We follow \citet{cepeda2006} for the spacing schedule.

The first group takes a test after one day.
The second group returns after one week.
See also \citep[Table 2]{cepeda2006,roediger2006}.",
    )?;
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
        let normal = self.update(cx, |_, window, _| window.viewport_size())?;
        for width in [320., 360., 380., 460., 550., 680.] {
            self.resize_scenario(cx, width, 820.).await?;
            self.check_editor_toolbar(cx)?;
        }
        self.resize_scenario(cx, 420., 820.).await?;
        self.check_editor_toolbar(cx)?;
        self.click(cx, "more-document-tools")?;
        self.wait_document_button(cx, "insert-citation").await?;
        self.capture(cx, "citation-tools-narrow.png")?;
        self.click(cx, "insert-citation")?;
        self.wait_document_button(cx, "citation-query").await?;
        self.key(cx, "escape")?;
        self.resize_scenario(cx, normal.width.into(), normal.height.into())
            .await?;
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
        // Leave room for diagnostics above the included example.
        self.update(cx, |_, window, _| {
            window.resize(gpui_kit::size(gpui_kit::px(1140.), gpui_kit::px(980.)));
        })?;
        self.open_editor_file(cx, "paper-editor.tex").await?;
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
        self.open_editor_file(cx, "analysis.tex").await?;
        self.wait_editor(cx, "citation manuscript", |v, cx| {
            v.shot_working_source(cx).contains("two reviews")
        })
        .await?;
        self.wait_document_button(cx, "toggle-document-source")
            .await?;
        if !self.editor_element(cx, "document-source-editor")? {
            self.click(cx, "toggle-document-source")?;
        }
        self.wait_document_button(cx, "show-citing-locations")
            .await?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..3 {
            self.key(cx, "down")?;
        }
        self.key(cx, "end")?;
        self.key(cx, "left")?;
        self.click(cx, "show-citing-locations")?;
        if let Err(error) = self.wait_document_button(cx, "citation-site-3").await {
            self.capture(cx, "citation-key-error.png")?;
            return Err(error);
        }
        self.click(cx, "citation-site-0")?;
        self.wait_editor(cx, "selected key in root", |v, cx| {
            v.command_context(cx).is_some_and(|context| {
                context
                    .selection
                    .is_some_and(|s| context.base.text.get(s.start..s.end) == Some("cepeda2006"))
            })
        })
        .await?;
        self.click(cx, "insert-citation")?;
        self.wait_document_button(cx, "citation-count-0").await?;
        self.capture(cx, "citation-counts.png")?;
        self.click(cx, "citation-count-0")?;
        self.wait_document_button(cx, "citation-site-3").await?;
        self.capture(cx, "citation-locations.png")?;
        self.click(cx, "citation-open-literature")?;
        if let Err(error) = self.wait_document_button(cx, "citation-literature-1").await {
            self.capture(cx, "citation-literature-error.png")?;
            return Err(error);
        }
        self.capture(cx, "citation-literature.png")?;
        self.click(cx, "citation-toggle-review")?;
        self.wait_document_button(cx, "citation-claim-0").await?;
        self.capture(cx, "citation-review.png")?;
        self.scroll_area_to(cx, "citation-review", &["citation-check-6"])?;
        smol::Timer::after(Duration::from_millis(150)).await;
        self.capture(cx, "citation-review-claim.png")?;
        self.scroll_area_to(cx, "citation-review", &["citation-check-9"])?;
        smol::Timer::after(Duration::from_millis(150)).await;
        self.capture(cx, "citation-review-teaching.png")?;
        self.scroll_area_to(cx, "citation-review", &["citation-dependent-10"])?;
        smol::Timer::after(Duration::from_millis(150)).await;
        self.capture(cx, "citation-review-run.png")?;
        self.scroll_area_to(cx, "citation-review", &["citation-dependent-4"])?;
        // A different counterevidence edition must block even an unchanged
        // Method target. Restore the original snapshot before retrying.
        let source = dir.join("src/retest.md");
        let saved = fs::read_to_string(&source)?;
        fs::write(&source, saved.replace("release: '1'", "release: '3'"))?;
        self.click(cx, "citation-dependent-4")?;
        self.wait_document_button(cx, "citation-error").await?;
        ensure!(self.editor_element(cx, "citation-toggle-review")?);
        fs::write(source, saved)?;
        self.scroll_area_to(cx, "citation-review", &["citation-dependent-4"])?;
        self.click(cx, "citation-dependent-4")?;
        self.wait_editor(cx, "selected Method card line", |v, cx| {
            v.shot_location_matches(
                "method/pool/toy/compare.md · 8:",
                "Compare the two intervals.",
                cx,
            ) && !v.has_unsaved_changes(cx)
        })
        .await?;
        self.capture(cx, "citation-review-jump.png")?;
        self.click(cx, "synctex-back")?;
        self.wait_document_button(cx, "insert-citation").await?;
        self.click(cx, "insert-citation")?;
        self.wait_document_button(cx, "citation-count-0").await?;
        self.click(cx, "citation-count-0")?;
        self.wait_document_button(cx, "citation-open-literature")
            .await?;
        self.click(cx, "citation-open-literature")?;
        self.wait_document_button(cx, "citation-toggle-review")
            .await?;
        self.click(cx, "citation-toggle-review")?;
        self.wait_document_button(cx, "citation-claim-0").await?;
        self.scroll_area_to(cx, "citation-review", &["citation-dependent-10"])?;
        self.click(cx, "citation-dependent-10")?;
        self.wait_editor(cx, "selected citation of counterevidence", |v, cx| {
            v.shot_location_matches("chapter.tex · 8:", "roediger2006", cx)
                && !v.has_unsaved_changes(cx)
        })
        .await?;
        self.capture(cx, "citation-review-related.png")?;
        self.click(cx, "synctex-back")?;
        self.wait_document_button(cx, "insert-citation").await?;
        self.click(cx, "insert-citation")?;
        self.wait_document_button(cx, "citation-count-0").await?;
        self.click(cx, "citation-count-0")?;
        self.wait_document_button(cx, "citation-open-literature")
            .await?;
        self.click(cx, "citation-open-literature")?;
        self.wait_document_button(cx, "citation-return-sites")
            .await?;
        self.click(cx, "citation-return-sites")?;
        self.wait_document_button(cx, "citation-site-1").await?;
        self.click(cx, "citation-site-1")?;
        self.wait_editor(cx, "selected key in included chapter", |v, cx| {
            v.shot_location_matches("chapter.tex · 4:", "cepeda2006", cx)
                && !v.has_unsaved_changes(cx)
        })
        .await?;
        self.wait_document_button(cx, "synctex-back").await?;
        self.capture(cx, "citation-jump.png")?;
        self.click(cx, "synctex-back")?;
        self.wait_document_button(cx, "document-source-editor")
            .await?;
        Ok(())
    }
}
