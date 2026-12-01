use std::{io::{BufRead as _, BufReader}, net::{SocketAddr, TcpListener}, sync::mpsc};

use fuzukue_proto::{DocItem, DocSection, PdfCardRegion};
use sha2::{Digest, Sha256};

use super::*;

const BOOK: &str = "book";
const SUPPLEMENT: &str = "supplement";
const MAIN_PDF: &str = "book/build/review.pdf";
const OTHER_PDF: &str = "supplement/build/review.pdf";
const TEX: &str = "book/chapter.tex";
const OTHER_TEX: &str = "book/appendix.tex";
const CARD: &str = "shared";
const QUOTE: &str = "Keep the observation point fixed.";
const DRAFT: &str = "Ask about the examples.";

fn documents() -> [(String, Vec<u8>); 5] {
    [
        (format!("/file/{MAIN_PDF}"), super::tests::test_pdf_pages(&[
            ("Book page one", 1100, 1000), ("Book page two", 1100, 1000), ("Book page three", 1100, 1000),
        ])),
        (format!("/file/{OTHER_PDF}"), super::tests::test_pdf_pages(&[
            ("Supplement page one", 1100, 1000), ("Supplement page two", 1100, 1000),
        ])),
        (format!("/editor/{TEX}"), b"\\section{Observations}\nFixed point.\nTemperature record.\n".to_vec()),
        (format!("/editor/{OTHER_TEX}"), b"Appendix source.".to_vec()),
        ("/editor/field-notes.md".into(), b"".to_vec()),
    ]
}

fn serve_documents() -> (SocketAddr, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let documents = documents();
    serve_files(move |path| documents.iter().find(|(name, _)| name == path).map(|(_, body)| body.clone()))
}

fn serve_files(
    read: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static,
) -> (SocketAddr, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopping) = mpsc::channel();
    let server = std::thread::spawn(move || {
        while matches!(stopping.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let request = BufReader::new(&mut stream).lines().next().unwrap().unwrap();
            let path = request.split_whitespace().nth(1).unwrap().split('?').next().unwrap();
            let body = read(path);
            let (status, body) = body.as_deref().map_or(("404 Not Found", b"".as_slice()), |body| ("200 OK", body));
            if write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).is_ok() {
                let _ = stream.write_all(body);
            }
        }
    });
    (address, stop, server)
}

fn install_deck(view: &mut Workbench, deck: &str, cx: &mut Context<Workbench>) {
    let title = if deck == BOOK { "Main chapter" } else { "Appendix chapter" };
    let body = if deck == BOOK { QUOTE.to_owned() + "\n\nThe next observation is at dawn." }
        else { "The appendix has a separate body.".into() };
    let card = serde_json::from_value(serde_json::json!({
        "id": CARD, "kind": "expl", "title": title, "status": "",
        "path": "cards/shared/card.md", "body": body,
        "links": [], "backlinks": [], "files": [], "external": false,
    })).unwrap();
    view.on_event(ServerEvent::Workspace { tabs: vec![], deck: deck.into() }, cx);
    view.on_event(ServerEvent::Cards { deck: deck.into(), cards: vec![card], diagnostics: vec![] }, cx);
    view.on_event(ServerEvent::Document {
        title: title.into(), sections: vec![DocSection {
            title: title.into(), items: vec![DocItem::Card { id: CARD.into() }], prose: vec![], unmatched: false,
        }], macros: vec![], math_macros: vec![], references: None, paper: None,
    }, cx);
}

fn seed(runner: &Runner, address: SocketAddr, settings: &Path, cx: &mut AsyncApp) -> Result<()> {
    runner.update(cx, |view, _, cx| {
        let (out, _messages) = mpsc::channel();
        view.out = out.into();
        view.http = conn::HttpTarget::for_distribution_test(address);
        // These fixtures also cover the material pairing used by older servers.
        view.protocol = fuzukue_proto::STOP_THREAD_PROTOCOL;
        view.appearance.isolate_shot_settings(settings.to_owned());
        view.composer_markdown.drafts = None;
        view.workspaces.active = Some("book-workspace".into());
        view.on_event(ServerEvent::Threads { revision: 0,
            threads: [("observations", 2), ("planning", 1)].into_iter().map(|(id, updated)| {
                serde_json::from_value(serde_json::json!({"id": id, "title": id, "updated": updated})).unwrap()
            }).collect(),
        }, cx);
        view.on_event(ServerEvent::Artifacts {
            pdfs: vec![MAIN_PDF.into(), OTHER_PDF.into()], modified: Default::default(),
        }, cx);
        install_deck(view, SUPPLEMENT, cx);
    })?;
    runner.frame(cx)
}

