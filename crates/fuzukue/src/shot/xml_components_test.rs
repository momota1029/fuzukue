use super::*;
use fuzukue_proto::{Actor, ReviewFindingsOutcome};
use gpui_kit::EntityInputHandler as _;

const MESSAGE: &str = include_str!("../../../../tests/shots/fixtures/xml-components.md");
const UI_KIT: &str = include_str!("../../../../tests/shots/fixtures/ui-kit.md");
const SESSION: &str = "xml-components-fixture";
const DECK: &str = "research/concentration";

#[test]
fn xml_components_render_only_after_the_stream_closes_the_fence() {
    let offset = |tag: &str| MESSAGE.find(&format!("~~~fuzukue-v1\n<{tag}")).unwrap();
    let callout = format!("xml-component-callout-{}", offset("callout"));
    let table = format!("xml-component-table-{}", offset("table"));
    let finding = format!("xml-component-finding-{}", offset("finding"));
    let preview = format!("xml-component-finding-preview-{}", offset("finding"));
    let split = MESSAGE.find("</callout>\n~~~").unwrap() + "</callout>\n~~~".len();
    let (prefix, suffix) = MESSAGE.split_at(split);
    let delta = |text: &str| ServerEvent::TextDelta {
        session: SESSION.into(),
        item: "reply".into(),
        actor: Actor::Claude,
        text: text.into(),
    };
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            math::init(cx);
            let (handle, view) = open_workbench_at_size(cx, 1440., 1000.).unwrap();
            view.update(cx, |view, cx| {
                view.switch_session(SESSION.into(), cx);
                view.on_event(
                    ServerEvent::Workspace {
                        tabs: vec![],
                        deck: DECK.into(),
                    },
                    cx,
                );
                view.on_event(delta(prefix), cx);
            });

            cx.spawn(async move |cx| {
                let mut runner = Runner {
                    handle,
                    view,
                    target: None,
                    output: PathBuf::new(),
                    read_only: false,
                    seen: HashMap::new(),
                };
                let outcome: Result<()> = async {
                    runner
                        .step(
                            Step::WaitElement {
                                id: "xml-component-pending".into(),
                            },
                            cx,
                        )
                        .await?;
                    runner.update(cx, |_, window, _| {
                        assert!(window.shot_element_bounds(&callout).is_none());
                        assert!(window.shot_element_bounds("chat-code-copy").is_none());
                    })?;

                    runner.update(cx, |view, _, cx| view.on_event(delta(suffix), cx))?;
                    for id in [&callout, &table, &finding] {
                        runner
                            .step(Step::WaitElement { id: id.clone() }, cx)
                            .await?;
                    }
                    runner.update(cx, |_, window, _| {
                        assert!(window.shot_element_bounds(&preview).is_none());
                        assert!(window.shot_element_bounds("chat-code-copy").is_some());
                    })?;

                    let outcome: ReviewFindingsOutcome =
                        serde_json::from_value(serde_json::json!({
                            "kind": "loaded",
                            "snapshot": {
                                "open_count": 1, "card_open_counts": {},
                                "findings": [{
                                    "id": "cb38ac8b-d670-47be-91e3-9c4ecdb61d26",
                                    "summary": "Clarify the dependence on the number of factors",
                                    "detail": "A uniform constant is needed.",
                                    "severity": "major", "status": "open", "locations": [],
                                    "sources": [], "transitions": []
                                }]
                            }
                        }))?;
                    runner.update(cx, |view, _, cx| {
                        view.on_event(
                            ServerEvent::ReviewFindings {
                                deck: DECK.into(),
                                outcome,
                            },
                            cx,
                        );
                    })?;
                    runner
                        .step(
                            Step::WaitElement {
                                id: preview.clone(),
                            },
                            cx,
                        )
                        .await?;
                    runner.update(cx, |view, _, cx| {
                        view.on_event(
                            ServerEvent::Workspace {
                                tabs: vec![],
                                deck: "research/other".into(),
                            },
                            cx,
                        );
                    })?;
                    runner.frame(cx)?;
                    runner.update(cx, |_, window, _| {
                        assert!(window.shot_element_bounds(&preview).is_none());
                    })?;
                    Ok(())
                }
                .await;
                result.send(outcome).unwrap();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    completed.recv().unwrap().unwrap();
}

#[test]
fn bare_namespaced_xml_uses_commonmark_autolink_rules() {
    use gpui_kit::base::text::parse_markdown_ast;
    use markdown::mdast::Node;

    let parse = |source| {
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.math_text = true;
        options.constructs.math_flow = true;
        parse_markdown_ast(source, &options).unwrap()
    };
    let root = parse("<fuzukue:table>");
    let [Node::Paragraph(paragraph)] = root.children().unwrap().as_slice() else {
        panic!("{root:?}");
    };
    assert!(matches!(&paragraph.children[..], [Node::Link(link)] if link.url == "fuzukue:table"));
    for literal in ["</fuzukue:table>", r#"<fuzukue:table title="Example">"#] {
        let root = parse(literal);
        let [Node::Paragraph(paragraph)] = root.children().unwrap().as_slice() else {
            panic!("{root:?}");
        };
        assert!(matches!(&paragraph.children[..], [Node::Text(text)] if text.value == literal));
    }
    let source = "~~~fuzukue-v1\n<fuzukue:table>\n~~~\n";
    let root = parse(source);
    assert!(matches!(&root.children().unwrap()[..], [Node::Code(code)]
        if code.value == "<fuzukue:table>"));
}

#[test]
fn ui_kit_lays_out_nested_components_and_toggles_details() {
    let closed_details =
        "~~~fuzukue-v1\n<fuzukue:details title=\"Closed\">Notes</fuzukue:details>\n~~~\n";
    let open_details = "~~~fuzukue-v1\n<fuzukue:details title=\"Open\" open=\"true\">Notes</fuzukue:details>\n~~~\n";
    let reply = format!("{UI_KIT}\n{closed_details}\n{open_details}");
    let card_offset = reply.find("~~~fuzukue-v1").unwrap();
    let id = move |tag, path| format!("xml-component-{tag}-{card_offset}{path}");
    let details_offset = reply.find(closed_details).unwrap();
    let details_toggle = format!("xml-component-details-{details_offset}-toggle");
    let details_body = format!("xml-component-details-{details_offset}-body");
    let open_offset = reply.find(open_details).unwrap();
    let open_body = format!("xml-component-details-{open_offset}-body");
    let seed_reply = |view: &Entity<Workbench>, reply: &str, cx: &mut App| {
        view.update(cx, |view, cx| {
            view.switch_session(SESSION.into(), cx);
            view.on_event(
                ServerEvent::TextDelta {
                    session: SESSION.into(),
                    item: "ui-kit".into(),
                    actor: Actor::Claude,
                    text: reply.into(),
                },
                cx,
            );
            view.on_event(ServerEvent::TurnEnded { session: SESSION.into(), actor: Actor::Claude }, cx);
        });
    };
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            math::init(cx);
            let (handle, view) = open_workbench_at_size(cx, 1440., 1000.).unwrap();
            seed_reply(&view, &reply, cx);
            cx.spawn(async move |cx| {
                let mut runner = Runner {
                    handle,
                    view,
                    target: None,
                    output: PathBuf::new(),
                    read_only: false,
                    seen: HashMap::new(),
                };
                let outcome: Result<()> = async {
                    runner
                        .step(
                            Step::Theme {
                                theme: ShotTheme::Dark,
                            },
                            cx,
                        )
                        .await?;
                    let stat_a = id("stat", "-0-0");
                    let stat_b = id("stat", "-0-1");
                    let side_by_side = |_: &Workbench, window: &Window| {
                        window
                            .shot_element_bounds(&stat_a)
                            .zip(window.shot_element_bounds(&stat_b))
                            .is_some_and(|(a, b)| a.right() <= b.left() && a.top() == b.top())
                    };
                    runner
                        .wait_for(cx, "two stat columns", TIMEOUT_MS, side_by_side)
                        .await?;
                    runner.update(cx, |_, window, _| {
                        let bounds = |id: String| {
                            window
                                .shot_element_bounds(&id)
                                .with_context(|| format!("missing UI kit element {id}"))
                        };
                        let progress_id = id("progress", "-1");
                        let card = bounds(id("card", ""))?;
                        let progress = bounds(format!("{progress_id}-track"))?;
                        let fill = bounds(format!("{progress_id}-fill"))?;
                        let divider = bounds(id("divider", "-2"))?;
                        let list = bounds(id("list", "-4"))?;
                        assert!(card.top() < progress.top() && progress.bottom() <= divider.top());
                        assert!(divider.bottom() <= list.top() && list.bottom() <= card.bottom());
                        assert!(
                            (fill.size.width - progress.size.width * (10. / 13.)).abs() <= px(1.)
                        );
                        assert!(window.shot_element_bounds(&details_body).is_none());
                        assert!(window.shot_element_bounds(&open_body).is_some());
                        Ok::<_, anyhow::Error>(())
                    })??;
                    runner.click(cx, ClickTarget::Element { id: details_toggle })?;
                    runner
                        .step(
                            Step::WaitElement {
                                id: details_body.clone(),
                            },
                            cx,
                        )
                        .await?;
                    runner.key(cx, "space")?;
                    cx.update_window(runner.handle, |_, window, cx| {
                        let keystroke = Keystroke::parse("space").unwrap();
                        window.dispatch_event(
                            PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }),
                            cx,
                        );
                    })?;
                    runner
                        .wait_for(cx, "details close via keyboard", TIMEOUT_MS, |_, window| {
                            window.shot_element_bounds(&details_body).is_none()
                        })
                        .await?;
                    let (handle, view) = cx.update(|cx| {
                        // At this width the sidebar is hidden, so the transcript
                        // itself must be narrower than two stat tiles.
                        let (handle, view) = open_workbench_at_size(cx, 320., 1000.)?;
                        seed_reply(&view, UI_KIT, cx);
                        Ok::<_, anyhow::Error>((handle, view))
                    })?;
                    runner.handle = handle;
                    runner.view = view;
                    runner
                        .step(
                            Step::Theme {
                                theme: ShotTheme::Light,
                            },
                            cx,
                        )
                        .await?;
                    runner
                        .wait_for(
                            cx,
                            "stat tiles stack in narrow chat",
                            TIMEOUT_MS,
                            |_, window| {
                                window
                                    .shot_element_bounds(&stat_a)
                                    .zip(window.shot_element_bounds(&stat_b))
                                    .is_some_and(|(a, b)| {
                                        a.bottom() <= b.top() && a.left() == b.left()
                                    })
                            },
                        )
                        .await?;
                    Ok(())
                }
                .await;
                result.send(outcome).unwrap();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    completed.recv().unwrap().unwrap();
}


#[test]
fn flowchart_streams_and_lays_out_branches_at_narrow_width() {
    let scenario: Scenario =
        serde_json::from_str(include_str!("../../../../tests/shots/reply-flowchart.json")).unwrap();
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 680., 790.).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false,
                seen: HashMap::new(),
            };
            let outcome: Result<()> = async {
                for step in scenario.steps {
                    match step {
                        Step::Screenshot { name } => {
                            runner.update(cx, |_, window, _| {
                                let pending = window.shot_element_bounds("xml-component-pending").is_some();
                                assert_eq!(pending, name == "flowchart-streaming");
                                assert!(window.shot_element_bounds("xml-component-literal").is_none());
                            })?;
                        }
                        step => runner.step(step, cx).await?,
                    }
                }
                runner.step(Step::SeedChatReply {
                    text: "\n\n<fuzukue:card title=\"Broken\">Missing closing tag".into(),
                    streaming: true,
                    current_thread: false,
                }, cx).await?;
                runner.step(Step::WaitElement { id: "xml-component-pending".into() }, cx).await?;
                runner.step(Step::SeedChatReply { text: String::new(), streaming: false, current_thread: false }, cx).await?;
                runner.step(Step::WaitElement { id: "xml-component-literal".into() }, cx).await?;
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn reply_interactions_update_one_editable_draft_and_send_once() {
    const PREFIX: char = '\u{524d}';
    let scenario: Scenario =
        serde_json::from_str(include_str!("../../../../tests/shots/reply-interactions.json")).unwrap();
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 680., 930.).unwrap();
        let (out, messages) = std::sync::mpsc::channel();
        cx.spawn(async move |cx| {
            let mut runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false,
                seen: HashMap::new(),
            };
            let outcome: Result<()> = async {
                let click = |id: &str| Step::Click { id: Some(id.into()), x: None, y: None };
                let number = "Selection — Examples: 5";
                let methods = "Methods, assumptions, and notes for a reader new to the project";
                let selection = format!("Selection — Report sections: Summary, {methods}");
                for step in scenario.steps {
                    let ready = matches!(&step, Step::WaitElement { id } if id == "xml-interaction-0-option-0");
                    if !matches!(step, Step::Screenshot { .. }) {
                        runner.step(step, cx).await?;
                    }
                    if ready {
                        runner.update(cx, |view, _, _| view.out = out.clone().into())?;
                    }
                }
                runner.step(Step::AssertComposerText {
                    text: format!("Please prepare a draft.\n{selection}\n{number}"),
                }, cx).await?;
                runner.step(click("xml-interaction-1-increase"), cx).await?;
                let unexpected = messages.try_iter().collect::<Vec<_>>();
                assert!(unexpected.is_empty(), "unexpected client messages: {unexpected:?}");
                runner.update(cx, |view, window, cx| {
                    view.input.update(cx, |input, cx| {
                        input.replace_text_in_range(Some(0..0), &format!("{PREFIX} "), window, cx);
                    });
                })?;
                runner.step(click("xml-interaction-1-decrease"), cx).await?;
                // Clicking the selected option focuses it. Space operates it again.
                runner.step(click("xml-interaction-0-option-0"), cx).await?;
                runner.step(Step::AssertComposerText {
                    text: format!("{PREFIX} Please prepare a draft.\nSelection — Report sections: {methods}\nSelection — Examples: 3"),
                }, cx).await?;
                runner.frame(cx)?;
                cx.update_window(runner.handle, |_, window, cx| {
                    let mut keystroke = gpui_kit::Keystroke::parse("space").unwrap();
                    keystroke.key_char = Some(" ".into());
                    window.dispatch_event(PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                        keystroke: keystroke.clone(), is_held: false, prefer_character_input: false,
                    }), cx);
                    window.dispatch_event(PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }), cx);
                })?;
                let draft = format!("{PREFIX} Please prepare a draft.\n{selection}\nSelection — Examples: 3");
                runner.step(Step::AssertComposerText { text: draft.clone() }, cx).await?;
                runner.step(click("xml-interaction-0-remove"), cx).await?;
                let draft = format!("{PREFIX} Please prepare a draft.\nSelection — Examples: 3");
                runner.step(Step::AssertComposerText { text: draft.clone() }, cx).await?;
                assert!(messages.try_iter().next().is_none());
                runner.step(click("send-prompt"), cx).await?;
                assert!(matches!(messages.try_recv()?, ClientMsg::Prompt { session, text }
                    if session == "chat-reply-fixture" && text == draft));
                assert!(messages.try_iter().next().is_none());
                runner.step(Step::AssertComposerText { text: String::new() }, cx).await?;
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn reply_interactions_change_panel_display_only_until_explicit_insert() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 680., 790.).unwrap();
        let (out, messages) = std::sync::mpsc::channel();
        cx.spawn(async move |cx| {
            let mut runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false,
                seen: HashMap::new(),
            };
            let steps: Scenario = serde_json::from_str(r#"{"steps":[
                {"action":"locale","locale":"en"},
                {"action":"seed_chat_reply","text":"<fuzukue:tabs label=\"Report\"><fuzukue:panel label=\"First\">Overview.</fuzukue:panel><fuzukue:panel label=\"/help\">Details.</fuzukue:panel></fuzukue:tabs>\n\n<fuzukue:disclosure label=\"Notes\"><fuzukue:panel label=\"Sources\">Sources used.</fuzukue:panel></fuzukue:disclosure>"},
                {"action":"wait_element","id":"xml-interaction-0-show-1"},
                {"action":"click","id":"xml-interaction-0-show-1"},
                {"action":"click","id":"xml-interaction-1-show-0"},
                {"action":"assert_composer_text","text":""},
                {"action":"click","id":"xml-interaction-0-insert"},
                {"action":"assert_composer_text","text":"Selection — Report: /help"},
                {"action":"click","id":"xml-interaction-1-show-0"},
                {"action":"assert_composer_text","text":"Selection — Report: /help"}
            ]}"#).unwrap();
            let outcome = async {
                for step in steps.steps {
                    let ready = matches!(&step, Step::WaitElement { .. });
                    runner.step(step, cx).await?;
                    if ready {
                        runner.update(cx, |view, _, _| view.out = out.clone().into())?;
                    }
                }
                let unexpected = messages.try_iter().collect::<Vec<_>>();
                assert!(unexpected.is_empty(), "unexpected client messages: {unexpected:?}");
                Ok::<_, anyhow::Error>(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
