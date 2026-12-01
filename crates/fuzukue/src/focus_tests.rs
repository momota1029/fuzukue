use super::*;
use fuzukue_proto::{Actor, Envelope};
use gpui_kit::{
    AppContext as _, ClipboardItem, FocusHandle, Image, ImageFormat, Keystroke,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
};

const WORKSPACE: &str = "focus-fixture";
const THREAD: &str = "thread-a";

pub(super) fn with_workbench(test: impl FnOnce(&Entity<Workbench>, &mut Window, &mut App) + 'static) {
    run_workbench(move |view, handle, cx| {
        handle.update(cx, |_, window, cx| test(view, window, cx)).unwrap();
    });
}

fn run_workbench(
    test: impl FnOnce(&Entity<Workbench>, gpui_kit::AnyWindowHandle, &mut App) + 'static,
) {
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (window, view) = gpui_kit::open_window(
            gpui_kit::component::TitleBar::window_options(),
            cx,
            |window, cx| cx.new(|cx| Workbench::new_with_target(window, cx, Some(Err("Offline fixture")))),
        ).unwrap();
        window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.workspaces.active = Some(WORKSPACE.into());
                view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                view.threads_loaded = true;
                view.switch_session(THREAD.into(), cx);
                view.input.read(cx).focus_handle(cx).focus(window, cx);
            });
            draw(window, cx);
        }).unwrap();
        test(&view, window, cx);
        cx.spawn(async move |cx| {
            let _ = cx.update(|cx| cx.quit());
        }).detach();
    });
}

pub(super) fn draw(window: &mut Window, cx: &mut App) {
    window.draw(cx).clear(cx);
}

fn composer(view: &Entity<Workbench>, cx: &App) -> FocusHandle {
    view.read(cx).input.read(cx).focus_handle(cx)
}

pub(super) fn event(view: &Entity<Workbench>, window: &mut Window, cx: &mut App, event: ServerEvent) {
    view.update(cx, |view, cx| view.on_conn(ConnEvent::Event(Envelope {
        workspace: Some(WORKSPACE.into()),
        seq: 0,
        event,
    }), window, cx));
    draw(window, cx);
}

fn point_at(window: &Window, id: &str) -> Point<Pixels> {
    window.shot_element_bounds(id).unwrap_or_else(|| panic!("missing {id}")).center()
}

pub(super) fn click(window: &mut Window, cx: &mut App, id: &str) {
    let position = point_at(window, id);
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
        position, ..Default::default()
    }), cx);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        position, click_count: 1, ..Default::default()
    }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        position, click_count: 1, ..Default::default()
    }), cx);
    draw(window, cx);
}

fn key(window: &mut Window, cx: &mut App, key: &'static str) {
    window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
    draw(window, cx);
}

#[test]
fn send_stream_paste_switch_and_reconnect_keep_composer_focus() {
    with_workbench(|view, window, cx| {
        let focus = composer(view, cx);
        let (out, sent) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.input.update(cx, |input, cx| input.set_value("Fixture prompt", window, cx));
            cx.notify();
        });
        draw(window, cx);

        click(window, cx, "send-prompt");
        assert!(sent.try_iter().any(|msg| matches!(msg, ClientMsg::Prompt { .. })));
        assert!(view.read(cx).input.read(cx).value().is_empty());
        assert!(focus.is_focused(window), "clicking Send blurred the composer");

        for text in ["Streaming", " again"] {
            event(view, window, cx, ServerEvent::TextDelta {
                session: THREAD.into(), item: "reply".into(), actor: Actor::Claude, text: text.into(),
            });
            assert!(focus.is_focused(window), "streaming blurred the composer");
        }

        event(view, window, cx, ServerEvent::ChatCapabilities {
            effort_levels: vec![], mail_restricted: false, mcp_tools: vec![], folder_attachments: false,
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let image = Image::from_bytes(ImageFormat::Png, png.into_inner());
        let clipboard = ClipboardItem::new_image(&image);
        view.update(cx, |view, cx| assert!(view.paste_attachment(&clipboard, cx)));
        draw(window, cx);
        assert!(focus.is_focused(window), "queueing a pasted attachment blurred the composer");

        let id = view.read(cx).shot_last_attachment_id();
        event(view, window, cx, ServerEvent::AttachmentUploaded {
            id, path: Some("inbox/fixture.png".into()), error: None, proposal: None,
        });
        assert!(focus.is_focused(window), "attachment delivery blurred the composer");

        view.update(cx, |view, cx| view.switch_session("thread-b".into(), cx));
        draw(window, cx);
        assert!(focus.is_focused(window), "switching threads blurred the composer");

        view.update(cx, |view, cx| {
            view.on_conn(ConnEvent::Disconnected("fixture disconnect".into()), window, cx);
        });
        draw(window, cx);
        assert!(focus.is_focused(window), "disconnect blurred the composer");

        for conn in [ConnEvent::Reset(HttpTarget::default()), ConnEvent::Connected] {
            view.update(cx, |view, cx| view.on_conn(conn, window, cx));
            draw(window, cx);
            assert!(focus.is_focused(window), "connection reset blurred the composer");
        }
    });
}

