use std::{fs, process::Command, sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use axum::{Extension, extract::ConnectInfo};
use futures_util::{SinkExt, StreamExt};
use fuzukue_proto::{
    ClientMsg, DECK_PAGE_BYTES, DIARY_PROTOCOL, Envelope, SOURCE_CARDS_PROTOCOL, ServerEvent,
    SourceCardKind, SourceCardStatus, SourceCardsChange, SourceCardsIssueKind, SourceCardsList,
    SourceCardsRows, SourceEdit, SourceSaveOutcome,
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
            if frame.is_text() {
                let env: Envelope = serde_json::from_str(frame.to_text()?)?;
                if matches(&env.event) {
                    if matches!(env.event, ServerEvent::SourceCards { .. }) {
                        assert!(frame.to_text()?.len() <= DECK_PAGE_BYTES);
                    }
                    return Ok(env.event);
                }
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
    ClientMsg::OpenSourceCards { request, path: "draft/main.tex".into(), root: None }
}

fn read(request: u64, generation: u64, list: SourceCardsList, offset: usize, limit: usize) -> ClientMsg {
    ClientMsg::ReadSourceCards { request, root: "draft/main.tex".into(), generation, list, offset, limit }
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
    assert!(!root.join(".tojihimo").exists());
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

    let map = root.join(".tojihimo/draft~/main.map");
    let patch = root.join(".tojihimo/draft~/main.patch");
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
    assert_eq!((reopened.generation, reopened.delta_from), (1, None));
    let SourceCardsRows::Index(units) = &index.rows else { panic!("{index:?}") };
    assert_eq!(&units[2], expected_put);
    assert_eq!(fs::read(&map)?, initial_map);
    assert_eq!(fs::read(&patch)?, saved_patch);
    restarted.abort();
    Ok(())
}
