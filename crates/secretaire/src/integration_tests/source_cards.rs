use std::{fs, process::Command, sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use axum::{Extension, extract::ConnectInfo};
use futures_util::{SinkExt, StreamExt};
use fuzukue_proto::{
    ClientMsg, DECK_PAGE_BYTES, DIARY_PROTOCOL, Envelope, SOURCE_CARDS_PREVIEW_PROTOCOL,
    SOURCE_CARDS_PROTOCOL, ServerEvent,
    SourceCardKind, SourceCardStatus, SourceCardsChange, SourceCardsIssueKind, SourceCardsList,
    SourceCardsPreviewRequest, SourceCardsRows, SourceEdit, SourceSaveOutcome,
};
use sha2::{Digest, Sha256};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

use super::{MemoryListener, TempProject, mcp_app};

fn start(project: &TempProject) -> Result<(mpsc::Sender<DuplexStream>, tokio::task::JoinHandle<()>)> {
    let (incoming, connections) = mpsc::channel(2);
    let access = crate::remote::Access::new(project.path(), Default::default())?;
    let peer = "127.0.0.1:1234".parse::<std::net::SocketAddr>()?;
    let router = crate::router(crate::App::fixture(mcp_app(project)), Arc::new(access))
        .layer(Extension(ConnectInfo(peer)));
    let server = tokio::spawn(async move {
        axum::serve(MemoryListener(connections), router).await.unwrap();
    });
    Ok((incoming, server))
}

async fn send(socket: &mut WebSocketStream<DuplexStream>, message: ClientMsg) -> Result<()> {
    socket.send(Message::Text(serde_json::to_string(&message)?.into())).await?;
    Ok(())
}

async fn next(
    socket: &mut WebSocketStream<DuplexStream>, matches: impl Fn(&ServerEvent) -> bool,
) -> Result<ServerEvent> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = socket.next().await.context("WebSocket closed")??;
            let decoded;
            let text = if frame.is_text() {
                frame.to_text()?
            } else if frame.is_binary() {
                let Some(json) = fuzukue_proto::decompress_source_cards(frame.into_data().as_ref())? else { continue };
                decoded = json;
                &decoded
            } else {
                continue;
            };
            let env: Envelope = serde_json::from_str(text)?;
            if matches(&env.event) {
                if matches!(env.event, ServerEvent::SourceCards { .. }) {
                    assert!(text.len() <= DECK_PAGE_BYTES);
                }
                return Ok(env.event);
            }
        }
    }).await?
}

async fn connect(incoming: &mpsc::Sender<DuplexStream>, protocol: u32) -> Result<WebSocketStream<DuplexStream>> {
    let (client, peer) = tokio::io::duplex(128 * 1024);
    incoming.send(peer).await?;
    let (mut socket, _) = client_async("ws://localhost/ws", client).await?;
    socket.send(Message::Text(serde_json::json!({
        "type": "hello", "protocol": protocol, "locale": "en"
    }).to_string().into())).await?;
    let welcome = next(&mut socket, |event| matches!(event, ServerEvent::Welcome { .. })).await?;
    assert!(matches!(welcome, ServerEvent::Welcome { protocol: agreed, .. } if agreed == protocol));
    Ok(socket)
}

fn open(request: u64) -> ClientMsg {
    ClientMsg::OpenSourceCards { request, path: "draft/main.tex".into(), root: None, preview: None }
}