#[test]
fn palette_dismissal_returns_to_previous_field() {
    with_workbench(|view, window, cx| {
        let composer = composer(view, cx);
        view.update(cx, |view, cx| view.open_palette(window, cx));
        draw(window, cx);
        let search = view.read(cx).palette.as_ref().unwrap().read(cx).focus_handle(cx);
        assert!(search.is_focused(window));

        key(window, cx, "escape");
        assert!(view.read(cx).palette.is_none());
        assert!(composer.is_focused(window), "closing search lost the original focus");

        view.update(cx, |view, cx| view.open_source_file("fixture.rs".into(), None, window, cx));
        let id = view.read(cx).source.active_id().unwrap();
        view.update(cx, |view, cx| view.complete_source_load_for_shot(id, "fn fixture() {}", window, cx));
        draw(window, cx);
        let editor = view.read(cx).source.active_editor().unwrap().read(cx).focus_handle(cx);
        assert!(editor.is_focused(window));
        view.update(cx, |view, cx| view.open_palette(window, cx));
        draw(window, cx);
        key(window, cx, "escape");
        assert!(editor.is_focused(window), "closing search should return to the editor that opened it");
    });
}

#[test]
fn title_bar_search_returns_focus_to_the_previous_field() {
    with_workbench(|view, window, cx| {
        let composer = composer(view, cx);
        let search = |view: &Entity<Workbench>, cx: &App| {
            view.read(cx).palette.as_ref().map(|input| input.read(cx).focus_handle(cx))
        };

        click(window, cx, menu_bar::SEARCH_BUTTON);
        assert!(search(view, cx).expect("the button opens search").is_focused(window));
        key(window, cx, "escape");
        assert!(view.read(cx).palette.is_none());
        assert!(composer.is_focused(window), "closing search lost the original focus");

        // A second press is a press outside the search box, so it closes it.
        click(window, cx, menu_bar::SEARCH_BUTTON);
        click(window, cx, menu_bar::SEARCH_BUTTON);
        assert!(view.read(cx).palette.is_none());
        assert!(composer.is_focused(window), "the second press lost the original focus");

        // The expanded app menu holds focus until the button collapses it.
        click(window, cx, menu_bar::MENU_BUTTON);
        click(window, cx, menu_bar::SEARCH_BUTTON);
        assert!(search(view, cx).expect("search opens over the menu").is_focused(window));
        assert!(!view.read(cx).app_menu.is_expanded());
        key(window, cx, "escape");
        assert!(composer.is_focused(window), "the app menu kept the focus search should return");

        // These tests only build on Linux.
        key(window, cx, "ctrl-k");
        assert!(search(view, cx).expect("the shortcut opens search").is_focused(window));
        key(window, cx, "escape");
        assert!(composer.is_focused(window), "the shortcut lost the original focus");
    });
}

#[test]
fn approval_updates_keep_composer_focus_and_recover_removed_controls() {
    with_workbench(|view, window, cx| {
        let focus = composer(view, cx);
        view.update(cx, |view, cx| view.seed_approval_dock_fixture(window, cx));
        draw(window, cx);
        assert!(focus.is_focused(window), "opening the approval dock blurred the composer");

        click(window, cx, "approval-details-fixture-0");
        assert!(window.shot_element_bounds("approval-request-details").is_some());
        assert!(!focus.is_focused(window), "the approval control did not receive focus");
        view.update(cx, |view, cx| view.resolve_approval_dock_fixture(window, cx));
        draw(window, cx);
        assert!(focus.is_focused(window), "removing the focused approval left nowhere to type");
    });
}

#[test]
fn incoming_file_open_keeps_composer_focus_for_loading_and_loaded_tabs() {
    with_workbench(|view, window, cx| {
        let focus = composer(view, cx);
        let open = || ServerEvent::OpenFile { session: THREAD.into(), path: "fixture.rs".into(), lines: None, view: None };
        event(view, window, cx, open());
        let id = view.read(cx).source.active_id().unwrap();
        view.update(cx, |view, cx| view.complete_source_load_for_shot(id, "fn fixture() {}", window, cx));
        draw(window, cx);
        assert!(view.read(cx).source.active_editor().is_some());
        assert!(focus.is_focused(window), "file delivery stole focus from the composer");

        event(view, window, cx, open());
        assert!(focus.is_focused(window), "an already loaded file stole focus from the composer");

        let editor = view.read(cx).source.active_editor().unwrap().read(cx).focus_handle(cx);
        editor.focus(window, cx);
        draw(window, cx);
        event(view, window, cx, ServerEvent::OpenFile {
            session: THREAD.into(), path: "other.rs".into(), lines: None, view: None,
        });
        assert_eq!(view.read(cx).source.active_id(), Some(id));
        assert!(editor.is_focused(window), "the incoming preview replaced the focused editor");
    });
}