async fn click(runner: &mut Runner, cx: &mut AsyncApp, id: &str) -> Result<()> {
    runner.step(Step::Click { id: Some(id.into()), x: None, y: None }, cx).await?;
    runner.frame(cx)
}

async fn read_card(runner: &mut Runner, cx: &mut AsyncApp, deck: &str) -> Result<()> {
    runner.update(cx, |view, _, cx| {
        if view.deck != deck { install_deck(view, deck, cx); }
    })?;
    runner.step(Step::WaitPaperCard { deck: deck.into(), card: CARD.into(), text: None }, cx).await
}

async fn wait_pdf(runner: &mut Runner, cx: &mut AsyncApp, path: &str, page: usize) -> Result<()> {
    runner.wait_for_with_context(cx, path, TIMEOUT_MS, |view, _, cx| {
        view.pdf.as_ref().is_some_and(|(loaded, pdf)| loaded == path
            && pdf.read(cx).page_ready(page)
            && pdf.read(cx).reading_position().is_some_and(|position| position.page == page))
    }).await
}

#[test]
fn material_tabs_share_positions_and_draft_across_screens_and_restart() {
    let (address, stop, server) = serve_documents();
    let scratch = tempfile::tempdir().unwrap();
    let (result, completed) = mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                let settings = scratch.path().join("settings.toml");
                seed(&runner, address, &settings, cx)?;
                click(&mut runner, cx, "chat-input").await?;
                runner.step(Step::Type { text: DRAFT.into() }, cx).await?;

                // Open a deck-qualified link and two same-named PDFs in one thread.
                runner.update(cx, |view, _, cx| view.open_card_link(format!("{SUPPLEMENT}#{CARD}"), cx))?;
                read_card(&mut runner, cx, SUPPLEMENT).await?;
                runner.update(cx, |view, window, cx| view.open_material_file(MAIN_PDF.into(), None, window, cx))?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 0).await?;
                runner.update(cx, |view, _, cx| {
                    let pdf = &view.pdf.as_ref().unwrap().1;
                    pdf.update(cx, |pdf, cx| {
                        pdf.set_zoom(1.2, cx);
                        pdf.go_to_page(1, cx);
                    });
                })?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;

                runner.update(cx, |view, window, cx| view.open_thread_artifact(OTHER_PDF.into(), window, cx))?;
                wait_pdf(&mut runner, cx, OTHER_PDF, 0).await?;
                click(&mut runner, cx, "material-open-1").await?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                assert_eq!(runner.update(cx, |view, _, cx| view.pdf.as_ref().unwrap().1.read(cx)
                    .reading_position().unwrap().zoom)?, Some(1.2));

                // The map identifies the originating deck even while another deck is loaded.
                runner.update(cx, |view, _, cx| {
                    let digest = format!("{:x}", Sha256::digest(&documents()[0].1));
                    view.receive_paper_pdf_map(BOOK.into(), MAIN_PDF.into(), digest, vec![
                        PdfCardRegion { page: 1, card: CARD.into(), proof: false, rect: [0.41, 0.24, 0.22, 0.04] },
                    ], true, cx);
                })?;
                runner.step(Step::ClickPdfCard { card: CARD.into(), ctrl: true }, cx).await?;
                read_card(&mut runner, cx, BOOK).await?;
                runner.step(Step::SelectCardText { card: CARD.into(), text: QUOTE.into() }, cx).await?;
                runner.step(Step::WaitElement { id: format!("quote-{CARD}") }, cx).await?;
                click(&mut runner, cx, &format!("quote-{CARD}")).await?;
                let draft = runner.update(cx, |view, _, cx| view.input.read(cx).value().to_string())?;
                assert_eq!(draft.trim_end(), format!(
                    "{DRAFT}\n\nMain chapter\n{}\n> {QUOTE}",
                    crate::materials::pdf_quote_location(MAIN_PDF, 1),
                ));

                click(&mut runner, cx, "return-source-pdf").await?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                click(&mut runner, cx, "material-close-1").await?;
                assert!(!runner.update(cx, |view, _, _| view.material_pdf_loaded(MAIN_PDF))?);
                runner.update(cx, |view, window, cx| view.activate_material(crate::materials::Material::pdf(MAIN_PDF), window, cx))?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                runner.update(cx, |view, window, cx| view.open_source_file(TEX.into(), Some(2..=2), window, cx))?;
                runner.step(Step::WaitElement { id: "source-editor".into() }, cx).await?;
                assert!(runner.update(cx, |view, window, _| view.tex_screen()
                    && window.shot_element_bounds("tex-chat-bar").is_some())?);
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                runner.update(cx, |view, window, cx| {
                    view.select_sidebar_thread("observations".into(), window, cx);
                    view.activate_material(crate::materials::Material::pdf(MAIN_PDF), window, cx);
                })?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                assert_eq!(runner.update(cx, |view, _, cx| view.input.read(cx).value().to_string())?, draft);

                runner.update(cx, |view, _, cx| view.select_thread("planning".into(), cx))?;
                runner.frame(cx)?;
                assert_eq!(runner.update(cx, |view, _, cx| view.input.read(cx).value().to_string())?, "");
                runner.update(cx, |view, _, cx| view.select_thread("observations".into(), cx))?;
                runner.frame(cx)?;
                assert_eq!(runner.update(cx, |view, _, cx| view.input.read(cx).value().to_string())?, draft);
                let (handle, view) = cx.update(|cx| open_workbench_at_size(cx, 650., 850.))?;
                runner.update(cx, |view, window, cx| {
                    view.flush_materials(cx);
                    view.flush_composer_drafts();
                    window.remove_window();
                })?;
                let saved: toml::Table = toml::from_str(&std::fs::read_to_string(settings.with_extension("state.toml"))?)?;
                let draft_state = &saved["composer_drafts"]["book-workspace"]["observations"];
                let anchor = &draft_state["card_quotes"][0]["anchor"];
                assert_eq!(anchor["deck"].as_str(), Some(BOOK));
                assert_eq!(anchor["card"].as_str(), Some(CARD));
                assert_eq!(anchor["source"]["text"].as_str(), Some(QUOTE));
                assert_eq!(anchor["pdf"]["path"].as_str(), Some(MAIN_PDF));
                assert_eq!(anchor["pdf"]["page"].as_integer(), Some(1));
                runner.handle = handle;
                runner.view = view;
                seed(&runner, address, &settings, cx)?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 1).await?;
                assert_eq!(runner.update(cx, |view, _, cx|
                    view.pdf.as_ref().unwrap().1.read(cx).reading_position().unwrap().zoom)?, Some(1.2));
                assert_eq!(runner.update(cx, |view, _, cx| view.input.read(cx).value().to_string())?, draft);
                assert!(runner.update(cx, |view, window, _| view.material_pdf_loaded(OTHER_PDF)
                    && window.shot_element_bounds("workbench-sidebar").is_none()
                    && window.shot_element_bounds("thread-header-title").is_none())?);
                runner.update(cx, |view, window, cx| view.activate_material(crate::materials::Material::tex(TEX), window, cx))?;
                runner.step(Step::WaitElement { id: "source-editor".into() }, cx).await?;
                assert_eq!(runner.update(cx, |view, _, cx| view.source.caret_for_test(cx).map(|(line, _)| line))?, Some(1));

                let (out, sent) = mpsc::channel();
                runner.update(cx, |view, _, _| view.out = out.into())?;
                runner.click_menu(cx, "menu-view", "menu-sidebar")?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-row-title-planning")?;
                runner.frame(cx)?;
                click(&mut runner, cx, "thread-materials-planning").await?;
                let listing = sent.try_iter().find_map(|message| match message {
                    ClientMsg::ListWorkspaceFiles { request, dir, documents: true, .. } if dir.is_empty() => Some(request),
                    _ => None,
                }).context("expected a thread material listing")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_list(listing, Ok(fuzukue_proto::FilePage { entries: vec![], truncated: false }), window, cx);
                })?;
                click(&mut runner, cx, "document-name").await?;
                runner.step(Step::Type { text: "field-notes".into() }, cx).await?;
                click(&mut runner, cx, "document-create").await?;
                let (request, name) = sent.try_iter().find_map(|message| match message {
                    ClientMsg::NewDocument { request, name } => Some((request, name)),
                    _ => None,
                }).context("expected a document creation request")?;
                assert_eq!(name, "field-notes");
                runner.update(cx, |view, window, cx| {
                    view.on_document_created(request, Ok("field-notes.md".into()), window, cx);
                })?;
                runner.step(Step::WaitElement { id: "source-editor".into() }, cx).await?;
                assert!(runner.update(cx, |view, _, _| {
                    view.active == "planning" && view.source.active_path() == Some("field-notes.md")
                })?);
                Ok(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    let _ = stop.send(());
    server.join().unwrap();
    completed.recv().unwrap().unwrap();
}