#[tokio::test]
async fn manuscript_preview_revalidates_a_complete_cached_generation() -> Result<()> {
    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::create_dir(root.join("draft"))?;
    let paragraph = "A synthetic opening observation used to test manuscript preview paging.";
    let source = format!("\\documentclass{{article}}\n\\begin{{document}}\n{}\\end{{document}}\n",
        (0..24).map(|index| format!("{paragraph} Example {index}.\n\n")).collect::<String>());
    fs::write(root.join("draft/main.tex"), source)?;

    let preview = |request, generation| ClientMsg::OpenSourceCards {
        request, path: "draft/main.tex".into(), root: None,
        preview: Some(SourceCardsPreviewRequest { generation, include_bodies: generation.is_none(), bookmark: None }),
    };
    let (incoming, server) = start(&project)?;
    let mut client = connect(&incoming, SOURCE_CARDS_PREVIEW_PROTOCOL).await?;
    send(&mut client, preview(1, None)).await?;
    let opened = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?;
    let ServerEvent::SourceCards { summary: Some(first), page: Some(page), issue: None, .. } = opened else {
        panic!("{opened:?}");
    };
    assert_eq!((page.offset, page.next), (0, Some(16)));
    let SourceCardsRows::Preview { index, bodies } = &page.rows else { panic!("{page:?}") };
    assert_eq!((index.len(), bodies.len()), (16, 8));
    assert!(index.iter().zip(bodies).all(|(row, body)| row.key == body.key));
    assert!(bodies[0].text.contains(paragraph));

    let mut with_bookmark = connect(&incoming, fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL).await?;
    for (request, key, former_item, expected) in [
        (4, index[12].key.clone(), 0, 12),
        (5, "missing key".into(), 20, 20),
    ] {
        let mut message = preview(request, None);
        let ClientMsg::OpenSourceCards { preview: Some(preview), .. } = &mut message else { unreachable!() };
        preview.bookmark = Some(fuzukue_proto::SourceCardsBookmark { key, item: former_item });
        send(&mut with_bookmark, message).await?;
        let opened = next(&mut with_bookmark, |event| matches!(event, ServerEvent::SourceCards { request: Some(id), .. } if *id == request)).await?;
        let ServerEvent::SourceCards { page: Some(page), issue: None, .. } = opened else { panic!("{opened:?}") };
        assert_eq!(page.offset, expected);
        let SourceCardsRows::Preview { index, bodies } = &page.rows else { panic!("{page:?}") };
        assert_eq!(index[0].key, bodies[0].key);
        assert!(bodies[0].text.contains(&format!("Example {expected}.")));
    }

    drop(client);
    let mut client = connect(&incoming, SOURCE_CARDS_PREVIEW_PROTOCOL).await?;
    send(&mut client, preview(2, Some(first.generation))).await?;
    let reopened = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?;
    assert!(matches!(reopened, ServerEvent::SourceCards { summary: Some(summary), page: None, issue: None, .. }
        if summary.generation == first.generation && summary.math_macros.is_none() && summary.resources.is_none()));

    let mut legacy = connect(&incoming, SOURCE_CARDS_PROTOCOL).await?;
    send(&mut legacy, preview(3, Some(first.generation))).await?;
    let reopened = next(&mut legacy, |event| matches!(event, ServerEvent::SourceCards { request: Some(3), .. })).await?;
    assert!(matches!(reopened, ServerEvent::SourceCards { page: Some(page), issue: None, .. }
        if matches!(page.rows, SourceCardsRows::Index(_))));
    server.abort();
    Ok(())
}

fn read(request: u64, generation: u64, list: SourceCardsList, offset: usize, limit: usize) -> ClientMsg {
    ClientMsg::ReadSourceCards { request, root: "draft/main.tex".into(), generation, list, offset, limit }
}

#[tokio::test]
async fn switching_workspaces_opens_the_destination_manuscript_while_history_and_git_wait() -> Result<()> {
    let home = tempfile::tempdir()?;
    let first = home.path().join("first");
    let second = home.path().join("second");
    for (project, word) in [(&first, "First"), (&second, "Second")] {
        fs::create_dir_all(project.join("draft"))?;
        assert!(Command::new("git").args(["init", "--quiet"]).current_dir(project).status()?.success());
        fs::write(project.join("draft/main.tex"), format!(
            "\\documentclass{{article}}\n\\begin{{document}}\n{word} manuscript.\n\\end{{document}}\n"
        ))?;
    }
    let state = home.path().join("state");
    let registry = crate::App::new(home.path().into(), first, state.clone(), String::new(), None)?;
    let second_id = registry.register("~/second")?;
    let destination = registry.load(&second_id)?;
    let git_locked = destination.front.default_folder().git_lock.lock().await;
    let (held, wait_for_history_lock) = tokio::sync::oneshot::channel();
    let (release_history, release) = tokio::sync::oneshot::channel::<()>();
    let history = destination.history.clone();
    let history_locked = tokio::task::spawn_blocking(move || history.with_test_lock(|| {
        let _ = held.send(());
        let _ = release.blocking_recv();
    }));
    wait_for_history_lock.await?;
    let (incoming, connections) = mpsc::channel(1);
    let peer = "127.0.0.1:1234".parse::<std::net::SocketAddr>()?;
    let access = crate::remote::Access::new(&state, Default::default())?;
    let router = crate::router(registry, Arc::new(access)).layer(Extension(ConnectInfo(peer)));
    let server = tokio::spawn(async move { axum::serve(MemoryListener(connections), router).await });

    let mut client = connect(&incoming, fuzukue_proto::PROTOCOL_VERSION).await?;
    let preview = |request| ClientMsg::OpenSourceCards {
        request, path: "draft/main.tex".into(), root: Some("draft/main.tex".into()),
        preview: Some(SourceCardsPreviewRequest { generation: None, include_bodies: true, bookmark: None }),
    };
    let body = |event| match event {
        ServerEvent::SourceCards { page: Some(page), issue: None, .. } => match &page.rows {
            SourceCardsRows::Preview { bodies, .. } => bodies[0].text.clone(),
            rows => panic!("{rows:?}"),
        },
        event => panic!("{event:?}"),
    };
    send(&mut client, preview(1)).await?;
    assert!(body(next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?)
        .contains("First manuscript."));
    send(&mut client, ClientMsg::SwitchWorkspace { id: second_id.clone() }).await?;
    next(&mut client, |event| matches!(event, ServerEvent::WorkspaceSelected { id, .. } if id == &second_id)).await?;
    let scoped = |request| ClientMsg::InWorkspace { id: second_id.clone(), request: Box::new(request) };
    send(&mut client, scoped(ClientMsg::Git { id: 1, request: fuzukue_proto::GitRequest::Status })).await?;
    send(&mut client, scoped(preview(2))).await?;
    assert!(body(next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?)
        .contains("Second manuscript."));
    let _ = release_history.send(());
    history_locked.await?;
    drop(git_locked);
    next(&mut client, |event| matches!(event, ServerEvent::GitResult { id: 1, .. })).await?;
    server.abort();
    Ok(())
}