#[test]
fn dragging_an_open_file_reuses_the_composer_attachment_path() {
    with_workbench(|view, window, cx| {
        const PATH: &str = "examples/synthetic sample.rs";
        let (out, requests) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.status = ConnectionStatus::Connected;
            view.open_workspace_source(PATH.into(), None, window, cx);
        });
        event(view, window, cx, ServerEvent::ChatCapabilities {
            effort_levels: vec![], mail_restricted: false, mcp_tools: vec![], folder_attachments: true,
        });

        for _ in 0..2 {
            let from = point_at(window, "source-editor-name");
            let to = point_at(window, "composer-input-frame");
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                position: from, ..Default::default()
            }), cx);
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                position: from, click_count: 1, ..Default::default()
            }), cx);
            for step in 1..=4 {
                window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                    position: from + (to - from) * (step as f32 / 4.),
                    pressed_button: Some(gpui_kit::MouseButton::Left), ..Default::default()
                }), cx);
                draw(window, cx);
            }
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                position: to, click_count: 1, ..Default::default()
            }), cx);
            draw(window, cx);
        }

        let chat = &view.read(cx).chats[THREAD];
        assert!(chat.has_uploaded_attachment("synthetic sample.rs"));
        assert!(chat.inbox_files().next().is_none());
        view.update(cx, |view, cx| view.send_prompt(window, cx));
        assert!(requests.try_iter().any(|message| matches!(message,
            ClientMsg::PromptWithAttachments { session, paths, .. }
            if session == THREAD && paths == [format!("workspace-file:{PATH}")]
        )));
    });
}

const TEX_DECK: &str = "papers/topic";
const TEX_CHAPTER: &str = "writing/topic/chapter.tex";
const TEX_STATEMENT: &str = "papers/topic/cards/result/statement.tex";
const TEX_PROOF: &str = "papers/topic/cards/result/proof.tex";

fn install_tex_deck(view: &mut Workbench, cx: &mut Context<Workbench>) {
    let card = serde_json::from_value(serde_json::json!({
        "id": "result", "title": "A result", "kind": "lemma", "status": "",
        "path": TEX_CHAPTER, "tex": [TEX_STATEMENT, TEX_PROOF],
        "links": [], "backlinks": [], "files": [], "body": "", "external": false
    })).unwrap();
    view.deck = TEX_DECK.into();
    view.apply_deck_cards(TEX_DECK, vec![card], vec![], cx);
}

#[test]
fn tex_paths_open_as_source_and_explicit_cards_open_as_cards() {
    with_workbench(|view, window, cx| {
        view.update(cx, |view, cx| {
            install_tex_deck(view, cx);
            view.open_paper_from_chat(TEX_DECK.into(), None, cx);
            assert_eq!(view.right, RightPane::Read);

            for path in [TEX_CHAPTER, TEX_STATEMENT, TEX_PROOF] {
                view.open_card_link(format!("{TEX_DECK}#result"), cx);
                assert!(view.material_card_active("result"));
                assert!(!view.tex_screen());
                view.open_thread_artifact(path.into(), window, cx);
                assert!(view.tex_screen(), "thread artifact {path}");
                assert_eq!(view.source.active_path(), Some(path));
            }

            view.open_card_link(format!("{TEX_DECK}#result"), cx);
            view.handle_markdown_link(MarkdownLink::File(format!("{TEX_CHAPTER}#L2")), window, cx);
            assert!(view.tex_screen(), "conversation file link");
            assert_eq!(view.source.active_path(), Some(TEX_CHAPTER));

            view.open_card_link(format!("{TEX_DECK}#result"), cx);
            view.open_sidebar_material(materials::Material::tex(TEX_STATEMENT), window, cx);
            assert!(view.tex_screen(), "material file");
            assert_eq!(view.source.active_path(), Some(TEX_STATEMENT));

            view.open_card_link(format!("{TEX_DECK}#result"), cx);
            view.palette_open(PaletteItem::Source(TEX_PROOF.into()), window, cx);
            assert!(view.tex_screen(), "palette file search");
            assert_eq!(view.source.active_path(), Some(TEX_PROOF));
        });

        event(view, window, cx, ServerEvent::OpenPaper {
            session: THREAD.into(), deck: TEX_DECK.into(), card: Some("result".into()),
        });
        assert!(!view.read(cx).tex_screen());
        assert!(view.read(cx).material_card_active("result"));
        let focus = composer(view, cx);
        focus.focus(window, cx);
        event(view, window, cx, ServerEvent::OpenFile {
            session: THREAD.into(), path: TEX_CHAPTER.into(), lines: Some((2, 2)), view: None,
        });
        assert!(view.read(cx).tex_screen(), "incoming open_file");
        assert_eq!(view.read(cx).source.active_path(), Some(TEX_CHAPTER));
        assert!(focus.is_focused(window));
    });
}

