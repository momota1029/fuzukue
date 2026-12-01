use super::*;
use gpui_kit::Pixels;

#[test]
fn inactive_sidebar_close_buttons_preserve_active_view() {
    use crate::sidebar::ViewDestination;
    use fuzukue_proto::{FileEntry, FileKind};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1480., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
            };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                runner.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                    view.protocol = fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL;
                    view.sidebar.destinations.extend([ViewDestination::Library, ViewDestination::Trash]);
                    view.files.add_sidebar_folder_fixture(FileEntry {
                        path: "notes".into(),
                        name: "Notes".into(),
                        kind: FileKind::Directory,
                        size: 0,
                        modified_ms: None,
                        document: None,
                    }, vec![]);
                    view.remember_pdf_material("fixture.pdf", cx);
                    ViewDestination::Overview.open(view, window, cx);
                })?;
                runner.frame(cx)?;

                let close_inactive = |cx: &mut AsyncApp, row: &str, button: &str| -> Result<()> {
                    runner.hover_element(cx, row)?;
                    runner.frame(cx)?;
                    runner.hover_element(cx, button)?;
                    runner.frame(cx)?;
                    runner.click(cx, ClickTarget::Element { id: button.into() })?;
                    runner.frame(cx)?;
                    runner.update(cx, |view, window, _| -> Result<()> {
                        ensure!(window.shot_element_bounds(row).is_none(),
                            "{row} remained after clicking {button}");
                        ensure!(view.active == "selected" && !view.settings_open && view.right == RightPane::Overview,
                            "closing {row} changed the active view");
                        Ok(())
                    })?
                };

                for (row, button) in [
                    ("workspace-settings-item-row", "workspace-settings-item-close"),
                    ("workspace-git-item-row", "workspace-git-item-close"),
                    ("tool-library-row", "tool-library-close"),
                    ("tool-trash-row", "tool-trash-close"),
                    ("material-tab-1", "material-close-1"),
                    ("material-tab-0", "material-close-0"),
                    ("workspace-folder-row-notes", "workspace-folder-close-notes"),
                    ("thread-row-all-idle", "thread-close-button-idle"),
                ] {
                    close_inactive(cx, row, button)?;
                }

                // Older servers show memo rows in the sidebar.
                runner.update(cx, |view, _, cx| {
                    view.protocol = fuzukue_proto::DIARY_PROTOCOL - 1;
                    cx.notify();
                })?;
                runner.frame(cx)?;
                close_inactive(cx, "memo-row-0", "sidebar-memo-close-0")
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn hover_thread_scenario_dispatches_without_reentering_workbench() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1480., 900.).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
            };
            let outcome = async {
                runner.update(cx, seed_workspace_sidebar)?;
                runner.frame(cx)?;
                runner.step(Step::HoverThread { title: "Dogfooding".into() }, cx).await?;
                runner.frame(cx)?;
                runner.update(cx, |view, _, _| {
                    ensure!(view.sidebar.hovered_thread.as_ref().is_some_and(|(_, id)| id == "idle"),
                        "hover did not reach the thread row");
                    Ok::<_, anyhow::Error>(())
                })??;
                Ok::<_, anyhow::Error>(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

fn open_sidebar_preferences_fixture(cx: &mut App) -> Result<Runner> {
    let (handle, view) = open_workbench_at_size(cx, 1480., 900.)?;
    Ok(Runner {
        handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
    })
}

fn close_sidebar_row(runner: &Runner, cx: &mut AsyncApp, row: &str, button: &str) -> Result<()> {
    runner.frame(cx)?;
    runner.hover_element(cx, row)?;
    runner.frame(cx)?;
    runner.click(cx, ClickTarget::Element { id: button.into() })?;
    runner.frame(cx)
}

#[test]
fn closed_threads_survive_workbench_restart_and_reconnect() {
    use crate::conn::{ConnEvent, HttpTarget};
    use fuzukue_proto::{Actor, ChatWaitReason, ChatWaiting, Question, TrashItem, TrashKind, SIDEBAR_ATTENTION_PROTOCOL};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        cx.spawn(async move |cx| {
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let settings = temp.path().join("settings.toml");
                let server = HttpTarget::for_distribution_test("127.0.0.1:43101".parse()?);
                let other = HttpTarget::for_distribution_test("127.0.0.1:43102".parse()?);
                let rows = || {
                    let mut rows = sidebar_fixture_threads(&[("visible", "Visible"), ("closed", "Closed")]);
                    rows[1].updated = rows[0].updated + 1;
                    ServerEvent::Threads { revision: 0, threads: rows }
                };
                let old_action = || ServerEvent::WorkspaceSidebarAttention {
                    id: "alpha".into(),
                    pending: [("closed".into(), [("question:old".into(), 1)].into())].into(),
                };
                let attach = |view: &mut Workbench, http: HttpTarget, id: &str, window: &mut Window, cx: &mut Context<Workbench>| {
                    view.on_conn(ConnEvent::Reset(http), window, cx);
                    view.protocol = SIDEBAR_ATTENTION_PROTOCOL;
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: id.into(), replay: true }, window, cx);
                };

                let first = cx.update(open_sidebar_preferences_fixture)?;
                first.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(settings.clone());
                    attach(view, server.clone(), "alpha", window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert_eq!(view.active, "closed");
                    sidebar_fixture_event(view, old_action(), window, cx);
                })?;
                close_sidebar_row(&first, cx, "thread-row-all-closed", "thread-close-button-closed")?;
                assert!(first.update(cx, |view, window, _| view.thread_row_closed(None, "closed")
                    && view.active.is_empty() && window.shot_element_bounds("thread-row-all-closed").is_none())?);
                first.update(cx, |_, window, _| window.remove_window())?;
                drop(first);
                // The saved selection can predate the close, for example during a restart.
                crate::settings_file::update(&settings.with_extension("state.toml"), |state| {
                    state.extend(toml::from_str::<toml::Table>(
                        "[material_tabs_v1.alpha]\nactive_thread = 'closed'\n",
                    )?);
                    Ok(true)
                })?;

                let restarted = cx.update(open_sidebar_preferences_fixture)?;
                restarted.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(settings);
                    attach(view, server.clone(), "alpha", window, cx);
                    assert!(view.thread_row_closed(None, "closed"));
                    assert!(!view.threads_loaded);
                })?;
                restarted.frame(cx)?;
                restarted.update(cx, |view, window, cx| {
                    // An empty snapshot can come from a temporarily unreadable thread store.
                    sidebar_fixture_event(view, ServerEvent::Threads { revision: 0, threads: vec![] }, window, cx);
                    assert!(view.thread_row_closed(None, "closed"));
                    attach(view, server.clone(), "alpha", window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert_eq!(view.active, "visible");
                })?;
                restarted.frame(cx)?;
                restarted.update(cx, |view, window, cx| {
                    assert_eq!(view.active, "visible");
                    sidebar_fixture_event(view, old_action(), window, cx);
                    for reason in [
                        ChatWaitReason::UsagePaused { resume_at: None }, ChatWaitReason::Worker,
                        ChatWaitReason::QueuedTurn, ChatWaitReason::BackgroundBuild, ChatWaitReason::Goal,
                    ] {
                        sidebar_fixture_event(view, ServerEvent::ChatWaiting { waiting: ChatWaiting {
                            threads: [("closed".into(), Some(reason))].into(), ..Default::default()
                        }}, window, cx);
                        assert!(view.thread_row_closed(None, "closed"));
                    }

                    sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: "bravo".into(), replay: false }, window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert_eq!(view.active, "closed");
                    assert!(!view.thread_row_closed(None, "closed"));

                    sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: "alpha".into(), replay: true }, window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert!(view.thread_row_closed(None, "closed"));

                    attach(view, other, "alpha", window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert!(!view.thread_row_closed(None, "closed"));
                    attach(view, server.clone(), "alpha", window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert!(view.thread_row_closed(None, "closed"));
                    assert_eq!(view.active, "visible");
                })?;
                restarted.frame(cx)?;
                assert!(restarted.update(cx, |_, window, _| window.shot_element_bounds("thread-row-all-closed").is_none())?);

                restarted.update(cx, |view, window, cx| {
                    view.select_workspace_thread(Some("alpha".into()), "closed".into(), window, cx);
                    assert!(!view.thread_row_closed(None, "closed"));
                    assert_eq!(view.active, "closed");
                    view.close_thread_row(None, "closed", cx);

                    sidebar_fixture_event(view, ServerEvent::QuestionAsked {
                        session: "closed".into(), request_id: "question".into(), actor: Actor::Claude,
                        questions: vec![Question {
                            id: "choice".into(), header: None, question: "Continue?".into(),
                            options: vec![], multi_select: false, allow_other: true, secret: false,
                            optional: false, preserve_text: false, allow_empty: false,
                        }],
                    }, window, cx);
                    assert!(view.thread_row_closed(None, "closed"));
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebarAttention {
                        id: "alpha".into(),
                        pending: [("closed".into(), [
                            ("question:old".into(), 1),
                            ("question:new".into(), chrono::Utc::now().timestamp_millis() + 1000),
                        ].into())].into(),
                    }, window, cx);
                    assert!(!view.thread_row_closed(None, "closed"));

                    view.close_thread_row(None, "deleted", cx);
                    view.close_thread_row(None, "unavailable", cx);
                    sidebar_fixture_event(view, ServerEvent::TrashItems { items: vec![TrashItem {
                        id: "trash-entry".into(), kind: TrashKind::Thread, label: "Deleted".into(),
                        title: Some("Deleted".into()), source_id: Some("deleted".into()), expires_at: i64::MAX,
                    }] }, window, cx);
                    sidebar_fixture_event(view, ServerEvent::ThreadRestored {
                        session: "deleted".into(), events: vec![],
                    }, window, cx);
                    assert!(view.thread_row_closed(None, "deleted"));
                    assert!(view.thread_row_closed(None, "unavailable"));

                    attach(view, server, "alpha", window, cx);
                    sidebar_fixture_event(view, rows(), window, cx);
                    assert!(!view.thread_row_closed(None, "closed"));
                    assert!(view.thread_row_closed(None, "deleted"));
                    assert!(view.thread_row_closed(None, "unavailable"));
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
fn diary_threads_and_memo_rows_stay_closed_after_workbench_restart() {
    use fuzukue_proto::{LibraryHit, LibraryLocation, SidebarThreadActivity, DIARY_PROTOCOL, DIARY_WORKSPACE, SIDEBAR_ATTENTION_PROTOCOL};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        cx.spawn(async move |cx| {
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let settings = temp.path().join("settings.toml");
                let memo = "memos/example/card.md";
                let memo_hit = || LibraryHit {
                    title: "Example memo".into(), location: LibraryLocation::Memo { card: "example".into(), path: memo.into() },
                    deck: None, snippet: String::new(), highlights: vec![], score: 0., updated: 0,
                };
                let diary_rows = || ServerEvent::WorkspaceSidebar { revision: 0,
                    id: DIARY_WORKSPACE.into(),
                    threads: Some(sidebar_fixture_threads(&[("diary-entry", "Diary entry")])),
                    activity: Default::default(),
                };

                let first = cx.update(open_sidebar_preferences_fixture)?;
                first.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(settings.clone());
                    view.protocol = SIDEBAR_ATTENTION_PROTOCOL;
                    sidebar_fixture_event(view, diary_rows(), window, cx);
                })?;
                close_sidebar_row(&first, cx, "thread-row-all-diary-entry", "thread-close-button-diary-entry")?;
                assert!(first.update(cx, |view, _, _| view.thread_row_closed(Some(DIARY_WORKSPACE), "diary-entry"))?);
                first.update(cx, |view, _, cx| {
                    view.protocol = DIARY_PROTOCOL - 1;
                    cx.notify();
                })?;
                close_sidebar_row(&first, cx, "memo-row-0", "sidebar-memo-close-0")?;
                first.update(cx, |view, _, cx| {
                    view.sidebar.memo_hits = vec![memo_hit()];
                    cx.notify();
                })?;
                close_sidebar_row(&first, cx, "memo-row-0", "sidebar-memo-close-0")?;
                assert!(first.update(cx, |view, _, _| view.memo_row_closed("") && view.memo_row_closed(memo))?);
                first.update(cx, |_, window, _| window.remove_window())?;
                drop(first);

                let restarted = cx.update(open_sidebar_preferences_fixture)?;
                restarted.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(settings);
                    view.protocol = SIDEBAR_ATTENTION_PROTOCOL;
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebarError {
                        id: DIARY_WORKSPACE.into(), message: "Temporarily unavailable".into(),
                    }, window, cx);
                    sidebar_fixture_event(view, diary_rows(), window, cx);
                })?;
                restarted.frame(cx)?;
                assert!(restarted.update(cx, |view, window, _| view.thread_row_closed(Some(DIARY_WORKSPACE), "diary-entry")
                    && window.shot_element_bounds("thread-row-all-diary-entry").is_none())?);
                restarted.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebar { revision: 0,
                        id: DIARY_WORKSPACE.into(), threads: None,
                        activity: [("diary-entry".into(), SidebarThreadActivity { waiting: true, needs_input: true, ..Default::default() })].into(),
                    }, window, cx);
                    assert!(view.thread_row_closed(Some(DIARY_WORKSPACE), "diary-entry"));
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebarAttention {
                        id: DIARY_WORKSPACE.into(),
                        pending: [("diary-entry".into(), [
                            ("approval:new".into(), chrono::Utc::now().timestamp_millis() + 1000)
                        ].into())].into(),
                    }, window, cx);
                    assert!(!view.thread_row_closed(Some(DIARY_WORKSPACE), "diary-entry"));
                })?;
                restarted.frame(cx)?;
                assert!(restarted.update(cx, |_, window, _| {
                    window.shot_element_bounds("thread-row-all-diary-entry").is_some()
                        && window.shot_element_bounds("thread-busy-diary-entry").is_some()
                })?);

                restarted.update(cx, |view, _, cx| {
                    view.protocol = DIARY_PROTOCOL - 1;
                    view.sidebar.memo_hits = vec![memo_hit()];
                    cx.notify();
                })?;
                restarted.frame(cx)?;
                assert!(restarted.update(cx, |view, window, _| view.memo_row_closed("") && view.memo_row_closed(memo)
                    && window.shot_element_bounds("memo-row-0").is_none())?);
                restarted.update(cx, |view, window, cx| {
                    view.show_memos(window, cx);
                    assert!(!view.memo_row_closed("") && !view.memo_row_closed(memo));
                })?;
                restarted.frame(cx)?;
                assert!(restarted.update(cx, |_, window, _| window.shot_element_bounds("memo-row-0").is_some())?);
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn hovered_thread_controls_remain_clickable() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                runner.update(cx, |view, window, cx| {
                    window.resize(size(px(1480.), px(900.)));
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                    view.protocol = fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL;
                })?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                runner.tap_element(cx, "chat-input")?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-close-button-idle").is_none())?,
                    "unselected thread actions should hide after tapping outside the row");
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                let (close, menu) = runner.update(cx, |_, window, _| (
                    window.shot_element_bounds("thread-close-button-idle").unwrap(),
                    window.shot_element_bounds("thread-menu-idle").unwrap(),
                ))?;
                for position in [close.center(), point(close.left() + px(1.), close.center().y),
                    point(close.right() - px(1.), close.center().y),
                    point(close.center().x, close.top() + px(1.)),
                    point(close.center().x, close.bottom() - px(1.)),
                    point((menu.right() + close.left()) / 2., close.center().y)] {
                    for _ in 0..4 {
                        cx.update_window(runner.handle, |_, window, cx| {
                            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, ..Default::default() }), cx);
                        })?;
                        runner.frame(cx)?;
                        assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-close-button-idle").is_some())?, "control disappeared at {position:?}");
                    }
                }
                runner.click(cx, ClickTarget::Element { id: "thread-close-button-idle".into() })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |view, _, _| view.thread_row_closed(None, "idle") && view.active == "selected")?);
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-row-all-idle").is_none())?);
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn removed_row_button_hides_its_tooltip() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                let temp = tempfile::tempdir()?;
                runner.update(cx, |view, window, cx| {
                    window.resize(size(px(1480.), px(900.)));
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                    view.protocol = fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL;
                })?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-close-button-idle")?;
                runner.step(Step::WaitElement { id: "tooltip-popup".into() }, cx).await?;
                runner.update(cx, |view, _, cx| {
                    view.close_thread_row(None, "idle", cx);
                    cx.notify();
                })?;
                runner.frame(cx)?;
                pause(cx, 600).await;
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
fn workspace_switch_keeps_sidebar_thread_rows() {
    use fuzukue_proto::{FileEntry, FileKind};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1480., 1000.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.status = crate::ConnectionStatus::Connected;
                    view.workspaces.entries = ["alpha", "bravo"].map(|id| fuzukue_proto::WorkspaceInfo {
                        id: id.into(), title: id.into(), path: format!("/fixture/{id}"),
                        last_opened: Some(0), running: false,
                    }).into();
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: "alpha".into(), replay: false }, window, cx);
                    sidebar_fixture_event(view, ServerEvent::Threads { revision: 0,
                        threads: sidebar_fixture_threads(&[("idle", "Current thread")]),
                    }, window, cx);
                    view.open_workspace_git(cx);
                    view.files.add_sidebar_folder_fixture(FileEntry {
                        name: "Notes".into(), path: "notes".into(), kind: FileKind::Directory,
                        size: 0, modified_ms: None, document: None,
                    }, vec![FileEntry {
                        name: "Draft".into(), path: "notes/draft.md".into(), kind: FileKind::File,
                        size: 0, modified_ms: None, document: None,
                    }]);
                    view.select_sidebar_thread("idle".into(), window, cx);
                    view.open_material_file("draft.md".into(), None, window, cx);
                    view.select_sidebar_thread("idle".into(), window, cx);
                    view.remember_workspace_expansion("bravo".into(), true);
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebar { revision: 0,
                        id: "bravo".into(),
                        threads: Some(sidebar_fixture_threads(&[("release", "Release"), ("compile", "Compile")])),
                        activity: Default::default(),
                    }, window, cx);
                    view.transcripts.scoped = true;
                })?;
                let backlog = ["thread-row-all-release", "thread-row-all-compile"];
                let stable_rows = [
                    "workspace-git-item-row", "thread-row-all-idle", "material-tab-0",
                    "workspace-folder-row-notes", "workspace-child-notes/draft.md",
                ];
                let mut frames = Vec::new();
                let mut record = |cx: &mut AsyncApp, phase, selected, keep_bravo| -> Result<()> {
                    runner.frame(cx)?;
                    frames.push(runner.update(cx, |_, window, _| {
                        let bounds = |id: &str| window.shot_element_bounds(id);
                        let missing: Vec<_> = stable_rows.iter().copied().filter(|id| bounds(id).is_none()).collect();
                        let bravo = backlog.map(|id| bounds(id));
                        (
                            phase, missing,
                            if keep_bravo { bravo.iter().all(Option::is_some) } else { bravo.iter().all(Option::is_none) },
                            bravo[0].zip(bravo[1]).is_none_or(|(first, second)| first.top() < second.top()),
                            bounds(selected).is_some(),
                        )
                    })?);
                    Ok(())
                };
                let event = |cx: &mut AsyncApp, workspace: Option<&str>, event| runner.update(cx, |view, window, cx| {
                    view.on_conn(crate::conn::ConnEvent::Event(fuzukue_proto::Envelope {
                        seq: 0, workspace: workspace.map(str::to_owned), event,
                    }), window, cx);
                });
                let sync = || ServerEvent::ThreadSync { epoch: "sidebar-fixture".into(), through: 1, reset_sessions: vec![] };
                let select = |cx: &mut AsyncApp, id: &str| runner.click(cx, ClickTarget::Element {
                    id: format!("thread-row-title-{id}"),
                });
                let release = "thread-row-selection-release";
                let idle = "thread-row-selection-idle";
                record(cx, "before click", idle, true)?;
                select(cx, "release")?;
                assert!(messages.try_iter().any(|msg| matches!(msg, ClientMsg::SwitchWorkspace { id } if id == "bravo")));
                record(cx, "awaiting workspace acknowledgement", release, true)?;
                event(cx, None, ServerEvent::WorkspaceSidebar { revision: 0,
                    id: "bravo".into(), threads: None, activity: Default::default(),
                })?;
                record(cx, "activity-only update", release, true)?;
                event(cx, None, ServerEvent::WorkspaceSidebarError { id: "bravo".into(), message: "Temporary read error".into() })?;
                record(cx, "sidebar error", release, true)?;
                event(cx, None, ServerEvent::WorkspaceError { message: "Switch failed".into() })?;
                record(cx, "failed switch", idle, true)?;
                select(cx, "release")?;
                record(cx, "retry requested", release, true)?;
                event(cx, None, ServerEvent::WorkspaceSelected { id: "bravo".into(), replay: false })?;
                record(cx, "awaiting thread snapshot", release, true)?;
                event(cx, Some("bravo"), ServerEvent::Threads { revision: 0,
                    threads: sidebar_fixture_threads(&[("release", "Release"), ("compile", "Compile")]),
                })?;
                record(cx, "thread snapshot buffered", release, true)?;
                event(cx, Some("bravo"), sync())?;
                record(cx, "thread sync completed", release, true)?;
                assert!(runner.update(cx, |view, _, _| view.active == "release")?);

                select(cx, "idle")?;
                record(cx, "return requested", idle, true)?;
                select(cx, "compile")?;
                record(cx, "changed selection during switch", "thread-row-selection-compile", true)?;
                event(cx, None, ServerEvent::WorkspaceSelected { id: "alpha".into(), replay: false })?;
                record(cx, "return acknowledged before snapshot", "thread-row-selection-compile", true)?;
                event(cx, None, ServerEvent::WorkspaceSelected { id: "bravo".into(), replay: false })?;
                record(cx, "latest switch acknowledged", "thread-row-selection-compile", true)?;
                event(cx, Some("alpha"), ServerEvent::Threads { revision: 0, threads: Vec::new() })?;
                record(cx, "stale empty snapshot", "thread-row-selection-compile", true)?;
                event(cx, Some("bravo"), ServerEvent::Threads { revision: 0, threads: Vec::new() })?;
                record(cx, "empty snapshot buffered", "thread-row-selection-compile", true)?;
                event(cx, Some("bravo"), sync())?;
                record(cx, "authoritative empty snapshot", "", false)?;
                assert!(runner.update(cx, |view, _, _| view.active.is_empty())?);
                for (phase, missing, expected_bravo, ordered, selected) in frames {
                    assert!(missing.is_empty() && expected_bravo && ordered && (selected || phase == "authoritative empty snapshot"),
                        "{phase}: missing {missing:?}, expected Bravo rows {expected_bravo}, order kept {ordered}, selection shown {selected}");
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

                let idle_row = bounds(cx, "thread-row-all-idle")?;
                let idle_name = bounds(cx, "thread-row-title-idle")?;
                let idle_icon = bounds(cx, "thread-row-icon-idle")?;
                let name_offset = idle_name.origin - idle_row.origin;
                let icon_offset = idle_icon.origin - idle_row.origin;
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                let hovered_row = bounds(cx, "thread-row-all-idle")?;
                assert_eq!(bounds(cx, "thread-row-title-idle")?.origin - hovered_row.origin, name_offset);
                assert_eq!(bounds(cx, "thread-row-icon-idle")?.origin - hovered_row.origin, icon_offset);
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
                let selected_row = bounds(cx, "thread-row-all-idle")?;
                assert_eq!(bounds(cx, "thread-row-title-idle")?.origin - selected_row.origin, name_offset);
                assert_eq!(bounds(cx, "thread-row-icon-idle")?.origin - selected_row.origin, icon_offset);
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
                assert!(visible("thread-close-button-idle", cx)?);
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
                    view.on_event(ServerEvent::Threads { revision: 0, threads: sidebar_fixture_threads(&[("tips", "Sidebar")]) }, cx);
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
                runner.update(cx, |view, window, cx| {
                    view.on_file_list(request, Ok(FilePage { entries: vec![FileEntry {
                        kind: FileKind::Directory, path: "papers".into(), name: "papers".into(),
                        size: 0, modified_ms: None, document: None,
                    }], truncated: false }), window, cx);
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
                        sidebar_fixture_event(view, ServerEvent::Threads { revision: 0, threads: vec![] }, window, cx);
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
                runner.tap_element(cx, "workspace-destination-tool-research-issues")?;
                runner.update(cx, |view, _, _| {
                    assert_eq!(view.right, RightPane::ResearchIssues);
                    assert!(!view.workspace_file_flyout_open());
                })?;
                let creates_thread = |message: &ClientMsg| matches!(message,
                    ClientMsg::InWorkspace { request, .. } if matches!(**request, ClientMsg::NewThread)
                ) || matches!(message, ClientMsg::NewThread);
                messages.try_iter().for_each(drop);
                runner.hover_element(cx, "workspace-alpha")?;
                runner.frame(cx)?;
                assert!(!messages.try_iter().any(|message| {
                    matches!(message, ClientMsg::SwitchWorkspace { .. }) || creates_thread(&message)
                }));
                click(cx, "workspace-new-thread-alpha")?;
                let before_switch: Vec<_> = messages.try_iter().collect();
                assert!(before_switch.iter().any(|message| matches!(message, ClientMsg::SwitchWorkspace { id } if id == "alpha")));
                assert!(!before_switch.iter().any(creates_thread));
                select_workspace(cx, "alpha")?;
                assert!(messages.try_iter().any(|message| matches!(message,
                    ClientMsg::InWorkspace { id, request }
                        if id == "alpha" && matches!(*request, ClientMsg::NewThread)
                )));
                click(cx, "new-thread")?;
                assert!(messages.try_iter().any(|message| matches!(message,
                    ClientMsg::InWorkspace { id, request }
                        if id == "alpha" && matches!(*request, ClientMsg::NewThread)
                )));

                runner.frame(cx)?;
                click(cx, "app-menu")?;
                runner.frame(cx)?;
                click(cx, "menu-view")?;
                runner.frame(cx)?;
                runner.update(cx, |_, window, _| {
                    for id in ["tool-library", "tool-overview", "tool-branch-review", "tool-trash"] {
                        assert!(window.shot_element_bounds(id).is_some(), "{id}");
                    }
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
                    view.on_event(ServerEvent::Threads { revision: 0, threads: sidebar_fixture_threads(&[("wait", "Waiting")]) }, cx);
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
                        "sidebar-diary", "diary-memos", "workspace-alpha-header",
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
fn wrapped_thread_controls_reserve_only_the_last_line_without_changing_row_height() {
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
                            let offsets = |cx: &mut AsyncApp| runner.update(cx, |_, window, _| {
                                sidebar_row_offsets(window, "thread-row-all-selected", "thread-row-title-selected")
                            })?;
                            runner.update(cx, |view, window, cx| view.select_sidebar_thread("idle".into(), window, cx))?;
                            runner.frame(cx)?;
                            let unselected = offsets(cx)?;
                            let row_height = |cx: &mut AsyncApp| runner.update(cx, |_, window, _| {
                                window.shot_element_bounds("thread-row-all-selected").unwrap().size.height
                            });
                            let idle_height = row_height(cx)?;
                            runner.hover_element(cx, "thread-row-title-selected")?;
                            runner.frame(cx)?;
                            assert_eq!(row_height(cx)?, idle_height, "hover in {name}");
                            runner.update(cx, |view, window, cx| view.select_sidebar_thread("selected".into(), window, cx))?;
                            runner.frame(cx)?;
                            assert_eq!(row_height(cx)?, idle_height, "selection in {name}");
                            unselected.assert_matches(offsets(cx)?, &name);
                            runner.update(cx, |_, window, _| -> Result<()> {
                                let get = |id| window.shot_element_bounds(id).with_context(|| format!("missing element {id}"));
                                let controls = get("thread-row-controls-selected")?;
                                let title = get("thread-row-title-selected")?;
                                let row = get("thread-row-all-selected")?;
                                let idle_title = get("thread-row-title-idle")?;
                                let idle_row = get("thread-row-all-idle")?;
                                assert_eq!(title.top() - row.top(), idle_title.top() - idle_row.top(), "first line moved in {name}");
                                if name.ends_with("-one-line") {
                                    assert_eq!(title.size.height, idle_title.size.height, "title height in {name}");
                                } else {
                                    assert!(title.size.height > idle_title.size.height, "title height in {name}");
                                }
                                let disclosure = get("thread-documents-toggle-selected")?;
                                let idle_glyph = get("thread-row-icon-idle")?;
                                assert_eq!(disclosure.center().y - row.top(), idle_glyph.center().y - idle_row.top(), "glyph moved in {name}");
                                let button = get("thread-menu-selected")?;
                                let line = get("thread-row-title-selected-last-line")?;
                                assert!(button.size.height >= px(32.) && button.size.width >= px(32.));
                                assert!((controls.center().y - line.center().y).abs() <= px(1.), "controls in {name}");
                                assert!(controls.top() >= row.top() && controls.bottom() <= row.bottom());
                                assert!(line.right() <= controls.left(), "title crosses the controls in {name}");
                                assert_eq!(controls.right(), row.right(), "controls' right edge in {name}");
                                Ok(())
                            })??;
                            if name == "sidebar-wrap-one-line" { break; }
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
                    assert_eq!(header.left() + crate::sidebar::TREE_CHILD_INDENT, thread.left());
                    assert_eq!(header.bottom(), thread.top());
                }
                click(cx, "thread-row-title-archived-wait")?;
                runner.frame(cx)?;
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

#[derive(Debug)]
struct SidebarRowOffsets {
    name_x: Pixels,
    first_glyph: (f32, f32),
    leading_glyph: (f32, f32),
}

fn sidebar_row_offsets(window: &Window, row_id: &str, name_id: &str) -> Result<SidebarRowOffsets> {
    let bounds = |id| window.shot_element_bounds(id)
        .with_context(|| format!("missing sidebar element {id}"));
    let scale = window.scale_factor();
    let row = bounds(row_id)?;
    let name = bounds(name_id)?;
    let name_x = name.left() - row.left();
    let row = row.scale(scale);
    let name = name.scale(scale);
    let sprites = || window.painted_glyphs().map(|(glyph, _)| glyph);
    let leading = sprites().find(|glyph| {
        glyph.center().x >= row.left() && glyph.right() <= name.left()
            && glyph.top() >= row.top() && glyph.bottom() <= row.bottom()
    }).with_context(|| format!("no leading glyph in {row_id}"))?;
    let first_pitch = row.top().0 + f32::from(crate::sidebar::TREE_ROW_PITCH) * scale;
    let first = sprites().filter(|glyph| {
        glyph.center().x >= name.left() && glyph.center().x <= name.right()
            && glyph.top() >= row.top() && glyph.center().y.0 < first_pitch
    }).min_by(|a, b| a.left().0.total_cmp(&b.left().0).then(a.top().0.total_cmp(&b.top().0)))
        .with_context(|| format!("no first-line text in {row_id}"))?;
    Ok(SidebarRowOffsets {
        name_x,
        first_glyph: (first.left().0 - row.left().0, first.top().0 - row.top().0),
        leading_glyph: (leading.center().x.0 - row.left().0, leading.center().y.0 - row.top().0),
    })
}

impl SidebarRowOffsets {
    fn assert_matches(&self, actual: Self, row: &str) {
        assert_eq!(actual.name_x, self.name_x, "name inset in {row}");
        // Rasterized glyphs can snap to the next device pixel when the row origin moves.
        for (expected, actual) in [
            (self.first_glyph, actual.first_glyph),
            (self.leading_glyph, actual.leading_glyph),
        ] {
            assert!((expected.0 - actual.0).abs() <= 1. && (expected.1 - actual.1).abs() <= 1.,
                "glyph moved in {row}: expected {expected:?}, got {actual:?}");
        }
    }
}

fn assert_single_spine(
    window: &Window, theme: &gpui_kit::component::Theme, disclosure: &str, last_child: &str,
) -> Result<()> {
    let scale = window.scale_factor();
    let arrow = window.shot_element_bounds(disclosure)
        .with_context(|| format!("missing disclosure {disclosure}"))?.scale(scale);
    let child = window.shot_element_bounds(last_child)
        .with_context(|| format!("missing last child {last_child}"))?.scale(scale);
    let x = arrow.left().0 + 20. * scale;
    let top = arrow.center().y.0 + 9. * scale;
    let elbow_y = child.top().0 + f32::from(crate::sidebar::TREE_ROW_PITCH) * scale / 2.;
    let color = Some(theme.sidebar.blend(theme.sidebar_border.opacity(0.55)));
    let close = |actual: f32, expected: f32| (actual - expected).abs() < 0.02;
    let paths = window.painted_paths();
    let mut spines = paths.iter().filter(|path| {
        path.color.as_solid() == color
            && close(path.bounds.left().0, x - scale)
            && close(path.bounds.top().0, top)
    });
    let spine = spines.next().with_context(|| format!("missing spine for {disclosure}"))?;
    assert!(spines.next().is_none(), "additional spine for {disclosure}");
    assert!(close(spine.bounds.bottom().0, elbow_y + scale),
        "end of spine for {disclosure}: got {:?}, expected {}", spine.bounds.bottom(), elbow_y + scale);
    let top_edge: Vec<_> = spine.vertices.iter()
        .filter(|vertex| close(vertex.xy_position.y.0, top))
        .map(|vertex| vertex.xy_position.x.0)
        .collect();
    assert!(top_edge.iter().any(|&edge| close(edge, x - scale)), "left edge for {disclosure}");
    assert!(top_edge.iter().any(|&edge| close(edge, x)), "right edge for {disclosure}");

    let elbow_end = child.left().0 + 7. * scale;
    for y in [elbow_y, elbow_y + scale] {
        assert!(spine.vertices.iter().any(|vertex| {
            close(vertex.xy_position.x.0, elbow_end) && close(vertex.xy_position.y.0, y)
        }), "last elbow for {disclosure}");
    }
    Ok(())
}

fn assert_sidebar_sibling_columns(
    window: &Window,
    theme: &gpui_kit::component::Theme,
    rows: &[(&str, &str)],
    selected: &[&str],
) -> Result<()> {
    use crate::sidebar::{SIDEBAR_ICON_GAP, SIDEBAR_ROW_INSET};

    let scale = window.scale_factor();
    let name_offset = SIDEBAR_ROW_INSET + px(16.) + SIDEBAR_ICON_GAP;
    let bounds = |id| window.shot_element_bounds(id)
        .with_context(|| format!("missing sidebar element {id}"));
    let quads = window.painted_quads();
    let paths = window.painted_paths();
    let guide_color = theme.sidebar.blend(theme.sidebar_border.opacity(0.55));
    let mut columns = None;
    for &(row_id, name_id) in rows {
        let row = bounds(row_id)?;
        let name_x = bounds(name_id)?.left();
        assert_eq!(name_x - row.left(), name_offset, "name inset in {row_id}");
        let row = row.scale(scale);
        let painted_name_x = f32::from(name_x) * scale;
        // SVGs and text share the sprite list. Only the leading icon or arrow
        // is painted wholly inside the row to the left of its label.
        let mut sprites = window.painted_glyphs().filter(|(glyph, _)| {
            glyph.center().x >= row.left() && glyph.right().0 <= painted_name_x
                && glyph.top() >= row.top() && glyph.bottom() <= row.bottom()
        });
        let (glyph, _) = sprites.next().with_context(|| format!("no painted glyph in {row_id}"))?;
        assert!(sprites.next().is_none(), "multiple leading glyphs in {row_id}");

        let center_x = glyph.center().x.0;
        let (sibling_x, sibling_name_x) = *columns.get_or_insert((center_x, name_x));
        assert_eq!(name_x, sibling_name_x, "{name_id}");
        // A 15 px SVG and an even-sized SVG can snap half a device pixel apart.
        assert!((center_x - sibling_x).abs() <= 0.5, "glyph center in {row_id}: {center_x} vs {sibling_x}");
        assert!((center_x - row.left().0 - 20. * scale).abs() <= 0.5, "glyph inset in {row_id}");
        assert!(painted_name_x - glyph.right().0 <= 9. * scale, "name gap in {row_id}");

        let elbow_end = row.left().0 + 7. * scale;
        let elbow_top = row.top().0 + f32::from(crate::sidebar::TREE_ROW_PITCH) * scale / 2.;
        let elbow = paths.iter().any(|path| {
            path.color.as_solid() == Some(guide_color)
                && [elbow_top, elbow_top + scale].into_iter().all(|y| {
                    path.vertices.iter().any(|vertex| {
                        (vertex.xy_position.x.0 - elbow_end).abs() < 0.02
                            && (vertex.xy_position.y.0 - y).abs() < 0.02
                    })
                })
        });
        assert!(elbow, "no painted elbow in {row_id}");
        assert!(glyph.left().0 - elbow_end >= 3. * scale, "elbow gap in {row_id}");

        let selection = quads.iter().find(|quad| {
            let background = quad.bounds;
            quad.background.as_solid() == Some(theme.muted)
                && background.top() == row.top() && background.bottom() == row.bottom()
                && background.left() >= row.left() && background.left() < glyph.left()
                && background.right() > glyph.right()
        });
        assert_eq!(selection.is_some(), selected.contains(&row_id), "selection in {row_id}");
        if let Some(selection) = selection {
            assert!(selection.bounds.left().0 >= elbow_end, "selection overlaps guide in {row_id}");
            assert!(glyph.left().0 - selection.bounds.left().0 >= 3. * scale, "selection padding in {row_id}");
        }
    }
    Ok(())
}

#[test]
fn painted_sidebar_glyphs_and_names_align_across_sibling_rows() {
    use fuzukue_proto::{FileEntry, FileKind, LibraryHit, LibraryLocation, WorkspaceInfo};
    use gpui_kit::component::ActiveTheme as _;

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1280., 1100.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
            };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, _messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, _, _| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    view.out = out.into();
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.status = crate::ConnectionStatus::Connected;
                    view.workspaces.entries = [
                        ("alpha", "Alpha workspace notes"), ("bravo", "Bravo workspace notes"),
                    ].into_iter().map(|(id, title)| WorkspaceInfo {
                        id: id.into(),
                        title: title.into(),
                        path: format!("/fixture/{id}"),
                        last_opened: Some(0),
                        running: false,
                    }).collect();
                })?;

                let workspace_rows = [
                    ("workspace-git-item-row", "workspace-git-item-name"),
                    ("workspace-settings-item-row", "workspace-settings-item-name"),
                    ("thread-row-all-plain", "thread-row-title-plain"),
                    ("thread-row-all-docs", "thread-row-title-docs"),
                    ("material-tab-0", "material-name-0"),
                    ("workspace-folder-row-folder", "workspace-folder-name-folder"),
                    ("workspace-folder-row-empty", "workspace-folder-name-empty"),
                    ("archived-threads-toggle", "archived-threads-label"),
                    ("tool-library-row", "tool-library-name"),
                ];
                let archive_children = [("thread-row-all-archived", "thread-row-title-archived")];
                let folder_children = [
                    ("workspace-child-folder/nested", "workspace-child-name-folder/nested"),
                    ("workspace-child-folder/note.md", "workspace-child-name-folder/note.md"),
                ];
                let thread_children = [
                    ("material-tab-1", "material-name-1"),
                    ("material-tab-2", "material-name-2"),
                ];
                let diary_children = [("diary-memos-row", "diary-memos-name")];
                let click = |cx: &mut AsyncApp, id: &str| {
                    runner.click(cx, ClickTarget::Element { id: id.into() })?;
                    runner.frame(cx)
                };

                for (workspace, other) in [("alpha", "bravo"), ("bravo", "alpha")] {
                    runner.update(cx, |view, window, cx| {
                        sidebar_fixture_event(view, ServerEvent::WorkspaceSelected { id: workspace.into(), replay: false }, window, cx);
                        view.remember_workspace_expansion(workspace.into(), true);
                        view.remember_workspace_expansion(other.into(), false);
                        let mut threads = sidebar_fixture_threads(&[
                            ("plain", "Plain thread"),
                            ("docs", "Review the source materials and confirm the reference links and all open questions"),
                            ("archived", "Archived thread"),
                        ]);
                        threads[2].archived = true;
                        sidebar_fixture_event(view, ServerEvent::Threads { threads, revision: 0 }, window, cx);
                        view.open_workspace_git(cx);
                        view.sidebar.destinations.insert(crate::sidebar::ViewDestination::Library);
                        view.show_sidebar_settings(true, cx);
                        let entry = |path: &str, kind| FileEntry {
                            path: path.into(),
                            name: path.rsplit('/').next().unwrap().into(),
                            kind,
                            size: 0,
                            modified_ms: None,
                            document: None,
                        };
                        let folder = FileEntry {
                            name: "Folder with a detailed description of the workspace documents and the reviewed draft".into(),
                            ..entry("folder", FileKind::Directory)
                        };
                        view.files.add_sidebar_folder_fixture(folder, vec![
                            entry("folder/nested", FileKind::Directory),
                            entry("folder/note.md", FileKind::File),
                        ]);
                        view.files.add_sidebar_folder_fixture(entry("empty", FileKind::Directory), vec![]);
                        let workspace_file = crate::materials::Material::File {
                            path: "Workspace notes on the draft, its references, and the decisions recorded during the review.md".into(),
                        };
                        view.open_sidebar_material(workspace_file.clone(), window, cx);
                        view.mark_workspace_material(&workspace_file, cx);
                        view.select_sidebar_thread("docs".into(), window, cx);
                        view.open_material_file("first.md".into(), None, window, cx);
                        view.open_material_file("second.md".into(), None, window, cx);
                        view.select_sidebar_thread("plain".into(), window, cx);
                    })?;
                    runner.update(cx, |view, _, cx| {
                        view.appearance.remember_sidebar_width(400.)?;
                        cx.notify();
                        Ok::<_, anyhow::Error>(())
                    })??;
                    runner.frame(cx)?;
                    click(cx, "archived-threads-toggle")?;
                    let workspace_arrow = format!("workspace-disclosure-{workspace}");
                    let guides = [
                        ("sidebar-diary-disclosure", "diary-memos-row"),
                        (workspace_arrow.as_str(), "archived-threads-toggle"),
                        ("thread-documents-toggle-docs", "material-tab-2"),
                        ("workspace-expand-folder", "workspace-child-folder/note.md"),
                        ("archived-threads-arrow", "thread-row-all-archived"),
                    ];

                    for scale in [1., 1.25, 1.5, 1.75, 2.] {
                        for font_size in [16., 20.] {
                            runner.update(cx, |_, window, cx| {
                                window.set_scale_factor(scale);
                                gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(font_size));
                                window.set_rem_size(px(font_size));
                                cx.notify();
                            })?;
                            runner.frame(cx)?;
                            runner.update(cx, |_, window, cx| -> Result<()> {
                                for (disclosure, last) in guides {
                                    assert_single_spine(window, cx.theme(), disclosure, last)?;
                                }
                                Ok(())
                            })??;
                        }
                    }
                    // Exercise a fractional scroll input with the real sidebar scroll handler.
                    let scroll_delta = px(20.75);
                    runner.update(cx, |view, window, cx| {
                        window.set_scale_factor(1.25);
                        // Overflow below the rows under test, keeping their elbows visible.
                        view.workspaces.entries.extend((0..32).map(|n| WorkspaceInfo {
                            id: format!("overflow-{n}"),
                            title: "Overflow fixture".into(),
                            path: format!("/fixture/overflow-{n}"),
                            last_opened: None,
                            running: false,
                        }));
                        cx.notify();
                    })?;
                    runner.frame(cx)?;
                    let before_scroll = runner.update(cx, |_, window, cx| -> Result<_> {
                        // Send the wheel event inside the sidebar's scroll viewport.
                        let row = window.shot_element_bounds("workspace-folder-row-folder")
                            .context("missing folder before scrolling")?;
                        let sidebar = window.shot_element_bounds("workspace-sidebar")
                            .context("missing workspace sidebar")?;
                        window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                            position: point(row.center().x, sidebar.center().y),
                            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), -scroll_delta)),
                            touch_phase: gpui_kit::TouchPhase::Moved,
                            ..Default::default()
                        }), cx);
                        Ok(row.top())
                    })??;
                    runner.frame(cx)?;
                    runner.update(cx, |_, window, cx| -> Result<()> {
                        let after = window.shot_element_bounds("workspace-folder-row-folder")
                            .context("missing scrolled folder")?.top();
                        // GPUI snaps the scroll translation to the device pixel grid.
                        assert!((before_scroll - after - window.pixel_snap(scroll_delta)).abs() < px(0.01),
                            "sidebar scroll offset: {}", before_scroll - after);
                        assert_single_spine(window, cx.theme(), "workspace-expand-folder",
                            "workspace-child-folder/note.md")?;
                        Ok(())
                    })??;

                    runner.update(cx, |view, window, cx| {
                        view.workspaces.entries.retain(|entry| !entry.id.starts_with("overflow-"));
                        window.set_scale_factor(1.);
                        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(16.));
                        window.set_rem_size(px(16.));
                        cx.notify();
                    })?;
                    runner.frame(cx)?;

                    let headers = [
                        ("sidebar-diary-row", "sidebar-diary-name"),
                        ("workspace-alpha-header", "workspace-alpha-name"),
                        ("workspace-bravo-header", "workspace-bravo-name"),
                    ];
                    let sibling_groups = [workspace_rows.as_slice(), &folder_children, &thread_children,
                        &diary_children, &archive_children];
                    let rows = sibling_groups.into_iter().chain([headers.as_slice()]);
                    let measure = |cx: &mut AsyncApp, row, name| {
                        runner.update(cx, |_, window, _| sidebar_row_offsets(window, row, name))?
                    };
                    let mut initial = HashMap::new();
                    for (row, name) in rows.clone().flatten().copied() {
                        initial.insert(row, measure(cx, row, name)?);
                        runner.hover_element(cx, name)?;
                        runner.frame(cx)?;
                        initial[row].assert_matches(measure(cx, row, name)?, row);
                        runner.update(cx, |_, window, cx| -> Result<()> {
                            for (disclosure, last) in guides {
                                assert_single_spine(window, cx.theme(), disclosure, last)?;
                            }
                            Ok(())
                        })??;
                    }
                    for (toggle, row, name) in [
                        ("sidebar-diary", headers[0].0, headers[0].1),
                        ("workspace-disclosure-alpha", headers[1].0, headers[1].1),
                    ] {
                        for _ in 0..2 {
                            click(cx, toggle)?;
                            initial[row].assert_matches(measure(cx, row, name)?, row);
                        }
                    }
                    for status in [true, false] {
                        runner.update(cx, |view, _, cx| {
                            view.workspaces.entries.iter_mut().for_each(|entry| entry.running = status);
                            view.on_event(ServerEvent::TurnActivity { session: "plain".into(), running: status }, cx);
                            cx.notify();
                        })?;
                        runner.frame(cx)?;
                        for (row, name) in [headers[1], headers[2], workspace_rows[2]] {
                            initial[row].assert_matches(measure(cx, row, name)?, row);
                        }
                    }
                    for width in [245., 400.] {
                        runner.update(cx, |view, _, cx| {
                            view.appearance.remember_sidebar_width(width)?;
                            cx.notify();
                            Ok::<_, anyhow::Error>(())
                        })??;
                        runner.frame(cx)?;
                        for (row, name) in [headers[1], headers[2]] {
                            initial[row].assert_matches(measure(cx, row, name)?, row);
                        }
                        runner.update(cx, |_, window, _| -> Result<()> {
                            let id = format!("workspace-{workspace}-header");
                            let header = window.shot_element_bounds(&id).context("missing workspace header")?;
                            assert_eq!(header.size.height > crate::sidebar::TREE_ROW_PITCH, width < 400.,
                                "stacking in {id} at width {width}");
                            Ok(())
                        })??;
                    }
                    let mut waiting = fuzukue_proto::ChatWaiting::default();
                    waiting.threads.insert("plain".into(), Some(fuzukue_proto::ChatWaitReason::QueuedTurn));
                    runner.update(cx, |view, _, cx| view.on_event(ServerEvent::ChatWaiting { waiting }, cx))?;
                    runner.frame(cx)?;
                    initial[workspace_rows[2].0].assert_matches(measure(cx, workspace_rows[2].0, workspace_rows[2].1)?, workspace_rows[2].0);
                    runner.update(cx, |view, _, cx| view.on_event(ServerEvent::ChatWaiting { waiting: Default::default() }, cx))?;

                    // Every selectable row takes a turn with the selection. The
                    // archive divider and folder shortcuts are navigation controls.
                    for (target, selected) in [
                        ("diary-memos", "diary-memos-row"),
                        ("workspace-git-item", "workspace-git-item-row"),
                        ("workspace-settings-item", "workspace-settings-item-row"),
                        ("tool-library", "tool-library-row"),
                        ("thread-row-title-plain", "thread-row-all-plain"),
                        ("thread-row-title-docs", "thread-row-all-docs"),
                        ("workspace-file-folder", "workspace-folder-row-folder"),
                        ("workspace-file-empty", "workspace-folder-row-empty"),
                        ("material-open-0", "material-tab-0"),
                        ("material-open-1", "material-tab-1"),
                        ("material-open-2", "material-tab-2"),
                        ("thread-row-title-archived", "thread-row-all-archived"),
                    ] {
                        click(cx, target)?;
                        runner.update(cx, |_, window, cx| -> Result<()> {
                            let theme = cx.theme();
                            // Memos are a filtered view of the same Library pane.
                            let selected_rows = if matches!(selected, "diary-memos-row" | "tool-library-row") {
                                &["diary-memos-row", "tool-library-row"][..]
                            } else {
                                std::slice::from_ref(&selected)
                            };
                            for (disclosure, last) in guides {
                                assert_single_spine(window, theme, disclosure, last)?;
                            }
                            for rows in sibling_groups {
                                assert_sidebar_sibling_columns(window, theme, rows, selected_rows)
                                    .with_context(|| format!("workspace {workspace}, selected {selected}"))?;
                            }
                            Ok(())
                        })??;
                        for (row, name) in rows.clone().flatten().copied() {
                            initial[row].assert_matches(measure(cx, row, name)?, row);
                        }
                    }

                    click(cx, "thread-row-title-docs")?;
                    click(cx, "thread-documents-toggle-docs")?;
                    click(cx, "workspace-expand-folder")?;
                    click(cx, "archived-threads-toggle")?;
                    runner.update(cx, |_, window, cx| {
                        assert_sidebar_sibling_columns(window, cx.theme(), &workspace_rows, &["thread-row-all-docs"])
                    })??;
                    for &(row, name) in &workspace_rows {
                        initial[row].assert_matches(measure(cx, row, name)?, row);
                    }
                    click(cx, "thread-documents-toggle-docs")?;
                    click(cx, "workspace-expand-folder")?;
                    click(cx, "archived-threads-toggle")?;

                    runner.update(cx, |view, _, cx| {
                        view.sidebar.memo_hits = vec![LibraryHit {
                            title: "Notes from the review of the manuscript, references, and the changes to the next draft".into(),
                            location: LibraryLocation::Memo { card: "fixture-memo".into(), path: "memos/fixture/card.md".into() },
                            deck: Some("memos".into()),
                            snippet: String::new(),
                            highlights: vec![],
                            score: 0.,
                            updated: 0,
                        }];
                        cx.notify();
                    })?;
                    runner.frame(cx)?;
                    let (row, name) = diary_children[0];
                    let memo = measure(cx, row, name)?;
                    click(cx, "diary-memos")?;
                    memo.assert_matches(measure(cx, row, name)?, row);
                    runner.update(cx, |view, _, cx| {
                        view.protocol = fuzukue_proto::DIARY_PROTOCOL - 1;
                        cx.notify();
                    })?;
                    runner.frame(cx)?;
                    runner.hover_element(cx, "memo-row-0")?;
                    runner.frame(cx)?;
                    click(cx, "sidebar-memo-details-0")?;
                    assert!(runner.update(cx, |view, _, _| {
                        view.source.active_path() == Some("memos/fixture/card.md")
                    })?);
                    runner.update(cx, |view, _, cx| {
                        view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                        view.sidebar.memo_hits.clear();
                        cx.notify();
                    })?;

                    // Render the same rows from the saved workspace state.
                    runner.update(cx, |view, window, cx| {
                        view.workspace_selected(other.into(), false, window, cx);
                        view.remember_workspace_expansion(other.into(), false);
                        view.remember_workspace_expansion(workspace.into(), true);
                    })?;
                    runner.frame(cx)?;
                    for (row, name) in [headers[1], headers[2]] {
                        initial[row].assert_matches(measure(cx, row, name)?, row);
                    }
                    let archive = format!("archived-threads-toggle-{workspace}");
                    let mut saved_rows = workspace_rows;
                    saved_rows[7].0 = &archive;
                    for ((row, name), (initial_row, _)) in saved_rows.into_iter().zip(workspace_rows) {
                        initial[initial_row].assert_matches(measure(cx, row, name)?, row);
                    }
                    for (row, name) in folder_children.into_iter().chain(thread_children).chain(archive_children) {
                        initial[row].assert_matches(measure(cx, row, name)?, row);
                    }
                    runner.update(cx, |_, window, cx| {
                        let archive_arrow = format!("archived-threads-arrow-{workspace}");
                        assert_single_spine(window, cx.theme(), &archive_arrow, "thread-row-all-archived")?;
                        for rows in [saved_rows.as_slice(), &folder_children, &thread_children, &archive_children] {
                            assert_sidebar_sibling_columns(window, cx.theme(), rows, &[])
                                .with_context(|| format!("inactive workspace {workspace}"))?;
                        }
                        Ok::<_, anyhow::Error>(())
                    })??;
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
fn server_sidebar_rows_replace_legacy_marks_and_follow_updates() {
    use fuzukue_proto::{ClientMsg, SidebarRow, SidebarRows, PROTOCOL_VERSION, SIDEBAR_ATTENTION_PROTOCOL};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        cx.spawn(async move |cx| {
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let runner = cx.update(open_sidebar_preferences_fixture)?;
                let (out, messages) = std::sync::mpsc::channel();
                let material = serde_json::to_string(&crate::materials::Material::File { path: "overview.md".into() })?;
                let fixture_rows = |closed: bool| ServerEvent::SidebarRows { revision: 0,
                    default_workspace: "alpha".into(),
                    workspaces: [("alpha".into(), SidebarRows {
                        threads: closed.then(|| "idle".into()).into_iter().collect(),
                        memos: closed.then(|| "memo.md".into()).into_iter().collect(),
                        materials: [(material.clone(), closed)].into(),
                    })].into(),
                };
                runner.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    view.out = out.into();
                    seed_workspace_sidebar(view, window, cx);
                    view.protocol = SIDEBAR_ATTENTION_PROTOCOL;
                })?;
                runner.frame(cx)?;
                let legacy_file = crate::materials::Material::File { path: "old.md".into() };
                runner.update(cx, |view, window, cx| {
                    view.close_thread_row(None, "idle", cx);
                    view.close_memo_row("memo.md");
                    view.remember_source_material("old.md", false, cx);
                    view.close_material(legacy_file.clone(), window, cx);
                    view.flush_materials(cx);
                    view.protocol = PROTOCOL_VERSION;
                    sidebar_fixture_event(view, fixture_rows(true), window, cx);
                    view.subscribe_workspace_sidebars();
                })?;
                let import = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ImportSidebarRows { id, rows } if id == "alpha" => Some(rows),
                    _ => None,
                }).context("legacy marks were not sent")?;
                assert!(import.iter().any(|entry| entry.row == SidebarRow::Thread("idle".into()) && entry.closed_at.is_some()));
                assert!(import.iter().any(|entry| entry.row == SidebarRow::Memo("memo.md".into())));
                let legacy_key = serde_json::to_string(&legacy_file)?;
                assert!(import.iter().any(|entry| entry.row == SidebarRow::Material(legacy_key.clone())));

                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::SidebarRowsImported { id: "alpha".into() }, window, cx);
                    sidebar_fixture_event(view, ServerEvent::WorkspaceSidebarAttention {
                        id: "alpha".into(),
                        pending: [("idle".into(), [("question:new".into(), i64::MAX)].into())].into(),
                    }, window, cx);
                })?;
                let state = crate::settings_file::read(&temp.path().join("settings.state.toml"))?;
                assert!(state.get("sidebar").and_then(|sidebar| sidebar.get("imported_rows")).is_some(), "{state:?}");
                runner.frame(cx)?;
                runner.update(cx, |view, window, _| {
                    assert!(view.thread_row_closed(None, "idle") && view.memo_row_closed("memo.md"));
                    assert!(window.shot_element_bounds("thread-row-all-idle").is_none());
                    assert!(window.shot_element_bounds("material-tab-0").is_none());
                })?;

                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, fixture_rows(false), window, cx);
                })?;
                runner.frame(cx)?;
                runner.update(cx, |view, window, _| {
                    assert!(!view.thread_row_closed(None, "idle") && !view.memo_row_closed("memo.md"));
                    assert!(window.shot_element_bounds("thread-row-all-idle").is_some());
                    assert!(window.shot_element_bounds("thread-busy-idle").is_some());
                    assert!(window.shot_element_bounds("material-tab-0").is_some());
                })?;
                runner.update(cx, |view, window, cx| {
                    view.sidebar = Default::default();
                    sidebar_fixture_event(view, fixture_rows(false), window, cx);
                    view.subscribe_workspace_sidebars();
                    view.close_thread_row(None, "idle", cx);
                    view.close_material(crate::materials::Material::File { path: "overview.md".into() }, window, cx);
                })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("material-tab-0").is_some())?);
                let sent: Vec<_> = messages.try_iter().collect();
                assert!(!sent.iter().any(|msg| matches!(msg, ClientMsg::ImportSidebarRows { .. })), "{sent:?}");
                assert!(sent.iter().any(|msg| matches!(msg, ClientMsg::SetSidebarRows { id, rows, closed: true }
                    if id == "alpha" && rows == &[SidebarRow::Thread("idle".into())])));
                assert!(sent.iter().any(|msg| matches!(msg, ClientMsg::SetSidebarRows { id, rows, closed: true }
                    if id == "alpha" && rows == &[SidebarRow::Material(material.clone())])));
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn thread_edits_render_before_a_150_ms_reply_and_reconcile() {
    use crate::conn::ConnEvent;
    use fuzukue_proto::{ClientMsg, SidebarRows, ThreadEdit};
    use std::time::Instant;

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1480., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
            };
            let outcome: Result<()> = async {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                let rows = |revision, closed| ServerEvent::SidebarRows {
                    default_workspace: "alpha".into(),
                    revision,
                    workspaces: [("alpha".into(), SidebarRows {
                        threads: if closed { ["idle".into()].into() } else { Default::default() },
                        ..Default::default()
                    })].into(),
                };
                let operation = |edit: ThreadEdit| -> Result<u64> {
                    for message in messages.try_iter() {
                        if let ClientMsg::EditThread { operation, id, workspace, desired, .. } = message {
                            assert_eq!(id, "idle");
                            assert_eq!(workspace, "alpha");
                            assert_eq!(desired, edit);
                            return Ok(operation);
                        }
                    }
                    anyhow::bail!("No request for {edit:?}")
                };
                let draw_has = |cx: &mut AsyncApp, id: &str| {
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id).is_some())
                };
                runner.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    view.out = out.into();
                    seed_workspace_sidebar(view, window, cx);
                    view.protocol = fuzukue_proto::ISSUE_RESPOND_STATUS_PROTOCOL;
                    sidebar_fixture_event(view, rows(0, false), window, cx);
                })?;
                runner.frame(cx)?;
                assert!(draw_has(cx, "thread-row-all-idle")?);
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;

                let old_start = Instant::now();
                runner.click(cx, ClickTarget::Element { id: "thread-close-button-idle".into() })?;
                runner.frame(cx)?;
                assert!(draw_has(cx, "thread-row-all-idle")?);
                assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::SetSidebarRows { closed: true, .. })));
                let remaining = Duration::from_millis(150).saturating_sub(old_start.elapsed());
                cx.background_executor().timer(remaining).await;
                runner.update(cx, |view, window, cx| sidebar_fixture_event(view, rows(0, true), window, cx))?;
                runner.frame(cx)?;
                assert!(!draw_has(cx, "thread-row-all-idle")?);
                let old_reaction = old_start.elapsed();

                runner.update(cx, |view, window, cx| {
                    view.protocol = fuzukue_proto::THREAD_EDIT_PROTOCOL;
                    view.on_conn(ConnEvent::ThreadEditConnection(Some("one".into())), window, cx);
                    sidebar_fixture_event(view, rows(10, false), window, cx);
                })?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                let start = Instant::now();
                runner.click(cx, ClickTarget::Element { id: "thread-close-button-idle".into() })?;
                runner.frame(cx)?;
                assert!(!draw_has(cx, "thread-row-all-idle")?);
                let reaction = start.elapsed();
                assert!(!draw_has(cx, "sidebar-thread-edit-pending")?);
                let close = operation(ThreadEdit::Closed(true))?;

                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, rows(10, false), window, cx);
                    assert!(view.thread_row_closed(None, "idle"));
                    view.select_sidebar_thread("idle".into(), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                })?;
                assert!(!messages.try_iter().any(|message| matches!(message, ClientMsg::EditThread { .. })));
                pause(cx, 150).await;
                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, rows(11, true), window, cx);
                    sidebar_fixture_event(view, rows(10, false), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: close, result: Ok(11) }, window, cx);
                })?;
                let reopen = operation(ThreadEdit::Closed(false))?;

                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: reopen, result: Ok(12) }, window, cx);
                    sidebar_fixture_event(view, rows(11, true), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                    sidebar_fixture_event(view, rows(12, false), window, cx);
                    sidebar_fixture_event(view, rows(11, true), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                    view.close_thread_row(None, "idle", cx);
                })?;
                let close = operation(ThreadEdit::Closed(true))?;
                pause(cx, 360).await;
                runner.frame(cx)?;
                assert!(draw_has(cx, "sidebar-thread-edit-pending")?);
                runner.update(cx, |view, window, cx| {
                    view.on_conn(ConnEvent::Disconnected("fixture".into()), window, cx);
                    assert!(view.thread_row_closed(None, "idle"));
                    view.on_conn(ConnEvent::ThreadEditConnection(Some("two".into())), window, cx);
                    sidebar_fixture_event(view, rows(1, true), window, cx);
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: close, result: Err("late".into()) }, window, cx);
                    assert!(view.thread_row_closed(None, "idle"));
                    assert!(view.thread_edits.slow().is_none());
                })?;
                runner.frame(cx)?;
                assert!(!draw_has(cx, "thread-edit-retry")?);
                assert!(!messages.try_iter().any(|message| matches!(message, ClientMsg::EditThread { .. })));

                runner.update(cx, |view, window, cx| {
                    view.select_sidebar_thread("idle".into(), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                })?;
                let rejected = operation(ThreadEdit::Closed(false))?;
                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult {
                        operation: rejected, result: Err("Fixture reopen rejected".into()),
                    }, window, cx);
                    assert!(view.thread_row_closed(None, "idle"));
                    assert!(!view.thread_row_closed(None, "active-running"));
                })?;
                runner.frame(cx)?;
                assert!(draw_has(cx, "thread-edit-retry")?);

                runner.update(cx, |view, window, cx| {
                    view.select_sidebar_thread("idle".into(), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                })?;
                operation(ThreadEdit::Closed(false))?;
                runner.update(cx, |view, window, cx| {
                    view.on_conn(ConnEvent::Disconnected("fixture".into()), window, cx);
                    assert!(!view.thread_row_closed(None, "idle"));
                    view.on_conn(ConnEvent::ThreadEditConnection(Some("three".into())), window, cx);
                    sidebar_fixture_event(view, rows(1, true), window, cx);
                    assert!(view.thread_row_closed(None, "idle"));
                })?;
                assert!(!messages.try_iter().any(|message| matches!(message, ClientMsg::EditThread { .. })));
                eprintln!("150 ms simulated RTT, close click to rendered row removal: legacy={} us optimistic={} us",
                    old_reaction.as_micros(), reaction.as_micros());
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn thread_edit_rejection_preserves_other_fields_and_the_exact_rename_input() {
    use crate::conn::ConnEvent;
    use fuzukue_proto::{ClientMsg, ThreadEdit};

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1480., 900.).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner {
                handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new(),
            };
            let outcome: Result<()> = (|| {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                let raw = "  My   exact title  ";
                runner.update(cx, |view, window, cx| {
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    view.out = out.into();
                    seed_workspace_sidebar(view, window, cx);
                    view.on_conn(ConnEvent::ThreadEditConnection(Some("one".into())), window, cx);
                    sidebar_fixture_event(view, ServerEvent::Threads { threads: view.threads.clone(), revision: 10 }, window, cx);
                    view.edit_thread(None, "idle", ThreadEdit::Title(raw.into()), cx);
                    view.edit_thread(None, "active-running", ThreadEdit::Pinned(true), cx);
                    view.edit_thread(None, "idle", ThreadEdit::Archived(true), cx);
                    let idle = view.threads.iter().find(|thread| thread.id == "idle").unwrap();
                    let visible = view.thread_edits.visible_thread(Some("alpha"), idle);
                    assert_eq!(visible.title, "My exact title");
                    assert!(visible.archived);
                    assert!(!idle.archived);
                })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-row-all-idle").is_none())?);
                let edits: Vec<_> = messages.try_iter().filter_map(|message| match message {
                    ClientMsg::EditThread { operation, desired, .. } => Some((operation, desired)),
                    _ => None,
                }).collect();
                let [(rename, ThreadEdit::Title(_)), (pin, ThreadEdit::Pinned(true)), (archive, ThreadEdit::Archived(true))] =
                    edits.as_slice() else { anyhow::bail!("Unexpected operations: {edits:?}") };

                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult {
                        operation: *archive, result: Err("An active thread cannot be archived".into()),
                    }, window, cx);
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult {
                        operation: *rename, result: Err("Concurrent rename".into()),
                    }, window, cx);
                    let mut threads = view.threads.clone();
                    threads.iter_mut().find(|thread| thread.id == "idle").unwrap().title = "Other client's title".into();
                    threads.iter_mut().find(|thread| thread.id == "active-running").unwrap().pinned = true;
                    sidebar_fixture_event(view, ServerEvent::Threads { revision: 11, threads }, window, cx);
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: *pin, result: Ok(11) }, window, cx);
                    assert_eq!(view.thread_edits.draft("alpha", "idle"), Some(raw));
                    let idle = view.threads.iter().find(|thread| thread.id == "idle").unwrap();
                    let visible = view.thread_edits.visible_thread(Some("alpha"), idle);
                    assert_eq!(visible.title, "Other client's title");
                    assert!(!visible.archived);
                    assert!(view.threads.iter().any(|thread| thread.id == "active-running" && thread.pinned));
                })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-row-all-idle").is_some())?);
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("thread-edit-retry").is_some())?);

                runner.update(cx, |view, window, cx| {
                    view.select_sidebar_thread("idle".into(), window, cx);
                    view.edit_thread(None, "idle", ThreadEdit::Archived(true), cx);
                    view.edit_thread(None, "idle", ThreadEdit::Archived(false), cx);
                })?;
                let archive = messages.try_iter().find_map(|msg| match msg {
                    ClientMsg::EditThread { operation, desired: ThreadEdit::Archived(true), .. } => Some(operation),
                    _ => None,
                }).context("archive was not sent")?;
                runner.update(cx, |view, window, cx| {
                    let mut threads = view.threads.clone();
                    threads.iter_mut().find(|thread| thread.id == "idle").unwrap().archived = true;
                    sidebar_fixture_event(view, ServerEvent::Threads { threads, revision: 12 }, window, cx);
                    assert_eq!(view.active, "idle");
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: archive, result: Ok(12) }, window, cx);
                })?;
                let unarchive = messages.try_iter().find_map(|msg| match msg {
                    ClientMsg::EditThread { operation, expected: ThreadEdit::Archived(true),
                        desired: ThreadEdit::Archived(false), base_revision: 12, .. } => Some(operation),
                    _ => None,
                }).context("queued unarchive was not sent")?;
                runner.update(cx, |view, window, cx| {
                    sidebar_fixture_event(view, ServerEvent::ThreadEditResult { operation: unarchive, result: Ok(13) }, window, cx);
                    let mut threads = view.threads.clone();
                    threads.iter_mut().find(|thread| thread.id == "idle").unwrap().archived = false;
                    sidebar_fixture_event(view, ServerEvent::Threads { threads, revision: 13 }, window, cx);
                    assert_eq!(view.active, "idle");
                })?;
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