async fn assert_no_source_cards(socket: &mut WebSocketStream<DuplexStream>, request: u64) -> Result<()> {
    send(socket, ClientMsg::ResolveTex { request, path: "draft/main.tex".into(), root: None }).await?;
    let event = next(socket, |event| match event {
        ServerEvent::SourceCards { .. } => true,
        ServerEvent::TexResolved { request: reply, .. } => *reply == request,
        _ => false,
    }).await?;
    assert!(matches!(event, ServerEvent::TexResolved { .. }));
    Ok(())
}

#[tokio::test]
async fn source_cards_follow_a_legacy_clients_save_and_survive_server_restart() -> Result<()> {
    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::write(root.join("harness.toml"), "[build]\nauto = false\n")?;
    fs::create_dir(root.join("draft"))?;
    let old = "One included paragraph.\n";
    let edited = "One included revised paragraph.\n";
    fs::write(root.join("draft/part.txt"), old)?;
    fs::write(root.join("draft/main.tex"), r"\documentclass{article}
\newtheorem{theorem}{Theorem}
\begin{document}
\section{Introduction}
An opening paragraph.

\input{part.txt}

\begin{theorem}
A small result.
\end{theorem}
\end{document}
")?;

    let (incoming, server) = start(&project)?;
    let mut legacy = connect(&incoming, DIARY_PROTOCOL).await?;
    send(&mut legacy, open(1)).await?;
    assert_no_source_cards(&mut legacy, 2).await?;

    let mut modern = connect(&incoming, SOURCE_CARDS_PROTOCOL).await?;
    assert!(!root.join(".fuzukue/tojihimo").exists());
    send(&mut modern, open(3)).await?;
    let event = next(&mut modern, |event| matches!(event, ServerEvent::SourceCards { .. })).await?;
    let ServerEvent::SourceCards { request: Some(3), root: Some(name), summary: Some(first), page: Some(index), issue: None, .. } = event
        else { panic!("{event:?}") };
    assert_eq!(name, "draft/main.tex");
    assert_eq!((first.units, first.pending_count, first.delta_from), (4, 4, None));
    let SourceCardsRows::Index(units) = &index.rows else { panic!("{index:?}") };
    assert_eq!(units.iter().map(|unit| unit.kind).collect::<Vec<_>>(), [
        SourceCardKind::Heading, SourceCardKind::Paragraph, SourceCardKind::Paragraph, SourceCardKind::Theorem,
    ]);
    assert!(units.iter().all(|unit| unit.id.is_some() && unit.entry_key.is_some()
        && unit.statuses == [SourceCardStatus::Added]));
    assert_eq!(units[2].section_path[0].title.as_deref(), Some("Introduction"));
    let included_key = units[2].key.clone();

    send(&mut modern, read(7, first.generation, SourceCardsList::Bodies, 2, 1)).await?;
    let event = next(&mut modern, |event| matches!(event, ServerEvent::SourceCards { request: Some(7), .. })).await?;
    let ServerEvent::SourceCards { page: Some(body_page), issue: None, .. } = event else { panic!("{event:?}") };
    assert_eq!((body_page.offset, body_page.next), (2, Some(3)));
    let SourceCardsRows::Bodies(bodies) = &body_page.rows else { panic!("{body_page:?}") };
    assert_eq!(bodies[0].spans[0].path, "part.txt");
    assert_eq!(bodies[0].key, included_key);
    assert!(bodies[0].text.contains("One included paragraph."));

    let map = root.join(".fuzukue/tojihimo/draft~/main.map");
    let patch = root.join(".fuzukue/tojihimo/draft~/main.patch");
    let initial_map = fs::read(&map)?;
    let initial_patch = fs::read(&patch)?;

    send(&mut legacy, ClientMsg::SaveSource { request: 4, edit: SourceEdit {
        path: "draft/part.txt".into(),
        base_hash: format!("{:x}", Sha256::digest(old)),
        text: edited.into(),
        range: None,
    }}).await?;
    let saved = next(&mut legacy, |event| matches!(event, ServerEvent::SourceSaveResult { request: 4, .. })).await?;
    assert!(matches!(saved, ServerEvent::SourceSaveResult { outcome: SourceSaveOutcome::Saved { .. }, .. }));
    let event = next(&mut modern, |event| matches!(event, ServerEvent::SourceCards { .. })).await?;
    let ServerEvent::SourceCards { request: None, summary: Some(updated), page: Some(delta), issue: None, .. } = event
        else { panic!("{event:?}") };
    assert_eq!(updated.delta_from, Some(first.generation));
    assert_eq!(updated.generation, first.generation + 1);
    let SourceCardsRows::Changes(changes) = &delta.rows else { panic!("{delta:?}") };
    let expected_put = changes.iter().find_map(|change| match change {
        SourceCardsChange::Put { unit } => Some(unit),
        _ => None,
    }).unwrap();
    assert_eq!(expected_put.key, included_key);
    let bodies: Vec<_> = changes.iter().filter_map(|change| match change {
        SourceCardsChange::Body { body } => Some(body),
        _ => None,
    }).collect();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0].key, included_key);
    assert!(bodies[0].text.contains("One included revised paragraph."));
    let span = &bodies[0].spans[0];
    assert_eq!(&edited[span.range.start..span.range.end], bodies[0].text);
    send(&mut modern, read(8, first.generation, SourceCardsList::Index, 0, 1)).await?;
    let event = next(&mut modern, |event| matches!(event, ServerEvent::SourceCards { request: Some(8), .. })).await?;
    assert!(matches!(event, ServerEvent::SourceCards { page: None, issue: Some(issue), .. }
        if issue.kind == SourceCardsIssueKind::Stale));
    assert_ne!(fs::read(&patch)?, initial_patch);
    assert_eq!(fs::read(&map)?, initial_map);
    assert_no_source_cards(&mut legacy, 5).await?;
    assert!(!root.join("draft/build/main.pdf").exists());

    drop(modern);
    drop(legacy);
    server.abort();
    let _ = server.await;

    let saved_patch = fs::read(&patch)?;
    let (incoming, restarted) = start(&project)?;
    let mut modern = connect(&incoming, SOURCE_CARDS_PROTOCOL).await?;
    send(&mut modern, open(6)).await?;
    let event = next(&mut modern, |event| matches!(event, ServerEvent::SourceCards { .. })).await?;
    let ServerEvent::SourceCards { request: Some(6), summary: Some(reopened), page: Some(index), issue: None, .. } = event
        else { panic!("{event:?}") };
    assert_eq!((reopened.units, reopened.pending_count), (updated.units, updated.pending_count));
    assert_ne!(reopened.generation, updated.generation);
    assert_eq!(reopened.delta_from, None);
    let SourceCardsRows::Index(units) = &index.rows else { panic!("{index:?}") };
    assert_eq!(&units[2], expected_put);
    assert_eq!(fs::read(&map)?, initial_map);
    assert_eq!(fs::read(&patch)?, saved_patch);
    restarted.abort();
    Ok(())
}