#[test]
fn reverse_synctex_prefers_the_source_even_with_a_card_mapping() {
    with_workbench(|view, window, cx| {
        let pdf = "papers/topic/build/paper.pdf";
        let (out, messages) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            install_tex_deck(view, cx);
            view.open_pdf(pdf.into(), Some(window), cx);
            let style = view.appearance.pdf_style.clone();
            let bytes = include_bytes!("../../secretaire/tests/fixtures/pdf-audit/valid.pdf").to_vec();
            let pdf_view = cx.new(|cx| gpui_pdf::PdfView::from_bytes(
                pdf.into(), bytes, std::rc::Rc::new(move || style.get()), std::rc::Rc::new(|| 1.0), cx,
            ));
            view.on_pdf_event(pdf, &pdf_view, &gpui_pdf::PdfEvent::PageClicked {
                page: 0, x: 0.4, y: 0.2, position: Default::default(), secondary: true, click_count: 1,
            }, cx);
        });
        assert!(messages.try_iter().any(|message| matches!(message, ClientMsg::LocatePdf { pdf: path, .. } if path == pdf)));
        event(view, window, cx, ServerEvent::Located {
            pdf: pdf.into(), file: TEX_PROOF.into(), line: 2, card: Some("result".into()),
        });
        assert!(view.read(cx).tex_screen());
        assert_eq!(view.read(cx).source.active_path(), Some(TEX_PROOF));
    });
}

#[test]
fn workspace_flyout_expands_deck_directories_and_opens_their_real_files() {
    use fuzukue_proto::{FileEntry, FileKind, FilePage, ResolvedFile};
    with_workbench(|view, window, cx| {
        let (out, messages) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            install_tex_deck(view, cx);
        });
        let list = |dir, entries, window: &mut Window, cx: &mut App| {
            let request = messages.try_iter().find_map(|message| match message {
                ClientMsg::ListFiles { request, dir: path, .. } if path == dir => Some(request),
                _ => None,
            }).unwrap_or_else(|| panic!("missing folder listing for {dir}"));
            event(view, window, cx, ServerEvent::FileList {
                request, result: Ok(FilePage { entries, truncated: false }),
            });
        };
        let entry = |path: &str, kind, document: Option<&str>| FileEntry {
            path: path.into(), name: path.rsplit('/').next().unwrap().into(), kind,
            document: document.map(str::to_owned), size: 0, modified_ms: None,
        };

        click(window, cx, "workspace-folder");
        list("", vec![entry("papers", FileKind::Directory, None)], window, cx);
        key(window, cx, "up");
        key(window, cx, "right");
        list("papers", vec![entry(TEX_DECK, FileKind::Directory, Some("A card deck"))], window, cx);
        assert!(window.shot_element_bounds("workspace-flyout-expand-papers/topic").is_some());
        key(window, cx, "right");
        list(TEX_DECK, vec![
            entry("papers/topic/cards", FileKind::Directory, None),
            entry("papers/topic/structure.yaml", FileKind::File, None),
        ], window, cx);
        assert!(window.shot_element_bounds("workspace-flyout-papers/topic/structure.yaml").is_some());
        key(window, cx, "right");
        list("papers/topic/cards", vec![entry("papers/topic/cards/result", FileKind::Directory, None)], window, cx);
        key(window, cx, "right");
        list("papers/topic/cards/result", vec![
            entry(TEX_STATEMENT, FileKind::File, None),
            entry(TEX_PROOF, FileKind::File, None),
        ], window, cx);
        key(window, cx, "enter");
        let request = messages.try_iter().find_map(|message| match message {
            ClientMsg::ResolveFile { request, path, lookup_deck: false } if path == TEX_STATEMENT => Some(request),
            _ => None,
        }).expect("the folder tree did not resolve the selected file");
        event(view, window, cx, ServerEvent::FileResolved {
            request, result: Ok(ResolvedFile { absolute: None, deck: None }),
        });
        assert!(!view.read(cx).workspace_file_flyout_open());
        assert!(view.read(cx).tex_screen());
        assert_eq!(view.read(cx).source.active_path(), Some(TEX_STATEMENT));
    });
}

