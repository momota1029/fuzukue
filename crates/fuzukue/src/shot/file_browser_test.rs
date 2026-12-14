use super::*;
use fuzukue_proto::{FileEntry, FileKind, FilePage, FILE_BROWSER_PROTOCOL};

#[test]
fn folder_screen_lists_filters_and_searches_at_desktop_and_narrow_widths() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        cx.spawn(async move |cx| {
            let outcome = async {
                for width in [1480., 660.] {
                    let (handle, view) = cx.update(|cx| open_workbench_at_size(cx, width, 850.))?;
                    let (out, messages) = std::sync::mpsc::channel();
                    let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
                    runner.update(cx, |view, _, _| {
                        view.protocol = FILE_BROWSER_PROTOCOL;
                        view.out = out.into();
                    })?;
                    runner.key(cx, "Ctrl+O")?;
                    let request = messages.try_iter().find_map(|msg| match msg {
                        ClientMsg::ListFiles { request, dir, hidden: false } if dir.is_empty() => Some(request),
                        _ => None,
                    }).context("root was not requested")?;
                    let entry = |path: &str, kind| FileEntry {
                        path: path.into(), name: path.rsplit('/').next().unwrap().into(),
                        kind, size: 0, modified_ms: None, document: None,
                    };
                    runner.update(cx, |view, window, cx| {
                        view.on_file_list(request, Ok(FilePage {
                            entries: vec![entry("notes", FileKind::Directory), entry("readme.md", FileKind::File)],
                            truncated: false,
                        }), window, cx);
                        cx.notify();
                    })?;
                    runner.frame(cx)?;
                    let visible = |cx: &mut AsyncApp, id: &str| {
                        runner.update(cx, |_, window, _| window.shot_element_bounds(id).is_some())
                    };
                    assert!(visible(cx, "workspace-folder-breadcrumb")?);
                    assert!(visible(cx, "workspace-entry-notes")?);
                    assert!(visible(cx, "workspace-entry-readme.md")?);
                    assert!(!visible(cx, "paper-chat-column")?);
                    assert!(!visible(cx, "file-browser-tree")?);
                    runner.type_text(cx, "read")?;
                    runner.frame(cx)?;
                    assert!(visible(cx, "workspace-entry-readme.md")?);
                    assert!(!visible(cx, "workspace-entry-notes")?);
                    runner.click(cx, ClickTarget::Element { id: "file-search-all".into() })?;
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    let request = messages.try_iter().find_map(|msg| match msg {
                        ClientMsg::FindFiles { request, query, hidden: false, .. } if query == "read" => Some(request),
                        _ => None,
                    }).context("workspace search was not requested")?;
                    runner.update(cx, |view, _, cx| {
                        view.on_file_matches(request, Ok(FilePage {
                            entries: vec![entry("writing/topic/readme.tex", FileKind::File)], truncated: false,
                        }));
                        cx.notify();
                    })?;
                    runner.frame(cx)?;
                    let path = "writing/topic/readme.tex";
                    runner.click(cx, ClickTarget::Element { id: format!("workspace-entry-{path}") })?;
                    let request = messages.try_iter().find_map(|message| match message {
                        ClientMsg::ResolveFile { request, path: target, lookup_deck: false } if target == path => Some(request),
                        _ => None,
                    }).context("the search result did not resolve the TeX file")?;
                    runner.update(cx, |view, window, cx| {
                        view.on_file_resolved(request, Ok(fuzukue_proto::ResolvedFile {
                            absolute: None, deck: None,
                        }), window, cx);
                        assert!(view.tex_screen());
                        assert_eq!(view.source.active_path(), Some(path));
                        view.return_to_sidebar_conversation(cx);
                    })?;
                    runner.key(cx, "Ctrl+O")?;
                    runner.frame(cx)?;
                    runner.click(cx, ClickTarget::Element { id: "file-browser-hidden".into() })?;
                    assert!(messages.try_iter().any(|msg| matches!(msg, ClientMsg::ListFiles { hidden: true, .. })));
                    runner.click(cx, ClickTarget::Element { id: "close-pane".into() })?;
                    runner.frame(cx)?;
                    assert!(visible(cx, "paper-chat-column")?);
                }
                Ok::<_, anyhow::Error>(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn sidebar_flyouts_stay_open_under_pointer_movement_and_accept_taps() {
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
            let current = serde_json::from_value(serde_json::json!({
                "id": "current-thread", "title": "Current conversation", "updated": 2
            })).unwrap();
            view.on_event(ServerEvent::Threads { revision: 0, threads: vec![current, thread] }, cx);
            view.select_thread("current-thread".into(), cx);
        });
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                let bounds = |cx: &mut AsyncApp, id: &str| {
                    runner.frame(cx)?;
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id))
                };
                let tap = |cx: &mut AsyncApp, id: &str| {
                    runner.frame(cx)?;
                    runner.tap_element(cx, id)
                };
                let list_request = |expected: &str| {
                    messages.try_iter().find_map(|message| match message {
                        ClientMsg::ListFiles { request, dir, .. } | ClientMsg::ListWorkspaceFiles { request, dir, .. }
                            if dir == expected => Some(request),
                        _ => None,
                    }).with_context(|| format!("no listing requested for {expected:?}"))
                };
                let list = |cx: &mut AsyncApp, expected: &str, items: &[(&str, FileKind)]| -> Result<()> {
                    let request = list_request(expected)?;
                    let entries = items.iter().map(|(path, kind)| FileEntry {
                        path: (*path).into(), name: path.rsplit('/').next().unwrap().into(),
                        kind: *kind, size: 0, modified_ms: None, document: None,
                    }).collect();
                    runner.update(cx, |view, window, cx| {
                        view.on_file_list(request, Ok(FilePage { entries, truncated: false }), window, cx);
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
                let extra: Vec<_> = (0..30).map(|i| format!("folder-{i:02}")).collect();
                let mut root_entries = vec![
                    ("A", FileKind::Directory), ("B", FileKind::Directory),
                    ("C", FileKind::Directory), ("root.txt", FileKind::File),
                ];
                root_entries.extend(extra.iter().map(|name| (name.as_str(), FileKind::Directory)));
                list(cx, "", &root_entries)?;
                let anchor = bounds(cx, "workspace-folder")?.unwrap();
                let root = bounds(cx, "workspace-files-panel")?.unwrap();
                assert_eq!(root.left(), anchor.right());
                assert_eq!(root.top(), px(0.));
                assert!(bounds(cx, "workspace-files-up")?.is_none());
                assert_eq!(bounds(cx, "workspace-destination-more-workspace-git")?.unwrap().top(), root.top() + px(1.));
                for id in ["tool-library", "tool-overview", "tool-branch-review", "tool-trash"] {
                    assert!(bounds(cx, &format!("workspace-destination-{id}"))?.is_none());
                }

                hover(cx, "workspace-flyout-A")?;
                list(cx, "A", &[("A/first.tex", FileKind::File), ("A/second.tex", FileKind::File)])?;
                let child = bounds(cx, "workspace-files-panel-1")?.unwrap();
                assert_eq!(child.left(), root.right());
                hover(cx, "workspace-flyout-B")?;
                hover(cx, "workspace-flyout-A/second.tex")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-flyout-A/second.tex")?.is_some());
                hover(cx, "workspace-flyout-root.txt")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-files-panel-1")?.is_none());
                hover(cx, "workspace-flyout-A")?;
                assert!(bounds(cx, "workspace-flyout-A/first.tex")?.is_some());
                hover(cx, "workspace-flyout-B")?;
                cx.background_executor().timer(wait).await;
                list(cx, "B", &[("B/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-A/first.tex")?.is_none());
                assert!(bounds(cx, "workspace-flyout-B/chapter.tex")?.is_some());
                hover(cx, "workspace-flyout-A")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-flyout-A/first.tex")?.is_some());
                hover(cx, "workspace-flyout-B")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-flyout-B/chapter.tex")?.is_some());

                tap(cx, "workspace-files-more")?;
                hover(cx, "workspace-flyout-folder-24")?;
                cx.background_executor().timer(wait).await;
                list(cx, "folder-24", &[("folder-24/nested", FileKind::Directory)])?;
                hover(cx, "workspace-flyout-folder-24/nested")?;
                list(cx, "folder-24/nested", &[("folder-24/nested/file", FileKind::File)])?;
                assert!(bounds(cx, "workspace-files-panel-2")?.is_some());
                hover(cx, "workspace-flyout-folder-25")?;
                cx.background_executor().timer(wait).await;
                list(cx, "folder-25", &[("folder-25/file", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-folder-24/nested")?.is_none());
                assert!(bounds(cx, "workspace-files-panel-2")?.is_none());
                tap(cx, "workspace-files-up")?;
                hover(cx, "workspace-destination-tool-inbox")?;
                cx.background_executor().timer(wait).await;
                assert!(bounds(cx, "workspace-files-panel-1")?.is_none());

                tap(cx, "workspace-flyout-expand-C")?;
                list(cx, "C", &[("C/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-C/chapter.tex")?.is_some());
                tap(cx, "workspace-flyout-C")?;
                assert!(bounds(cx, "workspace-files-panel")?.is_none());
                assert!(bounds(cx, "workspace-folder-breadcrumb")?.is_some());
                assert!(bounds(cx, "workspace-file-C")?.is_some());
                assert!(bounds(cx, "workspace-entry-C/chapter.tex")?.is_some());
                let folder_arrow = bounds(cx, "workspace-expand-C")?.unwrap();
                tap(cx, "workspace-expand-C")?;
                let child = bounds(cx, "workspace-child-C/chapter.tex")?.unwrap();
                assert_eq!(child.left(), folder_arrow.left() + crate::sidebar::TREE_CHILD_INDENT);
                let name_offset = crate::sidebar::SIDEBAR_ROW_INSET + px(16.) + crate::sidebar::SIDEBAR_ICON_GAP;
                assert_eq!(bounds(cx, "workspace-folder-name-C")?.unwrap().left(), folder_arrow.left() + name_offset);
                assert_eq!(bounds(cx, "workspace-child-glyph-C/chapter.tex")?.unwrap().left(), child.left() + crate::sidebar::SIDEBAR_ROW_INSET);
                assert_eq!(bounds(cx, "workspace-child-name-C/chapter.tex")?.unwrap().left(), child.left() + name_offset);
                assert!(child.size.height >= crate::sidebar::TREE_ROW_HEIGHT);
                runner.key(cx, "Escape")?;
                runner.update(cx, |view, _, cx| {
                    view.right = RightPane::None;
                    cx.notify();
                })?;
                hover(cx, "workspace-folder-row-C")?;
                tap(cx, "workspace-folder-menu-C")?;
                assert!(runner.update(cx, |view, _, _| view.right == RightPane::WorkspaceFolder)?);

                runner.update(cx, |view, _, _| view.protocol = fuzukue_proto::CREATE_FILE_PROTOCOL - 1)?;
                tap(cx, "workspace-folder")?;
                list(cx, "", &[("A", FileKind::Directory), ("file.txt", FileKind::File)])?;
                tap(cx, "workspace-new-file")?;
                assert!(bounds(cx, "workspace-create-here-0")?.is_none());
                assert!(bounds(cx, "workspace-open-folder")?.is_some());
                tap(cx, "workspace-open-folder")?;
                assert!(bounds(cx, "workspace-open-here-0")?.is_none());
                tap(cx, "workspace-root")?;
                list(cx, "", &[("A", FileKind::Directory), ("file.txt", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-A")?.is_some());
                assert!(bounds(cx, "workspace-flyout-file.txt")?.is_none());
                assert!(bounds(cx, "workspace-destination-tool-inbox")?.is_none());
                assert!(bounds(cx, "workspace-open-here-1")?.is_some());
                tap(cx, "workspace-flyout-A")?;
                list(cx, "A", &[])?;
                assert!(bounds(cx, "workspace-open-here-2")?.is_some());
                runner.key(cx, "Left")?;
                assert!(bounds(cx, "workspace-open-here-2")?.is_none());
                runner.key(cx, "Escape")?;
                runner.update(cx, |view, _, _| view.protocol = fuzukue_proto::PROTOCOL_VERSION)?;
                tap(cx, "workspace-folder")?;
                tap(cx, "workspace-new-file")?;
                assert!(bounds(cx, "workspace-create-here-0")?.is_none());
                assert!(bounds(cx, "workspace-root")?.is_some());
                assert!(bounds(cx, "workspace-root-C")?.is_some());
                runner.key(cx, "Down")?;
                runner.key(cx, "Right")?;
                list(cx, "C", &[("C/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-create-here-1")?.is_some());
                assert!(bounds(cx, "workspace-flyout-C/chapter.tex")?.is_none());
                runner.key(cx, "Enter")?;
                assert!(bounds(cx, "workspace-files-panel")?.is_none());
                assert!(bounds(cx, "document-name")?.is_some());
                tap(cx, "document-cancel")?;

                runner.hover_element(cx, "thread-row-title-flyout-thread")?;
                runner.frame(cx)?;
                runner.click(cx, ClickTarget::Element { id: "thread-materials-flyout-thread".into() })?;
                let anchor = bounds(cx, "thread-materials-flyout-thread")?.unwrap();
                let panel = bounds(cx, "thread-materials-flyout")?.unwrap();
                assert_eq!(panel.left(), anchor.right());
                list(cx, "", &[("research", FileKind::Directory), ("papers", FileKind::Directory)])?;
                assert!(bounds(cx, "thread-new-document")?.is_some());
                assert!(bounds(cx, "thread-open-document")?.is_none());
                assert_ne!(runner.update(cx, |view, _, _| view.active.clone())?, "flyout-thread");
                hover(cx, "workspace-flyout-research")?;
                list(cx, "research", &[("research/topic", FileKind::Directory)])?;
                hover(cx, "workspace-flyout-papers")?;
                cx.background_executor().timer(wait).await;
                list(cx, "papers", &[("papers/notes.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-research/topic")?.is_none());
                tap(cx, "workspace-flyout-papers/notes.tex")?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ResolveFile { request, path, .. } if path == "papers/notes.tex" => Some(request),
                    _ => None,
                }).context("missing file resolution")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_resolved(request, Ok(fuzukue_proto::ResolvedFile { absolute: None, deck: None }), window, cx);
                })?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_none());
                assert_eq!(runner.update(cx, |view, _, _| view.active.clone())?, "flyout-thread");

                let open_materials = |cx: &mut AsyncApp| {
                    hover(cx, "thread-row-title-flyout-thread")?;
                    runner.frame(cx)?;
                    runner.click(cx, ClickTarget::Element { id: "thread-materials-flyout-thread".into() })
                };
                open_materials(cx)?;
                assert!(bounds(cx, "thread-new-document")?.is_none());
                assert!(bounds(cx, "document-name")?.is_none());
                list(cx, "", &[])?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_none());
                assert!(bounds(cx, "document-name")?.is_some());
                tap(cx, "document-cancel")?;

                open_materials(cx)?;
                let request = list_request("")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_list(request, Err("Listing unavailable".into()), window, cx);
                    cx.notify();
                })?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_some());
                assert!(bounds(cx, "thread-new-document")?.is_some());
                assert!(bounds(cx, "document-name")?.is_none());
                runner.key(cx, "Escape")?;

                open_materials(cx)?;
                runner.key(cx, "Escape")?;
                list(cx, "", &[])?;
                assert!(bounds(cx, "document-name")?.is_none());

                runner.update(cx, |view, _, cx| {
                    view.protocol = fuzukue_proto::NEW_DOCUMENT_PROTOCOL - 1;
                    cx.notify();
                })?;
                open_materials(cx)?;
                list(cx, "", &[])?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_some());
                assert!(bounds(cx, "thread-new-document")?.is_none());
                runner.key(cx, "Escape")?;

                // A single deck remains a directory and keyboard traversal reaches its files.
                open_materials(cx)?;
                let request = list_request("")?;
                runner.update(cx, |view, window, cx| {
                    let entry = FileEntry { path: "solo".into(), name: "solo".into(),
                        kind: FileKind::Directory, size: 0, modified_ms: None, document: Some("Paper".into()) };
                    view.on_file_list(request, Ok(FilePage { entries: vec![entry], truncated: false }), window, cx);
                })?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_some());
                runner.key(cx, "Enter")?;
                let request = list_request("solo")?;
                runner.update(cx, |view, window, cx| {
                    let entries = vec![
                        FileEntry { path: "solo".into(), name: "Paper".into(), kind: FileKind::Directory,
                            size: 0, modified_ms: None, document: Some("Paper".into()) },
                        FileEntry { path: "solo/nested".into(), name: "nested".into(), kind: FileKind::Directory,
                            size: 0, modified_ms: None, document: Some("Nested paper".into()) },
                        FileEntry { path: "solo/main.tex".into(), name: "main.tex".into(), kind: FileKind::File,
                            size: 0, modified_ms: None, document: None },
                    ];
                    view.on_file_list(request, Ok(FilePage { entries, truncated: false }), window, cx);
                })?;
                assert!(bounds(cx, "workspace-flyout-document-solo")?.is_some());
                assert!(bounds(cx, "workspace-flyout-solo/main.tex")?.is_some());
                runner.key(cx, "Down")?;
                runner.key(cx, "Right")?;
                list(cx, "solo/nested", &[("solo/nested/chapter.tex", FileKind::File)])?;
                assert!(bounds(cx, "workspace-flyout-solo/nested/chapter.tex")?.is_some());
                runner.key(cx, "Left")?;
                runner.key(cx, "Down")?;
                runner.key(cx, "Enter")?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ResolveFile { request, path, .. } if path == "solo/main.tex" => Some(request),
                    _ => None,
                }).context("missing nested menu file resolution")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_resolved(request, Ok(fuzukue_proto::ResolvedFile { absolute: None, deck: None }), window, cx);
                })?;
                assert!(runner.update(cx, |view, _, _| view.tex_screen())?);

                open_materials(cx)?;
                list(cx, "", &[("only.tex", FileKind::File)])?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ResolveFile { request, path, .. } if path == "only.tex" => Some(request),
                    _ => None,
                }).context("missing direct file resolution")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_resolved(request, Ok(fuzukue_proto::ResolvedFile { absolute: None, deck: None }), window, cx);
                })?;
                assert!(bounds(cx, "thread-materials-flyout")?.is_none());
                Ok(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}