#[tokio::test]
async fn source_card_drafts_keep_their_original_quote_after_a_save() -> Result<()> {
    use fuzukue_proto::{
        SOURCE_CARD_COMMENTS_PROTOCOL, SourceCardAnchor, SourceCardAnchorLocation,
        SourceCardAnchorPart, SourceCardAnchorStatus, SourceCardDraftIssue, SourceCardDraftOp, SourceRange,
    };

    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::write(root.join("harness.toml"), "[build]\nauto = false\n")?;
    fs::create_dir(root.join("draft"))?;
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{../formula}\n\\end{document}\n";
    let before = "A precise formula $x^2$ in the text.\n";
    let after = before.replace("x^2", "y^3");
    fs::write(root.join("draft/main.tex"), main)?;
    fs::write(root.join("formula.tex"), before)?;

    let (incoming, server) = start(&project)?;
    let mut client = connect(&incoming, SOURCE_CARD_COMMENTS_PROTOCOL).await?;
    send(&mut client, open(1)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?;
    let ServerEvent::SourceCards { summary: Some(summary), page: Some(index), issue: None, .. } = event
        else { panic!("{event:?}") };
    let SourceCardsRows::Index(rows) = &index.rows else { panic!("{index:?}") };
    assert_eq!(rows.len(), 1);
    let row = &rows[0];

    send(&mut client, read(2, summary.generation, SourceCardsList::Bodies, 0, 1)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?;
    let ServerEvent::SourceCards { page: Some(body), .. } = event else { panic!("{event:?}") };
    let SourceCardsRows::Bodies(bodies) = &body.rows else { panic!("{body:?}") };
    assert_eq!(bodies[0].spans[0].path, "../formula.tex");
    assert_eq!(row.first_span.as_ref(), bodies[0].spans.first());
    let quote = "$x^2$";
    let offset = bodies[0].text.find(quote).unwrap();
    let part = SourceCardAnchorPart {
        unit: row.id.clone().unwrap(), revision: row.revision.clone(),
        range: SourceRange { start: offset, end: offset + quote.len() },
    };
    let anchor = SourceCardAnchor {
        location: SourceCardAnchorLocation::Single(part.clone()), quote: quote.into(),
    };
    let drafts = |request, op| ClientMsg::SourceCardDrafts {
        request, root: "draft/main.tex".into(), thread: String::new(), op,
    };
    let mut bad = anchor.clone();
    let mut invalid_part = part;
    invalid_part.range.start += 1;
    bad.location = SourceCardAnchorLocation::Single(invalid_part);
    send(&mut client, drafts(3, SourceCardDraftOp::Add {
        generation: summary.generation, anchor: bad, text: "Check the exponent.".into(),
    })).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCardDrafts { request: 3, .. })).await?;
    assert!(matches!(event, ServerEvent::SourceCardDrafts { result: Err(SourceCardDraftIssue::Invalid), .. }));

    send(&mut client, drafts(4, SourceCardDraftOp::Add {
        generation: summary.generation, anchor: anchor.clone(), text: "Check the exponent.".into(),
    })).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCardDrafts { request: 4, .. })).await?;
    let ServerEvent::SourceCardDrafts { result: Ok(added), .. } = event else { panic!("{event:?}") };
    assert_eq!(added[0].status, SourceCardAnchorStatus::Current);
    assert_eq!(fs::read_to_string(root.join("draft/main.tex"))?, main);
    assert_eq!(fs::read_to_string(root.join("formula.tex"))?, before);
    assert!(root.join("draft/.fuzukue/main.tex.source-comments.json").is_file());

    send(&mut client, ClientMsg::SaveSource { request: 5, edit: SourceEdit {
        path: "formula.tex".into(), base_hash: format!("{:x}", Sha256::digest(before)),
        text: after, range: None,
    }}).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    let ServerEvent::SourceCards { summary: Some(current), issue: None, .. } = event else { panic!("{event:?}") };
    assert!(current.generation > summary.generation);
    send(&mut client, drafts(6, SourceCardDraftOp::Load)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCardDrafts { request: 6, .. })).await?;
    let ServerEvent::SourceCardDrafts { result: Ok(stored), .. } = event else { panic!("{event:?}") };
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].anchor, anchor);
    assert_ne!(stored[0].status, SourceCardAnchorStatus::Current);

    send(&mut client, drafts(7, SourceCardDraftOp::Send { expected: stored.clone() })).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCardDrafts { request: 7, .. })).await?;
    assert!(matches!(event, ServerEvent::SourceCardDrafts { result: Err(SourceCardDraftIssue::NoThread), .. }));
    server.abort();
    Ok(())
}

