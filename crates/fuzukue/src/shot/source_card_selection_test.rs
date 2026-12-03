use fuzukue_proto::TexDocument;
use super::*;

#[test]
fn manuscript_selection_backward_and_long_press() {
    let (done, result) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        let (out, messages) = std::sync::mpsc::channel();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(),
                read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let path = "selection.tex";
                runner.update(cx, |view, window, cx| {
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.out = out.into();
                    view.switch_session("selection-test".into(), cx);
                    view.open_workspace_source(path.into(), None, window, cx);
                    view.complete_source_load_for_shot(view.source.active_id().unwrap(), "A synthetic source.", window, cx);
                })?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ResolveTex { request, .. } => Some(request),
                    _ => None,
                }).context("resolving the source")?;
                runner.update(cx, |view, window, cx| {
                    view.on_tex_resolved(request, vec![TexDocument {
                        root: path.into(), pdf: "selection.pdf".into(), existing_pdf: None, deck: None,
                    }], None, vec![], cx);
                    view.prepare_source_card_selection_test(path, window, cx);
                })?;
                runner.frame(cx)?;
                let (first, second) = runner.update(cx, |_, window, _| {
                    (window.shot_element_bounds("source-card-body-0").unwrap(),
                     window.shot_element_bounds("source-card-body-1").unwrap())
                })?;
                let left = first.origin + point(px(18.), px(10.));
                let right = first.origin + point(px(150.), px(10.));
                runner.drag(cx, left, right)?;
                runner.frame(cx)?;
                let forward = runner.update(cx, |view, _, _| view.source_card_selection_test_result())?
                    .context("forward selection popup")?.context("forward anchor")?;
                runner.drag(cx, right, left)?;
                runner.frame(cx)?;
                let anchor = runner.update(cx, |view, _, _| view.source_card_selection_test_result())?
                    .context("backward selection popup")?.context("backward anchor")?;
                ensure!(anchor == forward, "forward {forward:?}, backward {anchor:?}");
                let text = "A synthetic passage for keyboard navigation.";
                let [part] = anchor.parts() else { anyhow::bail!("invalid backward anchor {anchor:?}") };
                ensure!(!anchor.quote.is_empty() && text.get(part.range.start..part.range.end) == Some(anchor.quote.as_str()));

                let other = second.origin + point(px(100.), px(10.));
                runner.drag(cx, other, left)?;
                runner.frame(cx)?;
                let backward = runner.update(cx, |view, _, _| view.source_card_selection_test_result())?
                    .context("cross-unit popup")?.context("cross-unit anchor")?;
                let [start, end] = backward.parts() else { anyhow::bail!("invalid span {backward:?}") };
                ensure!(start.unit == "passage-0" && end.unit == "passage-1");
                ensure!(start.range.end == text.len() && end.range.start == 0);
                ensure!(backward.quote == format!("{}\n\n{}", &text[start.range.start..], &text[..end.range.end]));

                runner.update(cx, |view, _, _| view.protocol = fuzukue_proto::SIDEBAR_ROWS_PROTOCOL)?;
                runner.drag(cx, other, left)?;
                runner.frame(cx)?;
                ensure!(runner.update(cx, |view, _, _| view.source_card_selection_test_result())? == Some(None),
                    "a legacy connection cannot anchor a cross-unit selection");
                runner.update(cx, |view, _, _| view.protocol = fuzukue_proto::PROTOCOL_VERSION)?;

                cx.update_window(runner.handle, |_, window, cx| {
                    for phase in [gpui_kit::TouchPhase::Started, gpui_kit::TouchPhase::Ended] {
                        window.dispatch_event(PlatformInput::LongPress(gpui_kit::LongPressEvent {
                            phase, start_position: other, position: other,
                        }), cx);
                    }
                })?;
                runner.frame(cx)?;
                let anchor = runner.update(cx, |view, _, _| view.source_card_selection_test_result())?
                    .context("long-press selection popup")?.context("long-press anchor")?;
                let [part] = anchor.parts() else { anyhow::bail!("invalid long-press anchor {anchor:?}") };
                ensure!(part.unit == "passage-1" && !anchor.quote.is_empty());
                Ok(())
            })();
            done.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    result.recv().unwrap().unwrap();
}