#[test]
fn manuscript_entries_pair_sources_and_send_the_selected_build() {
    let (address, stop, server) = serve_documents();
    let scratch = tempfile::tempdir().unwrap();
    let (result, completed) = mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                seed(&runner, address, &scratch.path().join("settings.toml"), cx)?;
                let (out, sent) = mpsc::channel();
                runner.update(cx, |view, _, cx| {
                    install_deck(view, BOOK, cx);
                    view.out = out.into();
                    let tab = serde_json::from_value(serde_json::json!({
                        "id": BOOK, "title": "Fixture", "summary": "", "status": "", "next": "",
                        "deck": BOOK, "kind": "paper", "notes": [], "lean": [], "related": [],
                        "papers": [{
                            "name": "Fixture", "refs": 0, "decks": [BOOK], "pdfs": [MAIN_PDF, OTHER_PDF],
                            "tex_entries": [
                                {"deck": BOOK, "tex": TEX, "pdf": MAIN_PDF},
                                {"deck": BOOK, "tex": OTHER_TEX, "pdf": OTHER_PDF}
                            ]
                        }]
                    })).unwrap();
                    view.on_event(ServerEvent::Workspace { tabs: vec![tab], deck: BOOK.into() }, cx);
                })?;
                runner.update(cx, |view, window, cx| view.open_source_file(TEX.into(), None, window, cx))?;
                wait_pdf(&mut runner, cx, MAIN_PDF, 0).await?;
                click(&mut runner, cx, "tex-card-toggle").await?;
                assert!(runner.update(cx, |view, window, _| view.document_cards_selected()
                    && window.shot_element_bounds("tex-chat-bar").is_some()
                    && view.tex_pdf_path() == Some(MAIN_PDF))?);
                click(&mut runner, cx, "tex-card-toggle").await?;
                runner.step(Step::WaitElement { id: "source-editor".into() }, cx).await?;
                runner.update(cx, |view, window, cx| view.open_source_file(OTHER_TEX.into(), None, window, cx))?;
                wait_pdf(&mut runner, cx, OTHER_PDF, 0).await?;
                runner.click_menu(cx, "menu-view", "menu-build-tex")?;
                assert!(sent.try_iter().any(|message| matches!(
                    message, ClientMsg::BuildPaper { deck, entry: Some(entry) }
                        if deck == BOOK && entry == "appendix.tex"
                )));
                click(&mut runner, cx, "tex-document-close").await?;
                assert!(runner.update(cx, |view, window, _| view.right == RightPane::None
                    && !view.source.has_open_path(OTHER_TEX)
                    && window.shot_element_bounds("paper-chat-column").is_some())?);
                Ok(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    let _ = stop.send(());
    server.join().unwrap();
    completed.recv().unwrap().unwrap();
}

#[test]
fn deck_folder_and_legacy_card_tabs_open_one_document_with_its_pdf() {
    use fuzukue_proto::{ClientMsg, FileEntry, FileKind, FilePage, TabView};

    let (address, stop, server) = serve_documents();
    let scratch = tempfile::tempdir().unwrap();
    let (result, completed) = mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench_at_size(cx, 1280., 900.).unwrap();
        cx.spawn(async move |cx| {
            let mut runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                seed(&runner, address, &scratch.path().join("settings.toml"), cx)?;
                let (out, messages) = mpsc::channel();
                let title = r"Bounds on $\ell^1$";
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    view.select_sidebar_thread("observations".into(), window, cx);
                    let tab: TabView = serde_json::from_value(serde_json::json!({
                        "id": SUPPLEMENT, "title": title, "summary": "", "status": "", "next": "",
                        "kind": "paper", "deck": SUPPLEMENT, "notes": [], "lean": [], "related": [],
                        "papers": [{"name": title, "refs": 0, "decks": [SUPPLEMENT], "pdfs": [OTHER_PDF]}],
                    })).unwrap();
                    view.tabs = vec![tab];
                    view.open_card_link(format!("{SUPPLEMENT}#{CARD}"), cx);
                    view.open_card_link(format!("{SUPPLEMENT}#another"), cx);
                    view.open_material_file(OTHER_PDF.into(), None, window, cx);
                    view.select_sidebar_thread("observations".into(), window, cx);
                })?;
                runner.frame(cx)?;
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("material-open-0").is_some())?);
                assert!(runner.update(cx, |_, window, _| window.shot_element_bounds("material-open-1").is_none())?);
                click(&mut runner, cx, "thread-materials-observations").await?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ListWorkspaceFiles { request, documents: true, .. } => Some(request),
                    _ => None,
                }).context("missing documents listing")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_list(request, Ok(FilePage { entries: vec![FileEntry {
                        path: SUPPLEMENT.into(), name: SUPPLEMENT.into(), kind: FileKind::Directory,
                        size: 0, modified_ms: None, document: Some(title.into()),
                    }], truncated: false }), window, cx);
                    cx.notify();
                })?;
                click(&mut runner, cx, "workspace-flyout-supplement").await?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ListWorkspaceFiles { request, dir, documents: true, .. } if dir == SUPPLEMENT => Some(request),
                    _ => None,
                }).context("missing deck contents listing")?;
                runner.update(cx, |view, window, cx| {
                    view.on_file_list(request, Ok(FilePage { entries: vec![FileEntry {
                        path: SUPPLEMENT.into(), name: title.into(), kind: FileKind::Directory,
                        size: 0, modified_ms: None, document: Some(title.into()),
                    }], truncated: false }), window, cx);
                    cx.notify();
                })?;
                click(&mut runner, cx, "workspace-flyout-document-supplement").await?;
                wait_pdf(&mut runner, cx, OTHER_PDF, 0).await?;
                assert!(runner.update(cx, |view, window, _| view.right == RightPane::Read
                    && view.document_cards_selected()
                    && window.shot_element_bounds("tex-chat-bar").is_some())?);
                assert_eq!(crate::materials::plain_document_title(title), "Bounds on ℓ¹");
                Ok(())
            }.await;
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    let _ = stop.send(());
    server.join().unwrap();
    completed.recv().unwrap().unwrap();
}