#[test]
fn failed_source_cards_offer_diagnostics_and_keep_the_selected_view() {
    use fuzukue_proto::{
        SourceCardDiagnostic, SourceCardDiagnosticKind, SourceCardSeverity, SourceCardSpan,
        SourceCardsIssue, SourceCardsIssueKind, SourceRange, TexDocument,
    };
    with_workbench(|view, window, cx| {
        let root = "papers/topic/build/paper.tex";
        let (out, messages) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.status = ConnectionStatus::Connected;
            view.open_thread_artifact(root.into(), window, cx);
            view.complete_source_load_for_shot(view.source.active_id().unwrap(),
                r"\documentclass{article}\begin{document}\input{../cards/result/statement}\end{document}", window, cx);
        });
        let resolve = || messages.try_iter().find_map(|message| match message {
            ClientMsg::ResolveTex { request, path, root: None } if path == root => Some(request),
            _ => None,
        }).expect("missing TeX root resolution");
        let resolved = |request| ServerEvent::TexResolved {
            request, message: None, cards: Vec::new(),
            roots: vec![TexDocument { root: root.into(), deck: None,
                pdf: "papers/topic/build/paper.pdf".into(), existing_pdf: None }],
        };
        event(view, window, cx, resolved(resolve()));
        assert!(view.read(cx).source_cards_visible());
        assert!(window.shot_element_bounds("source-editor").is_none());
        assert!(window.shot_element_bounds("source-cards-hide").is_some());
        let request = messages.try_iter().find_map(|message| match message {
            ClientMsg::OpenSourceCards { request, path, root: Some(selected), .. } if path == root && selected == root => Some(request),
            _ => None,
        }).expect("source cards did not request the resolved root");
        event(view, window, cx, ServerEvent::SourceCards {
            request: Some(request), root: Some(root.into()), candidates: vec![], summary: None, page: None,
            issue: Some(SourceCardsIssue {
                kind: SourceCardsIssueKind::Scan, message: "Git-ignored manuscript".into(),
                diagnostics: vec![SourceCardDiagnostic {
                    span: SourceCardSpan { path: "paper.tex".into(), range: SourceRange { start: 0, end: 5 } },
                    kind: SourceCardDiagnosticKind::InvalidInput, severity: SourceCardSeverity::Error,
                    message: "expected a literal relative TeX path".into(),
                }],
            }),
        });
        assert!(window.shot_element_bounds("source-card-failure-details").is_none());
        assert!(window.shot_element_bounds("source-card-retry").is_some());
        click(window, cx, "source-card-details");
        assert!(window.shot_element_bounds("source-card-failure-details").is_some());

        view.update(cx, |view, cx| view.open_thread_artifact(root.into(), window, cx));
        draw(window, cx);
        assert!(view.read(cx).source_cards_visible());
        assert!(!messages.try_iter().any(|message| matches!(message,
            ClientMsg::OpenSourceCards { .. } | ClientMsg::ResolveTex { .. }
        )));

        view.update(cx, |view, cx| view.mark_workspace_material(&materials::Material::tex(root), cx));
        assert!(!view.read(cx).has_sidebar_materials(None, Some(THREAD)));
        let focus = composer(view, cx);
        focus.focus(window, cx);
        event(view, window, cx, ServerEvent::OpenFile {
            session: THREAD.into(), path: root.into(), lines: None,
            view: Some(fuzukue_proto::OpenFileView::Source),
        });
        assert!(view.read(cx).has_sidebar_materials(None, Some(THREAD)));
        assert!(!view.read(cx).source_cards_visible());
        assert!(window.shot_element_bounds("source-editor").is_some());
        assert!(focus.is_focused(window));
    });
}

#[test]
fn pending_editor_load_leaves_a_newly_focused_field_alone() {
    with_workbench(|view, window, cx| {
        view.update(cx, |view, cx| view.open_source_file("fixture.rs".into(), None, window, cx));
        let id = view.read(cx).source.active_id().unwrap();
        view.update(cx, |view, cx| view.open_palette(window, cx));
        draw(window, cx);
        let search = view.read(cx).palette.as_ref().unwrap().read(cx).focus_handle(cx);
        assert!(search.is_focused(window));

        view.update(cx, |view, cx| view.complete_source_load_for_shot(id, "fn fixture() {}", window, cx));
        draw(window, cx);
        assert!(search.is_focused(window), "editor load stole focus from search");
    });
}

#[test]
fn disconnect_closes_file_browser_without_reverting_a_new_focus() {
    with_workbench(|view, window, cx| {
        view.update(cx, |view, cx| view.open_source_file("fixture.rs".into(), None, window, cx));
        let id = view.read(cx).source.active_id().unwrap();
        view.update(cx, |view, cx| view.complete_source_load_for_shot(id, "fn fixture() {}", window, cx));
        draw(window, cx);
        let editor = view.read(cx).source.active_editor().unwrap().read(cx).focus_handle(cx);
        assert!(editor.is_focused(window));

        view.update(cx, |view, cx| view.open_file_browser(window, cx));
        draw(window, cx);
        let focus = view.read(cx).view_focus.clone();
        focus.focus(window, cx);
        assert!(focus.is_focused(window));
        view.update(cx, |view, cx| view.on_conn(ConnEvent::Disconnected("fixture disconnect".into()), window, cx));
        draw(window, cx);

        assert!(focus.is_focused(window), "the closed file browser reverted focus to its old owner");
    });
}

