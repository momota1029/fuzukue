use super::*;

#[test]
fn sidebar_controls_fit_and_menus_stay_open_for_mouse_and_touch() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    window.resize(size(px(1480.), px(900.)));
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                })?;
                runner.frame(cx)?;
                let bounds = |cx: &mut AsyncApp, id: &str| {
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id))?
                        .with_context(|| format!("missing sidebar element {id}"))
                };
                let click = |cx: &mut AsyncApp, id: &str| runner.click(cx, ClickTarget::Element { id: id.into() });
                let wide = "thread-row-title-selected";
                let menu = "thread-menu-selected";
                assert!(bounds(cx, menu)?.top() >= bounds(cx, wide)?.top());
                let divider = bounds(cx, "sidebar-divider")?.center();
                runner.drag(cx, divider, divider + point(px(100.), px(0.)))?;
                runner.frame(cx)?;
                assert!(bounds(cx, menu)?.center().y < bounds(cx, wide)?.bottom());

                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                click(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "thread-menu-idle")?;
                click(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "cancel-thread-title")?;
                click(cx, "cancel-thread-title")?;
                runner.frame(cx)?;

                runner.tap_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                assert!(bounds(cx, "thread-menu-idle")?.center().y < bounds(cx, "thread-row-title-idle")?.bottom());
                runner.tap_element(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                runner.tap_element(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "cancel-thread-title")?;
                click(cx, "cancel-thread-title")?;
                runner.update(cx, |view, _, cx| seed_sidebar_plan(view, cx))?;
                runner.frame(cx)?;
                bounds(cx, "thread-busy-idle")?;
                let visible = |id: &str, cx: &mut AsyncApp| runner.update(cx, |_, window, _| window.shot_element_bounds(id).is_some());
                assert!(!visible("thread-close-button-idle", cx)?);
                click(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                click(cx, "thread-archive")?;
                assert!(!messages.try_iter().any(|message| match message {
                    fuzukue_proto::ClientMsg::InWorkspace { request, .. } => matches!(*request, fuzukue_proto::ClientMsg::ArchiveThread { .. }),
                    fuzukue_proto::ClientMsg::ArchiveThread { .. } => true,
                    _ => false,
                }));
                click(cx, "thread-tool-plan")?;
                runner.frame(cx)?;
                click(cx, "thread-goal-pause")?;
                assert!(messages.try_iter().any(|message| {
                    let request = match message {
                        fuzukue_proto::ClientMsg::InWorkspace { request, .. } => *request,
                        request => request,
                    };
                    matches!(request, fuzukue_proto::ClientMsg::PauseGoal { session } if session == "idle")
                }));
                runner.update(cx, |view, _, cx| {
                    let mut plan = view.thread_info.plans["idle"].0.clone();
                    plan.paused_by_user = true;
                    view.on_event(ServerEvent::PlanChanged {
                        session: "idle".into(), plan, progress: None, parallel_limits: Default::default(),
                    }, cx);
                })?;
                runner.frame(cx)?;
                bounds(cx, "thread-close-button-idle")?;
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn row_tooltips_have_the_same_height_and_offset() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1100., 800.).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                runner.update(cx, |view, window, cx| {
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.on_event(ServerEvent::Threads { threads: sidebar_fixture_threads(&[("tips", "Sidebar")]) }, cx);
                    view.select_sidebar_thread("tips".into(), window, cx);
                })?;
                let mut measurements = Vec::new();
                for id in ["thread-materials-tips", "thread-menu-tips", "thread-materials-tips"] {
                    runner.frame(cx)?;
                    runner.hover_element(cx, id)?;
                    runner.step(Step::WaitElement { id: "tooltip-popup".into() }, cx).await?;
                    pause(cx, 350).await;
                    runner.frame(cx)?;
                    let measurement = runner.update(cx, |_, window, _| -> Result<_> {
                        let tip = window.shot_element_bounds("tooltip-popup").context("missing tooltip")?;
                        let button = window.shot_element_bounds(id).context("missing button")?;
                        let view = window.viewport_size();
                        assert!(tip.top() >= px(0.) && tip.left() >= px(0.) && tip.bottom() <= view.height && tip.right() <= view.width);
                        assert!((tip.center().x - button.center().x).abs() <= px(1.));
                        Ok((tip.size.height, button.top() - tip.bottom()))
                    })??;
                    measurements.push(measurement);
                }
                assert_eq!(measurements[0], measurements[1]);
                assert_eq!(measurements[1], measurements[2]);
                runner.click(cx, ClickTarget::Element { id: "thread-materials-tips".into() })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("tooltip-popup").is_none())?);
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn background_row_popups_do_not_select_a_workspace_or_thread() {
    use fuzukue_proto::{ClientMsg, FileEntry, FileKind, FilePage};
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1250., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                })?;
                let check = |cx: &mut AsyncApp| -> Result<()> {
                    runner.update(cx, |view, _, _| {
                        assert_eq!(view.workspaces.active.as_deref(), Some("alpha"));
                        assert_eq!(view.active, "selected");
                        assert!(view.workspace_expanded(Some("bravo")));
                        assert_eq!(view.right, RightPane::None);
                    })?;
                    Ok(())
                };
                let click = |cx: &mut AsyncApp, id: &str| runner.click(cx, ClickTarget::Element { id: id.into() });
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-row-title-running")?;
                runner.frame(cx)?;
                click(cx, "thread-menu-running")?;
                check(cx)?;
                runner.key(cx, "Escape")?;
                runner.hover_element(cx, "thread-row-title-running")?;
                runner.frame(cx)?;
                runner.tap_element(cx, "thread-materials-running")?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ListWorkspaceFiles { request, workspace: Some(id), dir, documents: true, .. }
                        if id == "bravo" && dir.is_empty() => Some(request),
                    ClientMsg::SwitchWorkspace { .. } => panic!("popup switched workspace"),
                    _ => None,
                }).context("no scoped material listing")?;
                runner.update(cx, |view, _, cx| {
                    view.on_file_list(request, Ok(FilePage { entries: vec![FileEntry {
                        kind: FileKind::Directory, path: "papers".into(), name: "papers".into(),
                        size: 0, modified_ms: None, document: None,
                    }], truncated: false }));
                    cx.notify();
                })?;
                runner.frame(cx)?;
                runner.key(cx, "Down")?;
                runner.key(cx, "Down")?;
                runner.key(cx, "Right")?;
                assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::ListWorkspaceFiles {
                    workspace: Some(id), dir, .. } if id == "bravo" && dir == "papers")));
                check(cx)?;
                runner.key(cx, "Escape")?;
                check(cx)?;
                runner.hover_element(cx, "workspace-bravo")?;
                runner.frame(cx)?;
                click(cx, "workspace-folder-bravo")?;
                assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::ListWorkspaceFiles {
                    workspace: Some(id), documents: false, .. } if id == "bravo")));
                check(cx)?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |view, _, _| view.workspace_files_open(Some("bravo")))?);
                runner.key(cx, "Down")?;
                runner.key(cx, "Down")?;
                runner.key(cx, "Enter")?;
                assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::SwitchWorkspace { id } if id == "bravo")));
                check(cx)?;

                let select_workspace = |cx: &mut AsyncApp, id: &str| -> Result<()> {
                    runner.update(cx, |view, window, cx| {
                        sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: id.into(), replay: false }, window, cx);
                        sidebar_fixture_event(view, ServerEvent::Threads { threads: vec![] }, window, cx);
                    })?;
                    runner.frame(cx)
                };
                select_workspace(cx, "bravo")?;
                runner.update(cx, |view, _, _| {
                    assert_eq!(view.right, RightPane::Inbox);
                    assert!(view.sidebar.destinations.contains(&crate::sidebar::ViewDestination::Inbox));
                })?;
                select_workspace(cx, "alpha")?;
                runner.update(cx, |view, _, _| {
                    assert!(!view.sidebar.destinations.contains(&crate::sidebar::ViewDestination::Inbox));
                })?;
                select_workspace(cx, "bravo")?;
                click(cx, "tool-inbox")?;
                runner.frame(cx)?;
                click(cx, "tool-inbox-close")?;
                runner.update(cx, |view, _, _| {
                    assert_eq!(view.right, RightPane::None);
                    assert!(!view.sidebar.destinations.contains(&crate::sidebar::ViewDestination::Inbox));
                })?;

                runner.frame(cx)?;
                runner.tap_element(cx, "workspace-folder")?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |view, _, _| view.workspace_files_open(None))?);
                runner.tap_element(cx, "workspace-destination-tool-overview")?;
                runner.update(cx, |view, _, _| {
                    assert_eq!(view.right, RightPane::Overview);
                    assert!(!view.workspace_file_flyout_open());
                })?;
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn each_thread_wait_has_a_stop_and_releases_the_close_button() {
    use fuzukue_proto::{ChatWaitReason, ChatWaiting, ClientMsg, GoalTail};
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1100., 800.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.on_event(ServerEvent::Threads { threads: sidebar_fixture_threads(&[("wait", "Waiting")]) }, cx);
                    view.select_sidebar_thread("wait".into(), window, cx);
                })?;
                for reason in [Some(ChatWaitReason::UsagePaused { resume_at: None }), Some(ChatWaitReason::QueuedTurn),
                    Some(ChatWaitReason::BackgroundBuild), Some(ChatWaitReason::BackgroundTest), Some(ChatWaitReason::Watch), None] {
                    runner.update(cx, |view, _, cx| {
                        let mut waiting = ChatWaiting::default();
                        if let Some(reason) = reason {
                            waiting.threads.insert("wait".into(), Some(reason));
                        } else {
                            waiting.goal_status.insert("wait".into(), GoalTail::PendingVerification { reason: "Review output".into() });
                        }
                        view.on_event(ServerEvent::ChatWaiting { waiting }, cx);
                    })?;
                    runner.frame(cx)?;
                    assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-close-button-wait").is_none())?);
                    runner.click(cx, ClickTarget::Element { id: "stop-prompt".into() })?;
                    assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::StopThread { session } if session == "wait")));
                    runner.update(cx, |view, _, cx| {
                        view.on_event(ServerEvent::ChatWaiting { waiting: ChatWaiting::default() }, cx);
                    })?;
                    runner.frame(cx)?;
                    assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-close-button-wait").is_some())?);
                }
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn sidebar_hits_are_contiguous_through_nested_and_collapsed_rows() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1250., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                runner.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                    for id in ["bravo", "charlie", "delta", "empty"] {
                        view.remember_workspace_expansion(id.into(), false);
                    }
                    view.open_card_link("papers/synthetic#first".into(), cx);
                })?;
                runner.frame(cx)?;
                runner.update(cx, |_, window, _| -> Result<()> {
                    let mut rows = [
                        "sidebar-diary", "sidebar-memo-0", "workspace-alpha-header",
                        "workspace-git-item", "workspace-settings-item",
                        "thread-row-all-selected", "material-open-0", "material-open-1", "thread-row-all-idle",
                        "thread-row-all-active-running", "workspace-bravo-header",
                        "workspace-charlie-header", "workspace-delta-header", "workspace-empty-header",
                    ].into_iter().map(|id| window.shot_element_bounds(id).map(|bounds| (id, bounds))
                        .with_context(|| format!("missing row {id}"))).collect::<Result<Vec<_>>>()?;
                    rows.sort_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap());
                    for pair in rows.windows(2) {
                        assert_eq!(pair[0].1.bottom(), pair[1].1.top(), "{} and {}", pair[0].0, pair[1].0);
                    }
                    Ok(())
                })??;
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn wrapped_thread_controls_share_the_last_line_only_when_the_title_fits() {
    let scenario: Scenario = serde_json::from_str(include_str!("../../../../tests/shots/sidebar-materials-layout.json")).unwrap();
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1280., 900.).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                let temp = tempfile::tempdir()?;
                runner.update(cx, |view, _, _| view.appearance.isolate_shot_settings(temp.path().join("settings.toml")))?;
                for step in scenario.steps {
                    match step {
                        Step::Size { .. } => {}
                        Step::Screenshot { name } if name.starts_with("sidebar-wrap-") => {
                            runner.frame(cx)?;
                            runner.update(cx, |_, window, _| -> Result<()> {
                                let get = |id| window.shot_element_bounds(id).with_context(|| format!("missing element {id}"));
                                let controls = get("thread-row-controls-selected")?;
                                let title = get("thread-row-title-selected")?;
                                let button = get("thread-menu-selected")?;
                                let shared = window.shot_element_bounds("thread-title-last-line");
                                assert_eq!(shared.is_some(), name.ends_with("-shared"), "{name}");
                                assert!(button.size.height >= px(32.) && button.size.width >= px(32.));
                                if let Some(line) = shared {
                                    assert!(controls.top() >= line.top() && controls.bottom() <= line.bottom());
                                } else {
                                    assert!(controls.top() >= title.bottom());
                                }
                                Ok(())
                            })??;
                            if name == "sidebar-wrap-ja-separate" { break; }
                        }
                        step => runner.step(step, cx).await?,
                    }
                }
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn archive_is_a_divider_at_thread_depth_and_waiting_threads_can_stop() {
    use fuzukue_proto::{ChatWaiting, ClientMsg};
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1280., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                    seed_archive_fixture(view, cx);
                })?;
                runner.frame(cx)?;
                let click = |cx: &mut AsyncApp, id: &str| runner.click(cx, ClickTarget::Element { id: id.into() });
                let bounds = |cx: &mut AsyncApp, id: &str| {
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id))
                };
                assert!(bounds(cx, "thread-row-all-archived-wait")?.is_none());
                assert!(bounds(cx, "thread-row-all-archived-bravo")?.is_none());
                click(cx, "archived-threads-toggle")?;
                runner.frame(cx)?;
                click(cx, "archived-threads-toggle-bravo")?;
                runner.frame(cx)?;
                for (header, row) in [("archived-threads-toggle", "archived-wait"), ("archived-threads-toggle-bravo", "archived-bravo")] {
                    let header = bounds(cx, header)?.context("missing archive divider")?;
                    let thread = bounds(cx, &format!("thread-row-all-{row}"))?.context("missing archived thread")?;
                    assert_eq!(header.left(), thread.left());
                    assert_eq!(header.bottom(), thread.top());
                }
                let check_alignment = |cx: &mut AsyncApp| -> Result<()> {
                    let row = bounds(cx, "thread-row-all-idle")?.context("missing idle row")?;
                    let name_x = row.left() + crate::sidebar::SIDEBAR_ROW_INSET
                        + px(16.) + crate::sidebar::SIDEBAR_ICON_GAP;
                    for id in ["thread-row-title-idle", "thread-row-title-selected", "thread-row-title-archived-wait", "archived-threads-label", "workspace-git-item-name", "workspace-settings-item-name"] {
                        assert_eq!(bounds(cx, id)?.with_context(|| format!("missing {id}"))?.left(), name_x, "{id}");
                    }
                    for id in ["workspace-git-item-glyph", "workspace-settings-item-glyph"] {
                        assert_eq!(bounds(cx, id)?.with_context(|| format!("missing {id}"))?.left(), row.left() + crate::sidebar::SIDEBAR_ROW_INSET, "{id}");
                    }
                    let memo = bounds(cx, "memo-row-0")?.context("missing memo row")?;
                    assert_eq!(bounds(cx, "sidebar-memo-0-glyph")?.context("missing memo glyph")?.left(), memo.left() + crate::sidebar::SIDEBAR_ROW_INSET);
                    assert_eq!(bounds(cx, "sidebar-memo-0-name")?.context("missing memo name")?.left(), memo.left() + name_x - row.left());
                    let material = bounds(cx, "material-tab-0")?.context("missing material row")?;
                    assert_eq!(bounds(cx, "material-glyph-0")?.context("missing material glyph")?.left(), material.left() + crate::sidebar::SIDEBAR_ROW_INSET);
                    assert_eq!(bounds(cx, "material-name-0")?.context("missing material name")?.left(), material.left() + name_x - row.left());
                    let arrow = bounds(cx, "thread-documents-toggle-selected")?.context("missing disclosure")?;
                    let icon = bounds(cx, "thread-row-icon-idle")?.context("missing icon")?;
                    assert_eq!(arrow.left(), icon.left());
                    assert_eq!(arrow.left(), row.left());
                    Ok(())
                };
                check_alignment(cx)?;
                for id in ["workspace-git-item", "workspace-settings-item", "sidebar-memo-0"] {
                    click(cx, id)?;
                    runner.frame(cx)?;
                    check_alignment(cx)?;
                }
                click(cx, "thread-row-title-archived-wait")?;
                runner.frame(cx)?;
                check_alignment(cx)?;
                assert_eq!(runner.update(cx, |view, _, _| view.active.clone())?, "archived-wait");
                assert!(bounds(cx, "thread-close-button-archived-wait")?.is_none());
                click(cx, "stop-prompt")?;
                assert!(messages.try_iter().any(|message| match message {
                    ClientMsg::InWorkspace { request, .. } => matches!(*request, ClientMsg::StopThread { session } if session == "archived-wait"),
                    ClientMsg::StopThread { session } => session == "archived-wait",
                    _ => false,
                }));
                runner.update(cx, |view, _, cx| view.on_event(ServerEvent::ChatWaiting { waiting: ChatWaiting::default() }, cx))?;
                runner.frame(cx)?;
                assert!(bounds(cx, "thread-close-button-archived-wait")?.is_some());
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
