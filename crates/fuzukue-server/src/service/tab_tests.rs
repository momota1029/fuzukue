use super::{document_tests::fixture, *};
use serde_json::json;
use tokio::{io::DuplexStream, time::timeout};

async fn connection(server: &Arc<Server>, request: Value) -> Result<BufReader<DuplexStream>> {
    let (mut client, server_io) = tokio::io::duplex(4096);
    let server = Arc::clone(server);
    tokio::spawn(async move {
        let (input, output) = tokio::io::split(server_io);
        server.client(input, output).await.unwrap();
    });
    let mut request = serde_json::to_vec(&request)?;
    request.push(b'\n');
    client.write_all(&request).await?;
    Ok(BufReader::new(client))
}

async fn frame(stream: &mut BufReader<DuplexStream>) -> Result<Option<Value>> {
    let mut line = String::new();
    if timeout(Duration::from_secs(3), stream.read_line(&mut line)).await?? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&line)?))
}

async fn rpc(server: &Arc<Server>, request: Value) -> Result<Value> {
    frame(&mut connection(server, request).await?)
        .await?
        .context("Missing response")
}

async fn open(server: &Arc<Server>, target: &Value, key: &str) -> Result<Value> {
    let response = rpc(
        server,
        json!({
            "op": "open_editor_tab", "target": target, "client_request_id": key,
        }),
    )
    .await?;
    assert_eq!(response["type"], "editor_tab_changed");
    Ok(response["tab"].clone())
}

async fn close(server: &Arc<Server>, tab: &Value, key: &str) -> Result<Value> {
    rpc(
        server,
        json!({
            "op": "close_editor_tab", "tab": tab, "client_request_id": key,
        }),
    )
    .await
}

async fn restore(server: &Arc<Server>, key: &str) -> Result<Value> {
    let response = rpc(
        server,
        json!({
            "op": "restore_editor_tab", "client_request_id": key,
        }),
    )
    .await?;
    assert_eq!(response["type"], "editor_tab_changed");
    Ok(response["tab"].clone())
}

async fn document(server: &Arc<Server>, thread: &str) -> Result<Value> {
    let response = rpc(server, json!({
        "op": "register_document",
        "locator": {"toryo_id": "fixture-pc", "root_id": "fixture-root", "relative_path": "existing.md"},
        "display_name": "existing.md", "origin_thread_id": thread,
    })).await?;
    assert_eq!(response["type"], "document");
    Ok(response["document"]["id"].clone())
}

async fn is_archived(server: &Arc<Server>, document: &Value) -> Result<bool> {
    rpc(
        server,
        json!({"op": "get_document", "document_id": document}),
    )
    .await?["document"]["parent"]["archived"]
        .as_bool()
        .context("Missing parent archive state")
}

fn completed() -> EventBody {
    EventBody::TurnFinished {
        outcome: "completed".into(),
    }
}