#[test]
fn screenshot_preview_dismissal_restores_the_composer() {
    with_workbench(|view, window, cx| {
        let focus = composer(view, cx);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        view.update(cx, |view, cx| {
            view.stub_screenshot_capture(Ok(png.into_inner()));
            view.capture_screenshot(window, cx);
        });
        draw(window, cx);
        assert!(view.read(cx).screenshots.preview_open());
        assert!(!focus.is_focused(window), "the screenshot note did not take focus");

        key(window, cx, "escape");
        assert!(!view.read(cx).screenshots.preview_open());
        assert!(focus.is_focused(window), "closing the screenshot note lost the original focus");
    });
}

#[test]
fn workspace_thread_preview_keeps_the_target_draft_and_ime_through_the_fresh_tail() {
    use gpui_kit::EntityInputHandler as _;

    with_workbench(|view, window, cx| {
        const OTHER: &str = "other-focus-fixture";
        let (out, requests) = std::sync::mpsc::channel();
        let threads = || vec![serde_json::from_value(serde_json::json!({
            "id": THREAD, "title": THREAD, "updated": 1
        })).unwrap()];
        let message = |text: &str| ServerEvent::TextDelta {
            session: THREAD.into(), item: "fixture-message".into(), actor: Actor::User, text: text.into(),
        };
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("settings.state.toml"), format!(r#"
[composer_drafts."{WORKSPACE}"."{THREAD}"]
text = "Target draft"
attachments = [{{ name = "fixture.png", path = "inbox/fixture.png" }}]
"#)).unwrap();
        view.update(cx, |view, cx| {
            view.appearance.isolate_shot_settings(directory.path().join("settings.toml"));
            view.composer_markdown.drafts = None;
            view.status = ConnectionStatus::Connected;
            view.out = out.into();
            view.out.select_workspace(Some(WORKSPACE.into()));
            view.threads = threads();
            view.restore_composer_draft(window, cx);
            view.on_event(message("Cached conversation"), cx);
            view.chat(THREAD, cx).push_error(" ".into(), cx);
            view.on_event(ServerEvent::TextDelta {
                session: THREAD.into(), item: "second-fixture-message".into(),
                actor: Actor::User, text: "Another visible message".into(),
            }, cx);
        });
        draw(window, cx);
        let scroller = &view.read(cx).chats[THREAD].scroller;
        let top = scroller.viewport_bounds().top();
        let visible_offsets = [0, 2].map(|index| scroller.bounds_for_item(index).unwrap().top() - top);
        let capabilities = || ServerEvent::ChatCapabilities {
            effort_levels: vec![], mail_restricted: false, mcp_tools: vec![], folder_attachments: false,
        };
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let clipboard = ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, png.into_inner()));

        view.update(cx, |view, cx| {
            view.workspace_selected(OTHER.into(), false, window, cx);
            view.switch_session(THREAD.into(), cx);
            view.threads = threads();
            view.threads_loaded = true;
            view.restore_composer_draft(window, cx);
            view.input.update(cx, |input, cx| input.set_value("Other workspace draft", window, cx));
            view.select_workspace_thread(Some(WORKSPACE.into()), THREAD.into(), window, cx);
        });
        draw(window, cx);
        let preview = window.shot_element_bounds("workspace-chat-preview").unwrap();
        for (index, offset) in [0, 2].into_iter().zip(visible_offsets) {
            let bubble = window.shot_element_bounds(&format!("chat-message-bubble-{index}")).unwrap();
            assert_eq!(bubble.top() - preview.top(), offset);
        }
        assert!(window.shot_element_bounds("chat-message-bubble-1").is_none());
        assert!(window.shot_element_bounds("chat-input").is_some());
        assert_eq!(view.read(cx).input.read(cx).value().as_str(), "Target draft");
        view.update(cx, |view, cx| assert!(view.paste_attachment(&clipboard, cx)));
        let focus = composer(view, cx);
        focus.focus(window, cx);
        view.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| input.set_value("/help", window, cx));
            view.send_prompt(window, cx);
            assert_eq!(view.input.read(cx).value().as_str(), "/help");
            view.input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(Some(0..5), "é", Some(1..1), window, cx);
            });
        });
        assert!(requests.try_iter().all(|message| !matches!(message, ClientMsg::Prompt { .. })
            && !matches!(message, ClientMsg::InWorkspace { request, .. } if matches!(*request, ClientMsg::Prompt { .. }))));

        view.update(cx, |view, cx| {
            view.receiving_backlog = true;
            view.transcripts.scoped = true;
            view.workspace_selected(WORKSPACE.into(), true, window, cx);
        });
        draw(window, cx);
        assert!(focus.is_focused(window));
        assert!(window.shot_element_bounds("workspace-chat-preview").is_some());
        view.update(cx, |view, cx| {
            view.threads = threads();
            view.threads_loaded = true;
            view.receiving_backlog = false;
            view.finish_workspace_navigation(window, cx);
        });
        let tail = requests.try_iter().find_map(|message| match message {
            ClientMsg::InWorkspace { id, request } if id == WORKSPACE => match *request {
                ClientMsg::GetThreadTail { request, .. } => Some(request),
                _ => None,
            },
            _ => None,
        }).unwrap();
        event(view, window, cx, ServerEvent::ThreadTail {
            session: THREAD.into(), request: tail, generation: 1, through: 1,
            events: vec![message("Fresh conversation")], workers: vec![], next_before: None,
        });
        assert!(window.shot_element_bounds("workspace-chat-preview").is_none());
        assert!(focus.is_focused(window));
        event(view, window, cx, capabilities());
        view.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| {
                assert_eq!(input.marked_text_range(window, cx), Some(0..1));
                assert_eq!(input.value().as_str(), "é");
                input.unmark_text(window, cx);
            });
            view.send_prompt(window, cx);
        });
        assert!(requests.try_iter().any(|message| matches!(message,
            ClientMsg::InWorkspace { id, request } if id == WORKSPACE
                && matches!(request.as_ref(), ClientMsg::PromptWithAttachments { session, text, paths }
                    if session == THREAD && text == "é" && paths.as_slice() == ["inbox/fixture.png"]))));
        view.update(cx, |view, cx| {
            view.transcripts.scoped = false;
            view.workspace_selected(OTHER.into(), false, window, cx);
            view.switch_session(THREAD.into(), cx);
            view.restore_composer_draft(window, cx);
            assert_eq!(view.input.read(cx).value().as_str(), "Other workspace draft");
        });
    });
}