#[tokio::test]
async fn source_card_drafts_validate_and_reload_cross_unit_ranges() -> Result<()> {
    use fuzukue_proto::{
        SIDEBAR_ROWS_PROTOCOL, SOURCE_CARD_SPAN_COMMENTS_PROTOCOL, SourceCardAnchor,
        SourceCardAnchorLocation, SourceCardAnchorPart, SourceCardAnchorStatus,
        SourceCardDraft, SourceCardDraftIssue, SourceCardDraftOp, SourceRange,
    };

    async fn draft(
        client: &mut WebSocketStream<DuplexStream>, request: u64, op: SourceCardDraftOp,
    ) -> Result<Result<Vec<SourceCardDraft>, SourceCardDraftIssue>> {
        send(client, ClientMsg::SourceCardDrafts {
            request, root: "draft/main.tex".into(), thread: String::new(), op,
        }).await?;
        let event = next(client, |event| matches!(event,
            ServerEvent::SourceCardDrafts { request: id, .. } if *id == request)).await?;
        let ServerEvent::SourceCardDrafts { result, .. } = event else { unreachable!() };
        Ok(result)
    }

    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::write(root.join("harness.toml"), "[build]\nauto = false\n")?;
    fs::create_dir(root.join("draft"))?;
    let main = r"\documentclass{article}
\newtheorem{theorem}{Theorem}
\begin{document}
First paragraph あ before the theorem.

\input{middle}

Final paragraph after Theorem \ref{thm:span}.
\end{document}
";
    let middle = "\\begin{theorem}\\label{thm:span}\nA numbered unit contains $x^2$.\n\\end{theorem}\n";
    fs::write(root.join("draft/main.tex"), main)?;
    fs::write(root.join("draft/middle.tex"), middle)?;
    let (incoming, server) = start(&project)?;
    let mut client = connect(&incoming, SOURCE_CARD_SPAN_COMMENTS_PROTOCOL).await?;
    send(&mut client, open(1)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?;
    let ServerEvent::SourceCards { summary: Some(summary), page: Some(index), issue: None, .. } = event
        else { panic!("{event:?}") };
    let SourceCardsRows::Index(rows) = &index.rows else { panic!("{index:?}") };
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].kind, SourceCardKind::Theorem);
    assert!(rows[1].numbers.iter().any(|(_, label)| label == "1"));
    assert!(rows[2].numbers.iter().any(|(_, label)| label == "1"));
    send(&mut client, read(2, summary.generation, SourceCardsList::Bodies, 0, 3)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?;
    let ServerEvent::SourceCards { page: Some(page), .. } = event else { panic!("{event:?}") };
    let SourceCardsRows::Bodies(bodies) = &page.rows else { panic!("{page:?}") };

    let make_part = |index: usize, start, end| SourceCardAnchorPart {
        unit: rows[index].id.clone().unwrap(), revision: rows[index].revision.clone(),
        range: SourceRange { start, end },
    };
    let first = &bodies[0].text;
    let last = &bodies[2].text;
    let parts = vec![
        make_part(0, first.find('あ').unwrap(), first.len()),
        make_part(1, 0, bodies[1].text.len()),
        make_part(2, 0, last.find('}').unwrap() + 1),
    ];
    let quote = parts.iter().zip(bodies).map(|(part, body)| {
        &body.text[part.range.start..part.range.end]
    }).collect::<Vec<_>>().join("\n\n");
    let anchor = SourceCardAnchor {
        location: SourceCardAnchorLocation::Span { parts: parts.clone() }, quote,
    };
    let add = |anchor| SourceCardDraftOp::Add {
        generation: summary.generation, anchor, text: "Check the transition.".into(),
    };

    // Read a draft written in the original flat format, with the default status.
    let path = root.join("draft/.fuzukue/main.tex.source-comments.json");
    fs::create_dir(path.parent().unwrap())?;
    fs::write(&path, serde_json::to_vec(&serde_json::json!({
        "": [{
            "id": "old", "text": "Earlier comment",
            "anchor": {
                "unit": parts[0].unit,
                "revision": parts[0].revision,
                "range": { "start": 0, "end": 5 },
                "quote": "First",
            },
        }],
    }))?)?;

    let mut legacy = connect(&incoming, SIDEBAR_ROWS_PROTOCOL).await?;
    send(&mut legacy, open(3)).await?;
    next(&mut legacy, |event| matches!(event, ServerEvent::SourceCards { request: Some(3), .. })).await?;
    assert_eq!(draft(&mut legacy, 4, add(anchor.clone())).await?, Err(SourceCardDraftIssue::Unavailable));

    let mut skipped = anchor.clone();
    skipped.location = SourceCardAnchorLocation::Span { parts: vec![parts[0].clone(), parts[2].clone()] };
    assert_eq!(draft(&mut client, 5, add(skipped)).await?, Err(SourceCardDraftIssue::Invalid));
    let mut invalid = anchor.clone();
    invalid.quote.push('!');
    assert_eq!(draft(&mut client, 6, add(invalid)).await?, Err(SourceCardDraftIssue::Invalid));
    let mut invalid = anchor.clone();
    let mut split = parts.clone();
    split[0].range.start += 1;
    invalid.location = SourceCardAnchorLocation::Span { parts: split };
    assert_eq!(draft(&mut client, 7, add(invalid)).await?, Err(SourceCardDraftIssue::Invalid));

    let saved = draft(&mut client, 8, add(anchor.clone())).await?.unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].anchor.quote, "First");
    assert_eq!(saved[1].anchor, anchor);
    assert!(saved.iter().all(|item| item.status == SourceCardAnchorStatus::Current));

    let legacy_drafts = draft(&mut legacy, 9, SourceCardDraftOp::Load).await?.unwrap();
    assert_eq!(legacy_drafts, saved[..1]);
    assert_eq!(draft(&mut legacy, 10, SourceCardDraftOp::Delete {
        id: saved[1].id.clone(), previous: saved[1].text.clone(),
    }).await?, Err(SourceCardDraftIssue::Conflict));
    assert_eq!(draft(&mut legacy, 11, SourceCardDraftOp::Edit {
        id: "old".into(), previous: "Earlier comment".into(), text: "Edited by the older client.".into(),
    }).await?.unwrap().len(), 1);

    drop(client);
    let mut client = connect(&incoming, SOURCE_CARD_SPAN_COMMENTS_PROTOCOL).await?;
    send(&mut client, open(12)).await?;
    next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(12), .. })).await?;
    let restored = draft(&mut client, 13, SourceCardDraftOp::Load).await?.unwrap();
    assert_eq!(restored[0].text, "Edited by the older client.");
    assert_eq!(restored[1], saved[1]);

    // A change limited to the middle unit invalidates the entire span.
    send(&mut client, ClientMsg::SaveSource { request: 14, edit: SourceEdit {
        path: "draft/middle.tex".into(), base_hash: format!("{:x}", Sha256::digest(middle)),
        text: middle.replace("x^2", "y^3"), range: None,
    }}).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    let ServerEvent::SourceCards { summary: Some(current), issue: None, .. } = event else { panic!("{event:?}") };
    assert!(current.generation > summary.generation);
    // The filesystem watcher can start a second scan for the same editor save.
    // Wait for the unchanged single-unit draft to be verified again.
    let reanchored = tokio::time::timeout(Duration::from_secs(10), async {
        let mut request = 15;
        loop {
            let stale = draft(&mut client, request, SourceCardDraftOp::Load).await?.unwrap();
            request += 1;
            assert_eq!(stale[1].anchor, anchor);
            assert_eq!(stale[1].status, SourceCardAnchorStatus::NeedsCheck);
            if stale[0].status == SourceCardAnchorStatus::Current {
                let result = draft(&mut client, request, SourceCardDraftOp::Reanchor {
                    id: stale[1].id.clone(), previous: anchor.clone(), generation: current.generation,
                    anchor: stale[0].anchor.clone(),
                }).await?;
                match result {
                    Ok(items) => return Ok::<_, anyhow::Error>(items),
                    Err(SourceCardDraftIssue::Stale) => request += 1,
                    Err(issue) => panic!("reanchor failed: {issue:?}"),
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await??;
    assert_eq!(reanchored[1].status, SourceCardAnchorStatus::Current);
    assert_eq!(reanchored[1].anchor.quote, "First");
    server.abort();
    Ok(())
}

#[tokio::test]
async fn source_cards_send_root_macros_and_reload_external_dependencies() -> Result<()> {
    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::write(root.join("harness.toml"), "[build]\nauto = false\n")?;
    fs::create_dir(root.join("draft"))?;
    fs::write(root.join("draft/main.tex"), r"\documentclass{article}
\newcommand{\First}{x}
\usepackage[option]{system-package, local}
\input{../shared}
\providecommand{\First}{ignored}
\begin{document}
\newcommand{\Body}[2][n]{#1^#2}

The value $\First+\Outer{\Body{2}}+\Included$ is synthetic.
\include{part}
\end{document}
\newcommand{\AfterDocument}{ignored}
")?;
    fs::write(root.join("draft/part.tex"), r"\newcommand{\Included}{7}

A second paragraph with $\Included$.
")?;
    fs::write(root.join("draft/local.sty"), r"\RequirePackage{helper}
\renewcommand*{\First}{\Platform}
\DeclareMathOperator{\Lip}{Lip}
\DeclareMathOperator{\Bound1}{Bound}
\DeclareMathOperator*{\Ext}{Ext}
")?;
    fs::write(root.join("draft/helper.sty"), r"\providecommand{\Platform}{y}")?;
    fs::write(root.join("shared.tex"), r"
% \newcommand{\Commented}{ignored}
\def\Outer#1{\Lip(#1)}
\def\Unsupported#1,#2{#1}
\DeclarePairedDelimiter{\Abs}{\lvert}{\rvert}
\NewDocumentCommand{\Prose}{s O{sample} +m}{\IfBooleanTF{#1}{\emph{#2}}{#2} #3}
")?;

    let (incoming, server) = start(&project)?;
    let mut client = connect(&incoming, SOURCE_CARDS_PROTOCOL).await?;
    send(&mut client, open(1)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?;
    let ServerEvent::SourceCards { summary: Some(first), issue: None, .. } = event else { panic!("{event:?}") };
    let macros = first.math_macros.as_deref().unwrap();
    let find = |name| macros.iter().find(|definition| definition.name == name).unwrap();
    assert_eq!(find("First").body, r"\Platform");
    assert_eq!(find("Outer").body, r"\Lip(#1)");
    assert_eq!(find("Lip").body, r"\operatorname{Lip}");
    assert_eq!(find("Bound1").body, r"\operatorname{Bound}");
    let view_macros = fuzukue_view::MathMacros::new(macros);
    assert_eq!(view_macros.expand_math(r"\Bound1(x)+\Bound 1(y)"),
        r"\operatorname{Bound}(x)+\operatorname{Bound}(y)");
    assert_eq!(find("Ext").body, r"\operatorname*{Ext}");
    assert_eq!(find("Included").body, "7");
    assert_eq!(find("Body").arguments, 2);
    assert_eq!(find("Abs").parameters.len(), 3);
    assert_eq!(find("Prose").parameters.len(), 3);
    assert!(macros.iter().all(|definition| !matches!(
        definition.name.as_str(), "Commented" | "Unsupported" | "AfterDocument"
    )));
    assert_eq!(first.diagnostics, 0);

    send(&mut client, read(2, first.generation, SourceCardsList::Bodies, 0, 1)).await?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?;
    assert!(matches!(event, ServerEvent::SourceCards { summary: Some(summary), issue: None, .. }
        if summary.math_macros.is_none()));

    let temporary = root.join("draft/helper.tmp");
    fs::write(&temporary, r"\providecommand{\Platform}{z}")?;
    fs::rename(temporary, root.join("draft/helper.sty"))?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    let ServerEvent::SourceCards { summary: Some(next_summary), issue: None, .. } = event else { panic!("{event:?}") };
    assert_eq!(next_summary.delta_from, Some(first.generation));
    assert_eq!(next_summary.delta_count, 0);
    assert!(next_summary.math_macros.unwrap().iter().any(|definition| {
        definition.name == "Platform" && definition.body == "z"
    }));

    fs::write(root.join("shared.tex"), r"\def\Outer#1{#1!}")?;
    let event = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    let ServerEvent::SourceCards { summary: Some(last), issue: None, .. } = event else { panic!("{event:?}") };
    assert_eq!(last.delta_from, Some(next_summary.generation));
    assert!(last.math_macros.unwrap().iter().any(|definition| {
        definition.name == "Outer" && definition.body == "#1!"
    }));
    server.abort();
    Ok(())
}

#[tokio::test]
async fn source_card_watcher_keeps_the_snapshot_on_a_missing_input_and_recovers() -> Result<()> {
    let project = TempProject::new()?;
    let root = project.path();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(root).status()?.success());
    fs::create_dir_all(root.join("draft"))?;
    fs::create_dir_all(root.join("shared"))?;
    let part = root.join("shared/part.tex");
    fs::write(&part, "The original observation.")?;
    fs::write(root.join("draft/main.tex"), r"\documentclass{article}
\begin{document}
\input{../shared/part}
\end{document}
")?;

    let (incoming, server) = start(&project)?;
    let mut client = connect(&incoming, SOURCE_CARDS_PROTOCOL).await?;
    send(&mut client, open(1)).await?;
    let original = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(1), .. })).await?;
    let ServerEvent::SourceCards { summary: Some(original), issue: None, .. } = original else { panic!("{original:?}") };

    let map = root.join(".fuzukue/tojihimo/draft~/main.map");
    let patch = root.join(".fuzukue/tojihimo/draft~/main.patch");
    let before = (fs::metadata(&map)?.modified()?, fs::metadata(&patch)?.modified()?);
    send(&mut client, ClientMsg::OpenSourceCards {
        request: 2, path: "draft/main.tex".into(), root: Some("draft/main.tex".into()), preview: None,
    }).await?;
    let reopened = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: Some(2), .. })).await?;
    assert!(matches!(reopened, ServerEvent::SourceCards { summary: Some(summary), issue: None, .. }
        if summary.generation == original.generation));
    assert_eq!(before, (fs::metadata(&map)?.modified()?, fs::metadata(&patch)?.modified()?));

    fs::remove_file(&part)?;
    let changed = next(&mut client, |event| matches!(event, ServerEvent::FileChanged { path } if path == "shared/part.tex")).await?;
    assert!(matches!(changed, ServerEvent::FileChanged { .. }));
    let failure = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    assert!(matches!(failure, ServerEvent::SourceCards { summary: Some(summary), issue: Some(_), .. }
        if summary.generation == original.generation));

    let replacement = part.with_extension("tmp");
    fs::write(&replacement, "The replacement observation.")?;
    fs::rename(replacement, part)?;
    let changed = next(&mut client, |event| matches!(event, ServerEvent::FileChanged { path } if path == "shared/part.tex")).await?;
    assert!(matches!(changed, ServerEvent::FileChanged { .. }));
    let recovered = next(&mut client, |event| matches!(event, ServerEvent::SourceCards { request: None, .. })).await?;
    let ServerEvent::SourceCards { summary: Some(summary), page: Some(page), issue: None, .. } = recovered
        else { panic!("{recovered:?}") };
    assert_eq!(summary.delta_from, Some(original.generation));
    let SourceCardsRows::Changes(delta) = &page.rows else { panic!("{page:?}") };
    assert!(delta.iter().any(|change| matches!(change, SourceCardsChange::Body { body }
        if body.text.contains("replacement"))));

    // Both canonical files are watched without broadcasting private paths.
    for path in [&map, &patch] {
        let mut contents = fs::read(path)?;
        let temporary = path.with_extension("external");
        fs::write(&temporary, b"invalid JSON")?;
        fs::rename(&temporary, path)?;
        let failure = next(&mut client, |event| match event {
            ServerEvent::SourceCards { request: None, issue: Some(issue), .. } =>
                issue.kind == SourceCardsIssueKind::InvalidState,
            ServerEvent::FileChanged { path } => path.starts_with(".fuzukue/"),
            _ => false,
        }).await?;
        assert!(matches!(failure, ServerEvent::SourceCards { summary: Some(previous), .. }
            if previous.generation == summary.generation));

        // Change the length as well as the mtime so this is seen as an external write.
        contents.push(b'\n');
        fs::write(&temporary, contents)?;
        fs::rename(&temporary, path)?;
        let recovered = next(&mut client, |event| match event {
            ServerEvent::SourceCards { request: None, issue: None, .. } => true,
            ServerEvent::FileChanged { path } => path.starts_with(".fuzukue/"),
            _ => false,
        }).await?;
        assert!(matches!(recovered, ServerEvent::SourceCards { summary: Some(previous), .. }
            if previous.generation == summary.generation));
    }
    server.abort();
    Ok(())
}