#[tokio::test]
async fn editor_tab_restart_and_repeated_requests_preserve_identity_history_and_contents()
-> Result<()> {
    let home = tempfile::tempdir()?;
    let file = home.path().join("existing.md");
    std::fs::write(&file, "fixture content")?;
    let (thread, conversation_target, document_id, conversation_tab, document_tab);
    {
        let server = Arc::new(fixture(home.path())?);
        thread = server.store.create("A searchable conversation")?.id;
        conversation_target = json!({"type": "conversation", "thread_id": thread});
        document_id = document(&server, &thread).await?;
        let document_target = json!({"type": "document", "document_id": document_id});

        conversation_tab = open(&server, &conversation_target, "open-conversation").await?;
        document_tab = open(&server, &document_target, "open-document").await?;
        assert_eq!(
            open(&server, &document_target, "open-document-again").await?,
            document_tab
        );
        server
            .store
            .admit(&thread, "message", "Keep this in history")?;
        let turn = server
            .store
            .active_turn(&thread)?
            .context("Missing fixture turn")?;
        server.checkpoint(&turn, None, None, &[completed()])?;

        assert_eq!(
            close(&server, &conversation_tab, "close-conversation").await?["tab"],
            conversation_tab
        );
        assert_eq!(
            close(&server, &document_tab, "close-document").await?["tab"],
            document_tab
        );
        assert_eq!(
            close(&server, &conversation_tab, "duplicate-close").await?["tab"],
            conversation_tab
        );
        assert!(is_archived(&server, &document_id).await?);
    }

    let server = Arc::new(fixture(home.path())?);
    assert_eq!(
        rpc(&server, json!({"op": "list_editor_tabs"})).await?["tabs"],
        json!([])
    );
    let threads = rpc(&server, json!({"op": "list_threads"})).await?;
    assert_eq!(threads["threads"][0]["id"], thread);

    let (restored_doc, repeated) = tokio::join!(
        restore(&server, "restore-document"),
        restore(&server, "restore-document"),
    );
    let restored_doc = restored_doc?;
    assert_eq!(restored_doc, repeated?);
    assert_eq!(restored_doc["target"], document_tab["target"]);
    assert_eq!(restored_doc["generation"], 2);
    let restored_conversation = restore(&server, "restore-conversation").await?;
    assert_eq!(restored_conversation["target"], conversation_tab["target"]);
    assert_eq!(restored_conversation["generation"], 2);
    assert!(!is_archived(&server, &document_id).await?);
    assert_eq!(restore(&server, "restore-document").await?, restored_doc);
    assert_eq!(
        close(&server, &document_tab, "close-document").await?["tab"],
        document_tab
    );
    assert_eq!(
        close(&server, &document_tab, "late-close").await?["code"],
        "tab_closed"
    );
    assert_eq!(
        close(&server, &restored_doc, "restore-document").await?["code"],
        "conflict"
    );

    // Explicit reopen removes the closed entry. Replaying an empty restore cannot pop a later close.
    assert!(restore(&server, "empty").await?.is_null());
    close(&server, &restored_conversation, "close-again").await?;
    assert!(restore(&server, "empty").await?.is_null());
    let explicitly_reopened = open(&server, &conversation_target, "open-again").await?;
    assert_eq!(explicitly_reopened["generation"], 3);
    assert!(restore(&server, "empty-again").await?.is_null());
    assert_eq!(
        rpc(&server, json!({"op": "list_editor_tabs"})).await?["tabs"],
        json!([explicitly_reopened, restored_doc]),
    );
    let history = rpc(&server, json!({"op": "get_thread", "thread_id": thread})).await?;
    assert_eq!(
        history["thread"]["events"][0]["text"],
        "Keep this in history"
    );
    let registered = rpc(
        &server,
        json!({"op": "get_document", "document_id": document_id}),
    )
    .await?;
    let path = registered["document"]["locator"]["relative_path"]
        .as_str()
        .context("Missing fixture locator")?;
    assert_eq!(
        std::fs::read_to_string(home.path().join(path))?,
        "fixture content"
    );
    Ok(())
}