#[test]
fn manuscript_switch_starts_resolution_after_ack_and_defers_initial_git_status() {
    with_workbench(|view, window, cx| {
        let (out, messages) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.out.select_workspace(Some(WORKSPACE.into()));
            view.open_workspace_sidebar_material(Some("other".into()), String::new(),
                materials::Material::tex(TEX_STATEMENT), window, cx);
        });
        assert!(matches!(messages.try_recv().unwrap(), ClientMsg::SwitchWorkspace { id } if id == "other"));
        assert!(messages.try_recv().is_err());

        view.update(cx, |view, cx| {
            view.receiving_backlog = true;
            view.workspace_selected("other".into(), true, window, cx);
        });
        let mut resolved_early = false;
        for message in messages.try_iter() {
            if let ClientMsg::InWorkspace { id, request } = message {
                assert_eq!(id, "other");
                assert!(!matches!(*request, ClientMsg::Git { .. }));
                if matches!(*request, ClientMsg::ResolveTex { ref path, .. } if path == TEX_STATEMENT) {
                    resolved_early = true;
                }
            }
        }
        assert!(resolved_early);
        assert!(view.read(cx).source.active_path().is_none());

        view.update(cx, |view, _| view.finish_manuscript_git_refresh());
        assert!(messages.try_iter().any(|message| matches!(message,
            ClientMsg::InWorkspace { id, request } if id == "other" && matches!(*request, ClientMsg::Git { .. }))));
    });
}

#[test]
fn markdown_link_resolves_in_the_workspace_that_rendered_it() {
    use fuzukue_proto::{ResolvedFile, WorkspaceInfo};

    with_workbench(|view, window, cx| {
        let (out, sent) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.out.select_workspace(Some(WORKSPACE.into()));
            view.workspaces.entries = vec![WorkspaceInfo {
                id: "other".into(), path: "/srv/other".into(), title: "Other".into(),
                last_opened: None, running: true,
            }];
            view.handle_markdown_link(MarkdownLink::Workspace {
                workspace: Some("other".into()),
                destination: "file:///srv/other/notes/design.md#L12".into(),
            }, window, cx);
        });
        assert!(matches!(sent.try_recv().unwrap(), ClientMsg::SwitchWorkspace { id } if id == "other"));
        assert!(sent.try_recv().is_err());

        view.update(cx, |view, cx| view.workspace_selected("other".into(), false, window, cx));
        let request = sent.try_iter().find_map(|message| match message {
            ClientMsg::InWorkspace { id, request } if id == "other" => match *request {
                ClientMsg::ResolveFile { request, path, .. } if path == "notes/design.md" => Some(request),
                _ => None,
            },
            _ => None,
        }).expect("resolution must target the workspace that rendered the link");

        let result = || ServerEvent::FileResolved {
            request, result: Ok(ResolvedFile { absolute: None, deck: None }),
        };
        event(view, window, cx, result());
        assert!(view.read(cx).source.active_path().is_none(), "ignored the reply's workspace");

        view.update(cx, |view, cx| view.on_conn(ConnEvent::Event(Envelope {
            workspace: Some("other".into()), seq: 0, event: result(),
        }), window, cx));
        assert_eq!(view.read(cx).source.active_path(), Some("notes/design.md"));
    });
}

