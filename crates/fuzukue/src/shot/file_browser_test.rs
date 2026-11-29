use super::*;
use fuzukue_proto::{Envelope, FileEntry, FileKind, FilePage, FILE_BROWSER_PROTOCOL};
use gpui_kit::component::Theme;

#[test]
fn file_browser_keeps_folder_labels_visible_at_narrow_widths() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            math::init(cx);
            let (handle, view) = open_workbench_at_size(cx, 1440., 1250.).unwrap();
            let (out, messages) = std::sync::mpsc::channel();
            view.update(cx, |view, _| {
                view.protocol = FILE_BROWSER_PROTOCOL;
                view.out = out.into();
            });
            cx.spawn(async move |cx| {
                let runner = Runner {
                    handle,
                    view,
                    target: None,
                    output: PathBuf::new(),
                    read_only: false,
                    seen: HashMap::new(),
                };
                let outcome = (|| -> Result<()> {
                    runner.key(cx, "Ctrl+O")?;
                    let mut paths = vec![String::new()];
                    for name in [
                        "論文",
                        "下書き",
                        "章",
                        "節",
                        "長いフォルダー名の表示を確認する",
                    ] {
                        let dir = paths.last().unwrap();
                        let ClientMsg::ListFiles {
                            request,
                            dir: requested,
                            ..
                        } = messages.try_recv()?
                        else {
                            bail!("expected a file listing request for {dir:?}");
                        };
                        assert_eq!(&requested, dir);
                        let path = if dir.is_empty() {
                            name.into()
                        } else {
                            format!("{dir}/{name}")
                        };
                        let page = FilePage {
                            entries: vec![FileEntry {
                                path: path.clone(),
                                name: name.into(),
                                kind: FileKind::Directory,
                                size: 0,
                                modified_ms: None,
                            }],
                            truncated: false,
                        };
                        runner.update(cx, |view, window, cx| {
                            view.on_conn(
                                conn::ConnEvent::Event(Envelope {
                                    seq: 0,
                                    workspace: None,
                                    event: ServerEvent::FileList {
                                        request,
                                        result: Ok(page),
                                    },
                                }),
                                window,
                                cx,
                            );
                        })?;
                        runner.frame(cx)?;
                        runner.click(
                            cx,
                            ClickTarget::Element {
                                id: format!("file-tree-expand-{path}"),
                            },
                        )?;
                        paths.push(path);
                    }

                    // Keep the saved splitter widths isolated from the user's state.
                    let settings_dir = tempfile::tempdir()?;
                    let settings = settings_dir.path().join("settings.toml");
                    for (width, font_size, stacked, tree_width) in [
                        (600., 16., false, 208.),
                        (280., 16., false, 144.),
                        (280., 24., true, 280.),
                    ] {
                        std::fs::write(
                            settings.with_extension("state.toml"),
                            format!("right_pane_width = {width}"),
                        )?;
                        runner.update(cx, |view, _, cx| {
                            view.pane_resize =
                                crate::pane_resize::PaneResize::load(Some(settings.clone()), cx);
                            Theme::update(cx, |theme| theme.font_size = px(font_size));
                            cx.notify();
                        })?;
                        runner.frame(cx)?;
                        runner.assert_file_tree_labels(cx, &paths)?;
                        runner.update(cx, |_, window, _| {
                            assert_eq!(window.rem_size(), px(font_size));
                            let tree = window.shot_element_bounds("file-browser-tree").unwrap();
                            let list = window.shot_element_bounds("file-browser-list").unwrap();
                            assert!((tree.size.width - px(tree_width)).abs() <= px(1.));
                            if stacked {
                                assert!(list.top() >= tree.bottom());
                                assert!((list.size.width - tree.size.width).abs() <= px(1.));
                            } else {
                                assert!((list.left() - tree.right()).abs() <= px(1.));
                            }
                            assert!(window.shot_element_bounds("file-row-論文").is_some());
                        })?;
                    }
                    Ok(())
                })();
                result.send(outcome).unwrap();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    completed.recv().unwrap().unwrap();
}

#[test]
fn sidebar_flyouts_switch_on_hover_and_accept_taps() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1100., 800.).unwrap();
        let (out, messages) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.protocol = fuzukue_proto::PROTOCOL_VERSION;
            view.out = out.into();
            let thread = serde_json::from_value(serde_json::json!({
                "id": "flyout-thread", "title": "Materials", "updated": 1, "artifacts": ["notes.tex"]
            })).unwrap();
            view.on_event(ServerEvent::Threads { threads: vec![thread] }, cx);
        });
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                let bounds = |cx: &mut AsyncApp, id: &str| {
                    runner.frame(cx)?;
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id))
                };
                let tap = |cx: &mut AsyncApp, id: &str| -> Result<()> {
                    let position = bounds(cx, id)?.context("tap target is missing")?.center();
                    cx.update_window(runner.handle, |_, window, cx| {
                        // Deliver a press and release without a preceding hover event.
                        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                            position, click_count: 1, ..Default::default()
                        }), cx);
                        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                            position, click_count: 1, ..Default::default()
                        }), cx);
                    })?;
                    Ok(())
                };
                let list = |cx: &mut AsyncApp, expected: &str, items: &[(&str, FileKind)]| -> Result<()> {
                    let request = messages.try_iter().find_map(|message| match message {
                        ClientMsg::ListFiles { request, dir, .. } if dir == expected => Some(request),
                        _ => None,
                    }).with_context(|| format!("no listing requested for {expected:?}"))?;
                    let entries = items.iter().map(|(path, kind)| FileEntry {
                        path: (*path).into(), name: path.rsplit('/').next().unwrap().into(),
                        kind: *kind, size: 0, modified_ms: None,
                    }).collect();
                    runner.update(cx, |view, _, cx| {
                        view.on_file_list(request, Ok(FilePage { entries, truncated: false }));
                        cx.notify();
                    })?;
                    runner.frame(cx)
                };
                let hover = |cx: &mut AsyncApp, id: &str| {
                    runner.frame(cx)?;
                    runner.hover_element(cx, id)
                };
                let wait = std::time::Duration::from_millis(260);

                runner.frame(cx)?;
                runner.click(cx, ClickTarget::Element { id: "workspace-folder".into() })?;
                list(cx, "", &[("A", FileKind::Directory), ("B", FileKind::Directory), ("C", FileKind::Directory)])?;
                let anchor = bounds(cx, "workspace-folder")?.unwrap();
                let root = bounds(cx, "workspace-files-panel")?.unwrap();
                assert_eq!(root.left(), anchor.right());

                hover(cx, "workspace-flyout-A")?;
                list(cx, "A", &[("A/first.tex", FileKind::File), ("A/second.tex", FileKind::File)])?;
                let child = bounds(cx, "workspace-files-panel-1")?.unwrap();
                assert_eq!(child.left(), root.right());
                hover(cx, "workspace-flyout-B")?;
                assert!(bounds(cx, "workspace-flyout-A/first.tex")?.is_some());
                hover(cx, "workspace-flyout-A/second.tex")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-flyout-A/first.tex")?.is_some(), "crossing into the child canceled the switch");

                hover(cx, "workspace-flyout-B")?;
                cx.background_executor().timer(wait).await;
                list(cx, "B", &[("B/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-B/chapter.tex")?.is_some());

                tap(cx, "workspace-flyout-expand-C")?;
                list(cx, "C", &[("C/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-C/chapter.tex")?.is_some());
                runner.key(cx, "Escape")?;
                assert!(bounds(cx, "workspace-files-panel")?.is_none());

                runner.hover_element(cx, "thread-row-title-flyout-thread")?;
                runner.frame(cx)?;
                runner.click(cx, ClickTarget::Element { id: "thread-materials-flyout-thread".into() })?;
                let anchor = bounds(cx, "thread-materials-flyout-thread")?.unwrap();
                let panel = bounds(cx, "thread-materials-flyout")?.unwrap();
                assert_eq!(panel.left(), anchor.right());
                hover(cx, "thread-material-choice-0")?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_some());
                tap(cx, "thread-material-choice-0")?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_none());
                assert_eq!(runner.update(cx, |view, _, _| view.active.clone())?, "flyout-thread");
                Ok(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