#[tokio::test]
async fn editor_tab_close_keeps_work_and_delivers_report_across_reopen() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Working thread")?.id;
    let tab = open(
        &server,
        &json!({"type": "conversation", "thread_id": thread}),
        "open",
    )
    .await?;
    let document = document(&server, &thread).await?;
    server.store.admit(&thread, "message", "Produce a result")?;
    let turn = server
        .store
        .active_turn(&thread)?
        .context("Missing active desk turn")?;
    let (worker, _) = server.store.delegate(
        &thread,
        "fixture",
        &json!({"instruction": "Produce a result"}),
        1,
    )?;
    let job = server
        .store
        .active_workers()?
        .pop()
        .context("Missing active worker")?;

    let mut view = connection(
        &server,
        json!({
            "op": "subscribe_editor_tab", "tab": tab, "thread_id": thread, "after": 0,
        }),
    )
    .await?;
    assert_eq!(
        frame(&mut view).await?.unwrap()["event"]["type"],
        "user_message"
    );
    assert_eq!(
        frame(&mut view).await?.unwrap()["event"]["type"],
        "worker_status"
    );
    let mut report = connection(
        &server,
        json!({
            "op": "subscribe", "thread_id": thread, "after": 2,
        }),
    )
    .await?;
    close(&server, &tab, "close").await?;
    assert!(frame(&mut view).await?.is_none());
    assert!(is_archived(&server, &document).await?);
    assert!(!server.store.cancel_requested(&turn)?);
    assert!(!server.store.worker_cancelled(&worker)?);

    let reopened = restore(&server, "restore-running").await?;
    assert_eq!(reopened["target"], tab["target"]);
    let mut restored_view = connection(
        &server,
        json!({
            "op": "subscribe_editor_tab", "tab": reopened, "thread_id": thread, "after": 2,
        }),
    )
    .await?;
    server.checkpoint(&turn, None, None, &[completed()])?;
    assert_eq!(
        frame(&mut restored_view).await?.unwrap()["event"]["type"],
        "turn_finished"
    );
    close(&server, &reopened, "close-again").await?;
    assert!(frame(&mut restored_view).await?.is_none());

    server.store.finish_worker(
        &job,
        "completed",
        "The work is saved.",
        Some(("fixture-host", "fixture-result")),
        None,
    )?;
    assert!(server.store.admit_external_events()?);
    let report_turn = server
        .store
        .active_turn(&thread)?
        .context("Missing reporting turn")?;
    server.checkpoint(
        &report_turn,
        None,
        None,
        &[
            EventBody::ReplyDelta {
                text: "The work is saved.".into(),
                document_edit: None,
            },
            completed(),
        ],
    )?;
    let mut kinds = Vec::new();
    for _ in 0..6 {
        let event = frame(&mut report)
            .await?
            .context("Reporting connection closed")?["event"]
            .clone();
        if event["type"] == "result_linked" {
            assert_eq!(event["result_id"], worker);
        }
        if event["type"] == "reply_delta" {
            assert_eq!(event["text"], "The work is saved.");
        }
        kinds.push(event["type"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        kinds,
        [
            "turn_finished",
            "result_linked",
            "worker_status",
            "worker_event",
            "reply_delta",
            "turn_finished"
        ]
    );
    assert!(is_archived(&server, &document).await?);
    assert!(server.store.open_editor_tabs()?.is_empty());

    let restarted = Arc::new(fixture(home.path())?);
    assert!(restarted.store.open_editor_tabs()?.is_empty());
    let mut replay = connection(
        &restarted,
        json!({"op": "subscribe", "thread_id": thread, "after": 3}),
    )
    .await?;
    assert_eq!(
        frame(&mut replay).await?.unwrap()["event"]["result_id"],
        worker
    );
    Ok(())
}

#[tokio::test]
async fn document_view_keeps_subscription_on_cancel_and_releases_on_committed_close() -> Result<()>
{
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let parent = server.store.create("Document parent")?.id;
    let doc = document(&server, &parent).await?;
    let tab = open(
        &server,
        &json!({"type": "document", "document_id": doc}),
        "open",
    )
    .await?;
    let mut view = connection(
        &server,
        json!({
            "op": "watch_editor_tab_open_work", "tab": tab, "thread_id": parent,
        }),
    )
    .await?;
    assert_eq!(frame(&mut view).await?.unwrap()["type"], "open_work");

    // A cancelled unsaved-changes dialog issues no close request. A subsequent
    // update still reaches the same view and there is no restore entry.
    assert!(restore(&server, "after-cancel").await?.is_null());
    server.store.todo_add(&parent, "A visible update")?;
    server.announce_changes();
    assert_eq!(
        frame(&mut view).await?.unwrap()["work"]["todos"][0]["text"],
        "A visible update"
    );

    close(&server, &tab, "after-confirmed-discard").await?;
    let reopened = restore(&server, "restore").await?;
    assert!(frame(&mut view).await?.is_none());
    assert_eq!(reopened["target"], tab["target"]);
    let mut stale_view = connection(
        &server,
        json!({
            "op": "watch_editor_tab_open_work", "tab": tab, "thread_id": parent,
        }),
    )
    .await?;
    assert_eq!(frame(&mut stale_view).await?.unwrap()["code"], "tab_closed");
    let mut new_view = connection(
        &server,
        json!({
            "op": "watch_editor_tab_open_work", "tab": reopened, "thread_id": parent,
        }),
    )
    .await?;
    assert_eq!(
        frame(&mut new_view).await?.unwrap()["work"]["todos"][0]["text"],
        "A visible update"
    );
    assert!(!is_archived(&server, &doc).await?);

    let new_parent = server.store.create("A new parent")?.id;
    let response = rpc(
        &server,
        json!({
            "op": "reconnect_document", "document_id": doc, "client_request_id": "change-parent",
            "expected_parent": {"type": "thread", "thread_id": parent}, "thread_id": new_parent,
        }),
    )
    .await?;
    assert_eq!(response["type"], "document_parent_changed");
    assert!(frame(&mut new_view).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn closing_editor_tab_releases_a_backpressured_subscription() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Thread with a large response")?.id;
    let tab = open(
        &server,
        &json!({"type": "conversation", "thread_id": thread}),
        "open",
    )
    .await?;
    server
        .store
        .admit(&thread, "large", &"x".repeat(32 * 1024))?;
    let mut view = connection(
        &server,
        json!({"op": "subscribe_editor_tab", "tab": tab, "thread_id": thread, "after": 0}),
    )
    .await?;

    // Observe that the replay started, then leave its bounded transport full.
    timeout(Duration::from_secs(3), view.get_mut().read_exact(&mut [0])).await??;
    close(&server, &tab, "close").await?;
    let mut remaining = Vec::new();
    timeout(Duration::from_secs(3), view.read_to_end(&mut remaining)).await??;
    assert!(remaining.len() <= 4096);
    Ok(())
}

#[tokio::test]
async fn document_creation_replays_once_and_tab_open_receipt_survives_explicit_close() -> Result<()> {
    use crate::store::DocumentPublication;
    use fuzukue_server_protocol::{DocumentGeneration, PublishedDocuments};

    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Generated documents")?.id;
    server.store.admit(&thread, "generate", "Write the main document and its supporting files")?;
    let existing = document(&server, &thread).await?;
    let chat_target = json!({"type":"conversation","thread_id":thread});
    let chat_tab = open(&server, &chat_target, "open-chat").await?;
    let existing_target = json!({"type":"document","document_id":existing});
    let existing_tab = open(&server, &existing_target, "already-open").await?;
    let (id, _) = server.store.delegate(&thread, "fixture", &json!({}), 4)?;
    let job = server.store.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
    let intent = DocumentGeneration {
        paths: ["existing.md", "support.md", "failed.md"].map(str::to_owned).to_vec(),
        main_path: Some("existing.md".into()),
        main_explicit: true,
    };
    let receipt = PublishedDocuments {
        root_id: "fixture-root".into(),
        paths: ["existing.md", "support.md"].map(str::to_owned).to_vec(),
    };
    let cursor = server.store.last_cursor(&thread)?.unwrap();
    for _ in 0..2 {
        server.store.finish_worker(
            &job, "completed", "Generated documents", None,
            Some(DocumentPublication { host: "fixture-pc", intent: &intent, receipt: &receipt }),
        )?;
    }
    let history = rpc(&server, json!({"op":"get_thread_with_document_events","thread_id":thread})).await?;
    let creations: Vec<_> = history["thread"]["events"].as_array().unwrap().iter()
        .filter(|event| event["type"] == "document_created").collect();
    assert_eq!(creations.len(), 1);
    let creation = creations[0];
    assert_eq!(creation["conversation_id"], thread);
    assert_eq!(creation["operation_id"], id);
    assert_eq!(creation["main_document_id"], existing);
    assert_eq!(creation["main_explicit"], true);
    assert_eq!(creation["documents"].as_array().unwrap().len(), 2);
    assert_eq!(creation["documents"][1]["parent"]["thread_id"], thread);

    // Reopening the same ID from the creation leaves an existing tab and its generation intact.
    let open_created = json!({
        "op":"open_created_document","source":chat_tab,"thread_id":thread,"cursor":creation["cursor"],
    });
    assert_eq!(
        rpc(&server, open_created.clone()).await?,
        json!({"type":"created_document_tab","tab":existing_tab,"focus":true}),
    );
    assert_eq!(
        rpc(&server, open_created.clone()).await?,
        json!({"type":"created_document_tab","tab":existing_tab,"focus":false}),
    );
    close(&server, &existing_tab, "close-generated").await?;
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    let mut stream = connection(&server, json!({
        "op":"subscribe_editor_tab_with_document_events","tab":chat_tab,"thread_id":thread,"after":cursor
    })).await?;
    assert_eq!(frame(&mut stream).await?.unwrap()["event"], *creation);
    let mut legacy = connection(&server, json!({"op":"subscribe","thread_id":thread,"after":cursor})).await?;
    let legacy_event = &frame(&mut legacy).await?.unwrap()["event"];
    assert_eq!(legacy_event["cursor"], creation["cursor"]);
    assert_eq!(legacy_event["type"], "progress");
    assert_eq!(rpc(&server, open_created).await?, json!({
        "type":"created_document_tab","tab":null,"focus":false,
    }));
    let open_tabs = rpc(&server, json!({"op":"list_editor_tabs"})).await?;
    assert_eq!(open_tabs["tabs"], json!([chat_tab]));
    Ok(())
}

#[tokio::test]
async fn document_creation_with_multiple_candidates_can_have_no_main_document() -> Result<()> {
    use crate::store::DocumentPublication;
    use fuzukue_server_protocol::{DocumentGeneration, PublishedDocuments};

    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Two candidates")?.id;
    server.store.admit(&thread, "generate", "Write some candidates")?;
    let (id, _) = server.store.delegate(&thread, "fixture", &json!({}), 4)?;
    let job = server.store.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
    let paths = ["a.md", "b.md"].map(str::to_owned).to_vec();
    let publication = DocumentPublication {
        host: "fixture-pc",
        intent: &DocumentGeneration { paths: paths.clone(), main_path: None, main_explicit: false },
        receipt: &PublishedDocuments { root_id: "fixture-root".into(), paths },
    };
    server.store.finish_worker(&job, "completed", "", None, Some(publication))?;
    let history = rpc(&server, json!({"op":"get_thread_with_document_events","thread_id":thread})).await?;
    let creation = history["thread"]["events"].as_array().unwrap().iter()
        .find(|event| event["type"] == "document_created").unwrap();
    assert!(creation["main_document_id"].is_null());
    assert_eq!(creation["documents"].as_array().unwrap().len(), 2);
    let mut invalid = creation.clone();
    invalid["main_document_id"] = json!("other-document");
    assert!(serde_json::from_value::<fuzukue_server_protocol::Event>(invalid).is_err());
    let target = json!({"type":"conversation","thread_id":thread});
    let source = open(&server, &target, "open-ambiguous-chat").await?;
    assert_eq!(rpc(&server, json!({
        "op":"open_created_document","source":source,"thread_id":thread,"cursor":creation["cursor"],
    })).await?, json!({"type":"created_document_tab","tab":null,"focus":false}));
    assert_eq!(rpc(&server, json!({"op":"list_editor_tabs"})).await?["tabs"], json!([source]));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn document_creation_worker_resumes_publication_after_the_bridge_disconnects() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir()?;
    let bridge = home.path().join("fixture-bridge");
    let owner_key = home.path().join("owner-key");
    let interrupted = home.path().join("interrupted");
    fs::write(&owner_key, "fixture-key")?;
    fs::write(&bridge, r#"#!/bin/sh
printf '%s\n' '{"type":"authenticated"}'
IFS= read -r request
case "$request" in
    *'"op":"events"'*) printf '%s\n' '{"type":"end"}' ;;
    *'"op":"result"'*) printf '%s\n' '{"type":"agent_result","value":{"job":{"end":{"Exit":0}}}}' ;;
    *'"op":"publish_documents"'*'"job":"agent-fixture"'*|*'"job":"agent-fixture"'*'"op":"publish_documents"'*)
        if [ ! -e "$2" ]; then
            touch "$2"
            exit 0
        fi
        printf '%s\n' '{"type":"published_documents","value":{"root_id":"fixture-root","paths":["generated.md"]}}'
        ;;
    *) exit 1 ;;