#[test]
fn file_resolution_preserves_focus_moved_after_the_request() {
    use fuzukue_proto::{FileEntry, FileKind, FilePage, ResolvedFile};

    with_workbench(|view, window, cx| {
        let focus = composer(view, cx);
        let (out, sent) = std::sync::mpsc::channel();
        view.update(cx, |view, cx| {
            view.out = out.into();
            view.open_file_browser(window, cx);
        });
        draw(window, cx);
        let request = sent.try_iter().find_map(|msg| match msg {
            ClientMsg::ListFiles { request, .. } => Some(request),
            _ => None,
        }).unwrap();
        event(view, window, cx, ServerEvent::FileList {
            request,
            result: Ok(FilePage {
                entries: vec![FileEntry {
                    path: "fixture.rs".into(), name: "fixture.rs".into(),
                    kind: FileKind::File, size: 10, modified_ms: None, document: None,
                }],
                truncated: false,
            }),
        });
        click(window, cx, "workspace-entry-fixture.rs");
        let request = sent.try_iter().find_map(|msg| match msg {
            ClientMsg::ResolveFile { request, .. } => Some(request),
            _ => None,
        }).unwrap();
        view.update(cx, |view, cx| view.return_to_sidebar_conversation(cx));
        draw(window, cx);
        click(window, cx, "chat-input");
        assert!(focus.is_focused(window));

        event(view, window, cx, ServerEvent::FileResolved {
            request, result: Ok(ResolvedFile { absolute: None, deck: None }),
        });
        assert!(focus.is_focused(window), "file resolution took focus from the composer");
        assert!(view.read(cx).source.active_id().is_none(), "stale resolution opened a file after leaving the folder");
    });
}

#[test]
fn dialog_and_attachment_popup_restore_the_composer() {
    run_workbench(|view, handle, cx| {
        let focus = composer(view, cx);
        handle.update(cx, |_, window, cx| {
            click(window, cx, "attach-file");
            assert!(!focus.is_focused(window), "attachment menu did not take focus");
        }).unwrap();
        handle.update(cx, |_, window, cx| key(window, cx, "escape")).unwrap();
        handle.update(cx, |_, window, cx| {
            draw(window, cx);
            assert!(focus.is_focused(window), "attachment menu did not restore focus");

            window.open_dialog(cx, |dialog, _, _| dialog.title("Fixture dialog"));
            draw(window, cx);
            assert!(!focus.is_focused(window), "modal dialog did not take focus");
            window.close_dialog(cx);
            draw(window, cx);
            assert!(focus.is_focused(window), "dialog did not restore focus");
        }).unwrap();
    });
}

#[test]
fn external_source_change_refreshes_clean_and_preserves_dirty_draft() {
    with_workbench(|view, window, cx| {
        view.update(cx, |view, cx| view.open_source_file("fixture.rs".into(), None, window, cx));
        let id = view.read(cx).source.active_id().unwrap();
        let lines = "let value = 0;\n".repeat(120);
        let base = format!("// before\n{lines}");
        let latest = format!("// after\n{lines}");
        view.update(cx, |view, cx| view.complete_source_load_for_shot(id, &base, window, cx));
        draw(window, cx);
        let editor = view.read(cx).source.active_editor().unwrap().clone();
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(240..240, cx);
            editor.set_scroll_offset(gpui_kit::point(px(0.), px(-120.)), cx);
        });
        draw(window, cx);
        let position = editor.read(cx).cursor_position();
        let scroll = editor.read(cx).scroll_offset();
        assert!(scroll.y < px(0.));
        let composer = composer(view, cx);
        composer.focus(window, cx);
        view.update(cx, |view, cx| view.refresh_source_from_disk(id, &base, latest.clone(), window, cx));
        draw(window, cx);
        assert!(composer.is_focused(window), "refresh stole focus");
        assert_eq!(editor.read(cx).text().to_string(), latest);
        assert_eq!(editor.read(cx).cursor_position(), position);
        assert_eq!(editor.read(cx).scroll_offset(), scroll);

        editor.update(cx, |editor, cx| editor.set_value("local draft\n", window, cx));
        draw(window, cx);
        view.update(cx, |view, cx| view.refresh_source_from_disk(id, &latest, "external\n".into(), window, cx));
        draw(window, cx);
        assert_eq!(editor.read(cx).text().to_string(), "local draft\n");
        assert!(window.shot_element_bounds("source-view-diff").is_some());
        click(window, cx, "source-view-diff");
        draw(window, cx);
        assert!(window.shot_element_bounds("source-overwrite").is_some());
    });
}