#[test]
fn manuscript_source_receives_external_changes_without_replacing_a_draft() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("section.tex");
    std::fs::write(&source, "An original observation.\n").unwrap();
    let served = source.clone();
    let (address, stop, server) = serve_files(move |path| {
        (path == "/editor/section.tex").then(|| std::fs::read(&served).ok()).flatten()
    });
    let (result, completed) = mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome: Result<()> = async {
                seed(&runner, address, &scratch.path().join("settings.toml"), cx)?;
                runner.update(cx, |view, window, cx| {
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.open_source_file("section.tex".into(), None, window, cx);
                })?;
                runner.wait_for(cx, "initial source", TIMEOUT_MS, |view, _| view.source.active_editor().is_some()).await?;
                let editor = runner.update(cx, |view, _, _| view.source.active_editor().unwrap().clone())?;
                let publish = |view: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
                    view.on_conn(crate::ConnEvent::Event(fuzukue_proto::Envelope {
                        workspace: view.workspaces.active.clone(), seq: 0,
                        event: ServerEvent::FileChanged { path: "section.tex".into() },
                    }), window, cx);
                };

                std::fs::write(&source, "An external observation.\n")?;
                runner.update(cx, publish)?;
                runner.wait_for_with_context(cx, "source watcher update", 1400, |_, _, cx| {
                    editor.read(cx).text().to_string() == "An external observation.\n"
                }).await?;

                runner.update(cx, |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.set_value("My unsaved observation.\n", window, cx));
                })?;
                std::fs::write(&source, "A second external observation.\n")?;
                runner.update(cx, publish)?;
                runner.wait_for(cx, "source conflict", 1400, |_, window| {
                    window.shot_element_bounds("source-reload").is_some()
                }).await?;
                assert_eq!(runner.update(cx, |_, _, cx| editor.read(cx).text().to_string())?, "My unsaved observation.\n");
                assert!(runner.update(cx, |view, _, _| view.source.material_dirty("section.tex"))?);
                Ok(())
            }.await;
            let _ = result.send(outcome);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    let _ = stop.send(());
    server.join().unwrap();
    completed.recv().unwrap().unwrap();
}