esac
"#)?;
    fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
    let config = format!(
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture-pc'\nbridge = {:?}\nsocket = {:?}\nowner_key_file = {:?}\nproject_workspace = 'fixture-root'\nproject_model = 'fixture'\nwritable = true\n",
        bridge, interrupted, owner_key,
    );
    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&config)?;
    let thread = server.store.create("Generate a document")?.id;
    server.store.admit(&thread, "generate", "Write a draft")?;
    server.store.delegate(&thread, "fixture", &json!({
        "instruction":"Write a draft",
        "generation":{"paths":["generated.md"],"main_explicit":true},
    }), 4)?;
    let job = server.store.active_workers()?.pop().context("Missing queued worker")?;
    server.store.checkpoint_worker(&job, Some(&json!({
        "host":"fixture-pc","request":job.id,"input":{"workspace":"fixture-root"},
        "job":"agent-fixture","after":null,"output":"Draft prepared",
    }).to_string()), &[])?;
    let job = server.store.active_workers()?.pop().context("Missing remote worker")?;
    assert!(jobs::run_worker(&server, &job).await.is_err());
    assert!(interrupted.exists());
    let state = server.store.active_workers()?.pop().context("Missing interrupted worker")?;
    let checkpoint: Value = serde_json::from_str(state.remote.as_deref().unwrap())?;
    assert_eq!(checkpoint["publication_report"], "Draft prepared");
    drop(server);

    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&config)?;
    jobs::run_worker(&server, &state).await?;
    let history = server.store.get(&thread)?.context("Missing conversation history")?;
    let [creation] = history.events.iter().filter_map(|event| match &event.body {
        EventBody::DocumentCreated { creation } => Some(creation),
        _ => None,
    }).collect::<Vec<_>>()[..] else {
        anyhow::bail!("Expected one durable document creation");
    };
    assert_eq!(creation.documents[0].locator.toryo_id, "fixture-pc");
    assert_eq!(creation.documents[0].locator.root_id, "fixture-root");
    assert_eq!(creation.main_document_id.as_ref(), Some(&creation.documents[0].id));
    assert!(creation.main_explicit);
    Ok(())
}