#[test]
fn sidebar_files_and_conversation_peeks_keep_their_layout_at_both_widths() {
    use crate::materials::Material;

    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        cx.spawn(async move |cx| {
            let outcome = async {
                for width in [1480., 660.] {
                    let (handle, view) = cx.update(|cx| open_workbench_at_size(cx, width, 900.))?;
                    let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
                    runner.update(cx, |view, _, cx| seed_thread_switch(view, cx))?;
                    let bounds = |cx: &mut AsyncApp, id: &str| {
                        runner.update(cx, |_, window, _| window.shot_element_bounds(id))
                    };
                    let click = |cx: &mut AsyncApp, id: &str| -> Result<()> {
                        runner.click(cx, ClickTarget::Element { id: id.into() })?;
                        runner.frame(cx)
                    };
                    for path in ["guide.md", "sample.custom", "diagram.png", "paper.pdf", "paper.tex"] {
                        let item = if path.ends_with(".pdf") { Material::pdf(path) }
                            else if path.ends_with(".tex") { Material::tex(path) }
                            else { Material::File { path: path.into() } };
                        runner.update(cx, |view, _, _| {
                            view.link_tx.unbounded_send(crate::MarkdownLink::File(path.into())).unwrap();
                        })?;
                        if path.ends_with(".tex") {
                            runner.wait_for(cx, "TeX link opens the editor", 1500, |view, _| view.tex_screen()).await?;
                            runner.update(cx, |view, window, cx| {
                                let id = view.source.active_id().unwrap();
                                view.complete_source_load_for_shot(id, "\\documentclass{article}\n", window, cx);
                            })?;
                            runner.frame(cx)?;
                            assert!(bounds(cx, "tex-editor-column")?.is_some());
                            assert!(bounds(cx, "file-peek-open-editor")?.is_none());
                            assert_eq!(bounds(cx, "tex-editor-pdf")?.is_some(), width < 700.);
                            runner.update(cx, |view, window, cx| view.close_material(item, window, cx))?;
                            continue;
                        }
                        runner.wait_for(cx, "file link creates a peek", 1500, |view, _| view.file_peek()).await?;
                        if path == "guide.md" {
                            runner.frame(cx)?;
                            runner.key(cx, "Escape")?;
                            assert!(runner.update(cx, |view, _, _| view.source.active_id().is_none())?);
                            runner.update(cx, |view, _, _| {
                                view.link_tx.unbounded_send(crate::MarkdownLink::File(path.into())).unwrap();
                            })?;
                            runner.wait_for(cx, "reopen a closed peek", 1500, |view, _| view.file_peek()).await?;
                        }
                        runner.update(cx, |view, window, cx| {
                            assert!(!view.has_material_tabs());
                            if path.ends_with(".png") {
                                view.complete_source_image_for_test(cx);
                            } else if !path.ends_with(".pdf") {
                                view.complete_source_load_for_shot(view.source.active_id().unwrap(), "# Preview\n\nText", window, cx);
                            }
                        })?;
                        runner.frame(cx)?;
                        assert!(bounds(cx, "paper-chat-column")?.is_some());
                        assert!(bounds(cx, "file-peek-open-editor")?.is_some());
                        assert!(bounds(cx, "close-source")?.is_none());
                        assert!(bounds(cx, "source-outline-toggle")?.is_none());
                        click(cx, "file-peek-open-editor")?;
                        assert!(runner.update(cx, |view, _, _| view.has_material_tabs())?);
                        assert!(bounds(cx, "paper-chat-column")?.is_none());
                        assert!(bounds(cx, "file-peek-open-editor")?.is_none());

                        runner.update(cx, |view, _, cx| {
                            view.return_to_sidebar_conversation(cx);
                            view.sidebar.mobile_open = width < 820.;
                            cx.notify();
                        })?;
                        runner.frame(cx)?;
                        click(cx, "material-open-0")?;
                        assert!(bounds(cx, "paper-chat-column")?.is_none());

                        if path.ends_with(".pdf") {
                            assert!(runner.update(cx, |view, _, _| view.workspace_pdf_selected())?);
                        } else if path.ends_with(".png") {
                            assert!(bounds(cx, "source-image-viewer")?.is_some());
                            assert!(bounds(cx, "file-header-menu")?.is_some());
                        } else {
                            let editor = bounds(cx, "workspace-editor-column")?.unwrap();
                            let composer = bounds(cx, "workspace-editor-composer")?.unwrap();
                            assert_eq!(editor.bottom(), composer.bottom());
                            assert!(bounds(cx, "source-outline-toggle")?.is_none());
                            assert!(bounds(cx, "source-save")?.is_none());
                            if path == "guide.md" {
                                let preview = bounds(cx, "workspace-markdown-preview")?.unwrap();
                                assert!(preview.left() >= editor.right());
                                click(cx, "chat-input")?;
                                let expanded = bounds(cx, "workspace-editor-chat-expanded")?.unwrap();
                                assert!(expanded.top() < composer.top());
                                click(cx, "source-editor")?;
                                runner.type_text(cx, "Edited")?;
                                click(cx, "close-source")?;
                                assert!(bounds(cx, "source-discard")?.is_some());
                                click(cx, "source-discard")?;
                                assert!(bounds(cx, "paper-chat-column")?.is_some());
                                assert!(!runner.update(cx, |view, _, _| view.has_material_tabs())?);
                            } else {
                                assert!(bounds(cx, "workspace-markdown-preview")?.is_none());
                            }
                        }

                        runner.update(cx, |view, window, cx| {
                            view.close_material(item, window, cx);
                            view.return_to_sidebar_conversation(cx);
                        })?;
                        runner.frame(cx)?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
