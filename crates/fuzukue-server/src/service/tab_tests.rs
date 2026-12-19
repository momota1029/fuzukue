use super::{document_tests::fixture, *};
use serde_json::json;
use tokio::{io::DuplexStream, time::timeout};

#[tokio::test]
async fn plan_desk_can_reopen_todos_from_its_completion_notice() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode;

    let home = tempfile::tempdir()?;
    let mut server = fixture(home.path())?;
    let (listener, connection) = crate::desk::memory::bind().await?;
    let address = listener.local_addr()?;
    let bearer = connection.bearer.clone();
    server.memory_mcp = connection;
    let server = Arc::new(server);
    let thread = server.store.create("Parent")?.id;
    server.store.set_permission_mode(&thread, PermissionMode::Plan)?;
    server.store.admit(&thread, "go", "Delegate the work")?;
    let retry = server.store.todo_add(&thread, "Try again")?;
    let continue_work = server.store.todo_add(&thread, "Needs more work")?;
    let unrelated = server.store.todo_add(&thread, "Other work")?;
    server.store.todo_state(&thread, unrelated, "done", Some("Manually verified"))?;
    server.store.delegate(&thread, "fixture", &json!({"closes":[retry, continue_work]}), 1)?;
    let job = server.store.active_workers()?.pop().context("Missing worker")?;
    server.store.finish_worker(&job, "completed", "Review needed", None, None, None)?;
    let turn = server.store.active_turn(&thread)?.context("Missing user turn")?;
    server.store.checkpoint(&turn, None, None, &[completed()])?;
    assert!(server.store.admit_external_events()?);

    let runner = tokio::spawn(crate::desk::memory::serve(listener, Arc::clone(&server)));
    let mcp = |method, params| mcp_request(address, &bearer, &thread, method, params);
    let tools = mcp("tools/list", json!({})).await?;
    assert!(tools["result"]["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "todo_set_state"));
    for (id, state, denied) in [(unrelated, "todo", true), (retry, "todo", false), (continue_work, "doing", true), (continue_work, "todo", false)] {
        let response = mcp("tools/call", json!({"name":"todo_set_state", "arguments":{"id":id, "state":state}})).await?;
        assert_eq!(response["result"]["isError"], denied);
    }
    let todos = server.store.todo_list(&thread, true)?;
    assert_eq!(todos.iter().map(|todo| todo.state.as_str()).collect::<Vec<_>>(), ["todo", "todo", "done"]);
    runner.abort();
    Ok(())
}

pub(super) async fn mcp_request(
    address: std::net::SocketAddr,
    bearer: &str,
    thread: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    let body = json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}).to_string();
    let request = format!(
        "POST /mcp/{thread} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    let mut client = tokio::net::TcpStream::connect(address).await?;
    client.write_all(request.as_bytes()).await?;
    let mut reply = String::new();
    timeout(Duration::from_secs(3), client.read_to_string(&mut reply)).await??;
    let (_, body) = reply.split_once("\r\n\r\n").context("Missing HTTP response body")?;
    Ok(serde_json::from_str(body)?)
}

#[tokio::test]
async fn response_agent_mcp_finds_server_memo_by_topic_outside_workspace() -> Result<()> {
    let home = tempfile::tempdir()?;
    let workspace = tempfile::tempdir()?;
    std::fs::write(workspace.path().join("notes.md"), "Violet release notes in the project.")?;
    assert!(!home.path().join("conversations.sqlite3").starts_with(workspace.path()));
    let mut server = fixture(home.path())?;

    let TabOutcome::Applied(Some(tab)) = server.store.change_editor_tab("make-memo", TabChange::CreateMemo)? else {
        anyhow::bail!("Memo tab was not created");
    };
    let fuzukue_server_protocol::EditorTabTarget::Memo { memo_id } = &tab.target else {
        anyhow::bail!("Expected a memo target");
    };
    let text = "Violet release decision: promote only after the language smoke tests.";
    let Response::Memo { memo } = server.dispatch(Request::SaveMemo {
        tab: tab.clone(),
        expected_revision: server.store.memo(memo_id)?.context("Missing memo")?.revision,
        text: text.into(),
    })? else {
        anyhow::bail!("Expected saved server memo");
    };

    let (listener, connection) = crate::desk::memory::bind().await?;
    let address = listener.local_addr()?;
    let bearer = connection.bearer.clone();
    server.memory_mcp = connection;
    let thread = server.store.create("Release follow-up")?.id;
    server.store.admit(&thread, "topic", "What did we decide about the violet release?")?;
    let runner = tokio::spawn(crate::desk::memory::serve(listener, Arc::new(server)));
    let call = async |tool: &str, arguments: Value| -> Result<Value> {
        let response = mcp_request(
            address, &bearer, &thread, "tools/call", json!({"name": tool, "arguments": arguments}),
        ).await?;
        assert_eq!(response["result"]["isError"], false);
        let result = response["result"]["content"][0]["text"].as_str().context("Missing tool result")?;
        Ok(serde_json::from_str(result)?)
    };
    let hits = call("memo_search", json!({"query":"violet release"})).await?;
    let found = &hits["memos"][0]["id"];
    assert_eq!(found, &memo.id);
    let opened = call("memo_read", json!({"id":found})).await?;
    assert_eq!(opened["memo"]["text"], text);
    runner.abort();
    Ok(())
}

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

#[tokio::test]
async fn paper_requests_belong_only_to_the_new_post_and_its_opening() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Discussion")?.id;
    let target = json!({"type":"conversation", "thread_id":thread});
    let tab = open(&server, &target, "open").await?;
    let post = json!({"op":"post_from_editor_tab", "source":tab, "client_request_id":"post",
        "text":"Discuss the paper", "attachment_ids":[]});
    assert_eq!(rpc(&server, post.clone()).await?["code"], "unsupported_capability");
    let connect = async || -> Result<_> {
        let offer = Hello::local(&[negotiation::DESK_PAPERS]);
        let mut peer = connection(&server, serde_json::to_value(Request::Hello { offer })?).await?;
        assert_eq!(frame(&mut peer).await?.unwrap()["type"], "hello_ack");
        peer.get_mut().write_all(format!("{post}\n").as_bytes()).await?;
        Ok(peer)
    };
    let mut sender = connect().await?;
    let receipt = frame(&mut sender).await?.unwrap();
    assert_eq!(receipt["type"], "accepted");
    let mut retry = connect().await?;
    assert_eq!(frame(&mut retry).await?, Some(receipt));
    assert!(frame(&mut retry).await?.is_none());
    close(&server, &tab, "close").await?;
    assert!(frame(&mut sender).await?.is_none());
    open(&server, &target, "reopen").await?;
    assert_eq!(frame(&mut connect().await?).await?.unwrap()["code"], "tab_closed");
    Ok(())
}

#[tokio::test]
async fn recent_documents_track_opens_and_previews_but_ignore_replayed_receipts() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let mut ids = Vec::new();
    for i in 0..18 {
        let registered = rpc(&server, json!({
            "op":"register_document", "display_name":"main.pdf",
            "locator":{"toryo_id":format!("host-{i}"), "root_id":"project", "relative_path":"main.pdf"}
        })).await?;
        let id = registered["document"]["id"].clone();
        let target = json!({"type":"document", "document_id":id});
        let tab = open(&server, &target, &format!("open-{i}")).await?;
        close(&server, &tab, &format!("close-{i}")).await?;
        ids.push(id);
    }
    let preview = json!({"op":"record_document_preview", "document_id":ids[5]});
    for _ in 0..2 {
        assert_eq!(rpc(&server, preview.clone()).await?["type"], "document_preview_recorded");
    }
    open(&server, &json!({"type":"document", "document_id":ids[0]}), "open-0").await?;
    let documents = server.store.recent_documents()?;
    assert_eq!(documents.len(), 16);
    assert_eq!(documents[0].locator.toryo_id, "host-5");
    assert_eq!(documents[1].locator.toryo_id, "host-17");
    assert_eq!(documents[15].locator.toryo_id, "host-2");
    assert_eq!(documents.iter().filter(|d| d.locator.toryo_id == "host-5").count(), 1);
    Ok(())
}

#[tokio::test]
async fn tab_work_shares_an_opted_in_stream_without_using_event_cursors() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Shared stream")?.id;
    let tab = open(&server, &json!({"type":"conversation", "thread_id":thread}), "open").await?;
    let offer = Hello::local(&[negotiation::TAB_WORK_EVENTS, negotiation::DOCUMENT_EVENTS,
        negotiation::DURABLE_REPLAY]);
    let mut peer = connection(&server, serde_json::to_value(Request::Hello { offer })?).await?;
    assert_eq!(frame(&mut peer).await?.unwrap()["type"], "hello_ack");
    let mode = fuzukue_server_protocol::PermissionMode::Plan;
    server.store.set_permission_mode(&thread, mode)?;
    server.store.set_permission_mode(&thread, fuzukue_server_protocol::PermissionMode::Confirm)?;
    let request = json!({"op":"subscribe_editor_tab_with_document_events",
        "thread_id":thread,"tab":tab,"after":0});
    peer.get_mut().write_all(format!("{request}\n").as_bytes()).await?;
    for cursor in 1..=2 {
        let event = frame(&mut peer).await?.unwrap();
        assert_eq!(event["type"], "event");
        assert_eq!(event["event"]["cursor"], cursor);
    }
    let first = frame(&mut peer).await?.unwrap();
    assert_eq!(first["type"], "open_work");
    server.store.todo_add(&thread, "Work without a chat event")?;
    server.announce_changes();
    let work = frame(&mut peer).await?.unwrap();
    assert_eq!(work["work"]["todo_counts"]["total"], 1);
    server.store.set_permission_mode(&thread, mode)?;
    server.announce_changes();
    assert_eq!(frame(&mut peer).await?.unwrap()["event"]["cursor"], 3);
    close(&server, &tab, "close").await?;
    assert!(frame(&mut peer).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn sidebar_conversation_rename_persists_the_title() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Original title")?;
    let rename = |id: &str, title: &str| json!({
        "op": "rename_thread", "thread_id": id, "title": title,
    });
    assert_eq!(rpc(&server, rename(&thread.id, "   ")).await?["code"], "invalid_request");
    assert_eq!(rpc(&server, rename("missing", "Title")).await?["code"], "not_found");
    let response = rpc(&server, rename(&thread.id, "  Updated title  ")).await?;
    assert_eq!(response, json!({
        "type": "thread_renamed", "thread_id": thread.id, "title": "Updated title",
    }));
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    let listed = rpc(&server, json!({"op": "list_threads"})).await?;
    assert_eq!(listed["threads"][0]["title"], "Updated title");
    let loaded = rpc(&server, json!({"op": "get_thread", "thread_id": thread.id})).await?;
    assert_eq!(loaded["thread"]["title"], "Updated title");
    Ok(())
}

#[tokio::test]
async fn sidebar_memo_lifecycle() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let create = json!({"op": "create_memo", "client_request_id": "memo-create"});
    let tab = rpc(&server, create.clone()).await?["tab"].clone();
    assert_eq!(tab["target"]["type"], "memo");
    assert_eq!(rpc(&server, create).await?["tab"], tab);
    let memo_id = tab["target"]["memo_id"].as_str().context("Missing memo ID")?;
    assert_memo_recent(&server, memo_id)?;
    age_memo(&server, memo_id)?;

    let save = json!({"op": "save_memo", "tab": tab, "expected_revision": 0, "text": "Title\nA note"});
    let saved = rpc(&server, save.clone()).await?["memo"].clone();
    assert_eq!(saved["revision"], 1);
    assert_memo_recent(&server, memo_id)?;
    assert_eq!(rpc(&server, save).await?["memo"], saved);
    age_memo(&server, memo_id)?;
    let conflict = rpc(&server, json!({
        "op": "save_memo", "tab": tab, "expected_revision": 0, "text": "A stale edit",
    })).await?;
    assert_eq!(conflict["code"], "conflict");
    assert_eq!(memo_last_use(&server, memo_id)?, 1);
    assert_eq!(close(&server, &tab, "memo-close").await?["tab"], tab);

    let blank = rpc(&server, json!({"op": "create_memo", "client_request_id": "blank-create"})).await?["tab"].clone();
    assert_eq!(close(&server, &blank, "blank-close").await?["tab"], blank);
    drop(server);

    let restarted = Arc::new(fixture(home.path())?);
    let items = rpc(&restarted, json!({"op": "list_sidebar_items"})).await?;
    assert_eq!(items["memos"], json!([saved]));
    let restored = restore(&restarted, "memo-restore").await?;
    assert_eq!(restored["target"], tab["target"]);
    assert_eq!(restored["generation"], 2);
    assert_memo_recent(&restarted, memo_id)?;
    age_memo(&restarted, memo_id)?;
    assert_eq!(open(&restarted, &tab["target"], "memo-focus").await?, restored);
    assert_memo_recent(&restarted, memo_id)?;
    assert_eq!(rpc(&restarted, json!({"op": "list_editor_tabs"})).await?["tabs"], json!([restored]));
    Ok(())
}

#[tokio::test]
async fn plan_adoption_retry_across_restart_cannot_overwrite_a_user_edit() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let create = json!({"op":"create_memo", "client_request_id":"adopt-plan-0123456789abcdef0123456789abcdef"});
    let tab = rpc(&server, create.clone()).await?["tab"].clone();
    let save = json!({"op":"save_memo", "tab":tab, "expected_revision":0, "text":"Draft"});
    assert_eq!(rpc(&server, save.clone()).await?["memo"]["revision"], 1);
    drop(server);

    // Both receipts were lost. The same request returns the same opening.
    let server = Arc::new(fixture(home.path())?);
    assert_eq!(rpc(&server, create.clone()).await?["tab"], tab);
    assert_eq!(rpc(&server, save.clone()).await?["memo"]["revision"], 1);
    let edited = rpc(&server, json!({
        "op":"save_memo", "tab":tab, "expected_revision":1, "text":"My revision"
    })).await?["memo"].clone();
    assert_eq!(edited["revision"], 2);
    assert_eq!(rpc(&server, create).await?["tab"], tab);
    assert_eq!(rpc(&server, save).await?["code"], "conflict");
    let items = rpc(&server, json!({"op":"list_sidebar_items"})).await?;
    assert_eq!(items["memos"], json!([edited]));
    Ok(())
}

fn age_memo(server: &Server, id: &str) -> Result<()> {
    server.store.write(|tx| {
        tx.execute("UPDATE editor_tabs SET last_used_at = 1 WHERE memo_id = ?1", [id])?;
        Ok(())
    })
}

fn memo_last_use(server: &Server, id: &str) -> Result<i64> {
    server.store.write(|tx| Ok(tx.query_row(
        "SELECT last_used_at FROM editor_tabs WHERE memo_id = ?1",
        [id],
        |row| row.get(0),
    )?))
}

fn assert_memo_recent(server: &Server, id: &str) -> Result<()> {
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
    assert!((2..=now).contains(&memo_last_use(server, id)?));
    Ok(())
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
    for _ in 0..7 {
        let event = frame(&mut report)
            .await?
            .context("Reporting connection closed")?["event"]
            .clone();
        if event["type"] == "progress" {
            assert_eq!(event["worker_report"]["job_id"], worker);
            assert_eq!(event["worker_report"]["outcome"], "unreported");
        }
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
            "progress",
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
    let outcome = frame(&mut replay).await?.unwrap()["event"].clone();
    assert_eq!(outcome["worker_report"]["outcome"], "unreported");
    assert_eq!(outcome["worker_report"]["job_id"], worker);
    let mut resumed = connection(
        &restarted,
        json!({"op":"subscribe","thread_id":thread,"after":outcome["cursor"]}),
    ).await?;
    assert_eq!(frame(&mut resumed).await?.unwrap()["event"]["result_id"], worker);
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
            None,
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
    let outcome = frame(&mut stream).await?.unwrap()["event"].clone();
    assert_eq!(outcome["worker_report"]["outcome"], "unreported");
    assert_eq!(frame(&mut stream).await?.unwrap()["event"], *creation);
    let mut legacy = connection(&server, json!({
        "op":"subscribe","thread_id":thread,"after":outcome["cursor"]
    })).await?;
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
    server.store.finish_worker(&job, "completed", "", None, Some(publication), None)?;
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
    *'"op":"events"'*)
        while [ ! -e "$2.live" ]; do sleep 0.05; done
        # The terminal status and milestone reached Desk before this final message.
        printf '%s\n' '{"type":"agent_progress","value":{"cursor":1,"event":{"type":"native","method":"item/completed","details":{"item":{"type":"agentMessage","text":"Draft prepared"}}}}}'
        printf '%s\n' '{"type":"agent_progress","value":{"cursor":2,"event":{"type":"state","state":"Succeeded"}}}'
        printf '%s\n' '{"type":"end"}'
        ;;
    *'"op":"status"'*) printf '%s\n' '{"type":"agent_status","value":{"job":{"id":"agent-fixture","state":"Succeeded"},"cursor":2,"questions":[],"worker_reports":{"milestones":[{"request_id":"draft","message":"Checking draft","step":2,"total":3}]}}}' ;;
    *'"op":"result"'*) printf '%s\n' '{"type":"agent_result","value":{"outcome":"changed","job":{"job":"agent-fixture","end":{"Exit":0},"changed":true,"output":{"Snapshot":{"version":{"id":"snapshot-fixture"}}},"worker_reports":{"milestones":[{"request_id":"draft","message":"Checking draft","step":2,"total":3}],"outcome":{"outcome":"succeeded","summary":"Draft checked","evidence":[{"kind":"artifact","id":"generated.md"}]}}}}}' ;;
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
    let todo_id = server.store.todo_add(&thread, "Write a draft")?;
    server.store.delegate(&thread, "fixture", &json!({
        "instruction":"Write a draft",
        "closes":[todo_id],
        "generation":{"paths":["generated.md"],"main_explicit":true},
    }), 4)?;
    let job = server.store.active_workers()?.pop().context("Missing queued worker")?;
    server.store.checkpoint_worker(&job, Some(&json!({
        "host":"fixture-pc","request":job.id,"input":{"workspace":"fixture-root"},
        "job":"agent-fixture","after":null,"output":"Earlier reply",
    }).to_string()), &[])?;
    let job = server.store.active_workers()?.pop().context("Missing remote worker")?;
    // An application update can detach from this persisted Toryo job before
    // opening a new event reader. The next server still has the same receipt.
    let (_pause_updates, paused) = watch::channel(true);
    jobs::run_worker(&server, &job, paused).await?;
    let detached = server.store.active_workers()?.pop().context("Detached worker was lost")?;
    assert_eq!(detached.remote, job.remote);
    let server = Arc::new(server);
    let after = server.store.last_cursor(&thread)?.unwrap();
    let mut subscriber = connection(&server, json!({
        "op":"subscribe", "thread_id":thread, "after":after,
    })).await?;
    let wait_for_milestone = async {
        let event = frame(&mut subscriber).await?.context("Missing live milestone")?;
        assert_eq!(event["event"]["text"], "Checking draft (2/3)");
        assert_eq!(event["event"]["worker_report"]["job_id"], job.id);
        assert_eq!(event["event"]["worker_report"]["event_id"], "draft");
        fs::write(interrupted.with_extension("live"), "")?;
        Ok::<_, anyhow::Error>(())
    };
    let (worker, live) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        async { tokio::join!(jobs::run_worker(&server, &job, watch::channel(false).1), wait_for_milestone) },
    ).await?;
    live?;
    assert!(worker.is_err());
    assert!(interrupted.exists());
    let state = server.store.active_workers()?.pop().context("Missing interrupted worker")?;
    let checkpoint: Value = serde_json::from_str(state.remote.as_deref().unwrap())?;
    let report = checkpoint["publication_report"].as_str().unwrap();
    assert!(report.starts_with("Draft prepared"));
    assert!(report.contains("Draft checked"));
    assert_eq!(checkpoint["reported_outcome"], "succeeded");
    assert_eq!(server.store.todo_list(&thread, true)?[0].state, "doing");
    drop(server);

    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&config)?;
    jobs::run_worker(&server, &state, watch::channel(false).1).await?;
    let todos = server.store.todo_list(&thread, true)?;
    assert_eq!(todos[0].state, "done");
    assert!(todos[0].evidence.as_deref().unwrap().contains("snapshot-fixture"));
    let history = server.store.get(&thread)?.context("Missing conversation history")?;
    let reports = history.events.iter().filter_map(|event| match &event.body {
        EventBody::Progress { worker_report: Some(report), .. } => Some(report),
        _ => None,
    }).map(serde_json::to_value).collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["kind"], "milestone");
    assert_eq!(reports[1]["job_id"], job.id);
    assert_eq!(reports[1]["outcome"], "succeeded");
    assert_eq!(reports[1]["summary"], "Draft checked");
    assert_eq!(reports[1]["evidence"], json!([{"kind":"artifact","id":"generated.md"}]));
    let origin = server.store.active_turn(&thread)?.context("Missing origin turn")?;
    server.checkpoint(&origin, None, None, &[completed()])?;
    assert!(server.store.admit_external_events()?);
    let digest = server.store.active_turn(&thread)?.context("Missing worker digest")?;
    let digest: Value = serde_json::from_str(&digest.text)?;
    assert_eq!(digest["worker_outcome"], "succeeded");
    assert!(digest["text"].as_str().unwrap().contains("Draft checked"));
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

#[cfg(unix)]
#[tokio::test]
async fn two_worker_questions_close_in_cancel_and_complete_order_after_disconnect() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    for cancel_first in [true, false] {
        let home = tempfile::tempdir()?;
        let bridge = home.path().join("bridge");
        let socket = home.path().join("socket");
        let key = home.path().join("key");
        fs::write(&key, "fixture-key")?;
        fs::write(&bridge, r#"#!/bin/sh
printf '%s\n' '{"type":"authenticated"}'
IFS= read -r request
case "$request" in
    *'"job":"agent-cancel"'*) job=cancel ;;
    *'"job":"agent-complete"'*) job=complete ;;
    *) exit 2 ;;
esac
case "$request" in
    *'"op":"events"'*)
        case "$request" in
            *'"after":null'*)
                printf '%s\n' '{"type":"agent_progress","value":{"cursor":1,"event":{"type":"question","question":{"id":7,"method":"item/tool/requestUserInput","details":{"questions":[{"id":"answer","question":"Continue?"}]}}}}}'
                ;;
            *'"after":1,'*|*'"after":1}'*)
                if [ "$job" = cancel ]; then
                    while [ ! -f "$2.cancelled" ]; do sleep 0.05; done
                fi
                printf '%s\n' \
                    '{"type":"agent_progress","value":{"cursor":2,"event":{"type":"question_closed","question":999}}}' \
                    '{"type":"agent_progress","value":{"cursor":3,"event":{"type":"question_closed","question":7}}}' \
                    '{"type":"end"}'
                ;;
            *) exit 2 ;;
        esac
        ;;
    *'"op":"cancel"'*)
        [ "$job" = cancel ] || exit 2
        touch "$2.cancelled"
        printf '%s\n' '{"type":"accepted"}'
        ;;
    *'"op":"result"'*)
        if [ "$job" = cancel ]; then end='"Cancelled"'; else end='{"Exit":0}'; fi
        printf '{"type":"agent_result","value":{"job":{"job":"agent-%s","end":%s,"changed":false}}}\n' "$job" "$end"
        ;;
    *) exit 2 ;;
esac
"#)?;
        fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
        let config = format!(
            "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture-pc'\nbridge = {:?}\nsocket = {:?}\nowner_key_file = {:?}\nproject_workspace = 'fixture-root'\nproject_model = 'fixture'\n",
            bridge, socket, key,
        );
        let mut server = fixture(home.path())?;
        server.settings = toml::from_str(&config)?;
        let thread = server.store.create("Two questions")?.id;
        server.store.admit(&thread, "delegate", "Delegate two workers")?;
        let mut job_ids = Vec::new();
        for name in ["cancel", "complete"] {
            let (id, _) = server.store.delegate(&thread, "fixture", &json!({"instruction":name}), 2)?;
            let job = server.store.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
            let checkpoint = json!({
                "host":"fixture-pc", "request":id, "input":{"workspace":"fixture-root"},
                "job":format!("agent-{name}"), "after":null, "output":"",
            });
            server.store.checkpoint_worker(&job, Some(&checkpoint.to_string()), &[])?;
            let job = server.store.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
            let error = jobs::run_worker(&server, &job, watch::channel(false).1).await.unwrap_err();
            assert!(error.to_string().contains("bridge closed without a complete response"));
            job_ids.push(id);
        }
        drop(server);

        let mut server = fixture(home.path())?;
        server.settings = toml::from_str(&config)?;
        let job_ids: [String; 2] = job_ids.try_into().expect("two jobs");
        let workers = server.store.active_workers()?;
        let jobs = job_ids.each_ref().map(|id| workers.iter().find(|job| &job.id == id).unwrap());
        let prompts = job_ids.each_ref().map(|id| format!("{id}-prompt-7-0"));
        let history = server.store.get(&thread)?.unwrap();
        let opened: Vec<_> = history.events.iter().filter_map(|event| match &event.body {
            EventBody::WorkerPrompt { job_id, prompt_id, .. } => Some((job_id, prompt_id)),
            _ => None,
        }).collect();
        assert_eq!(opened, vec![(&job_ids[0], &prompts[0]), (&job_ids[1], &prompts[1])]);

        for prompt_id in [prompts[1].clone(), format!("{}-prompt-999-0", job_ids[0])] {
            server.store.checkpoint_worker(
                jobs[0], jobs[0].remote.as_deref(), &[EventBody::PromptClosed { prompt_id }],
            )?;
        }
        server.store.cancel_worker(&thread, &job_ids[0])?;
        let order = if cancel_first { [0, 1] } else { [1, 0] };
        let statuses = ["cancelled", "unreported"];
        let mut expected = Vec::new();
        for index in order {
            tokio::time::timeout(
                Duration::from_secs(5),
                jobs::run_worker(&server, jobs[index], watch::channel(false).1),
            ).await??;
            expected.push(prompts[index].as_str());
            expected.push(statuses[index]);
            let history = server.store.get(&thread)?.unwrap();
            let recorded: Vec<_> = history.events.iter().filter_map(|event| match &event.body {
                EventBody::PromptClosed { prompt_id } => Some(prompt_id.as_str()),
                EventBody::WorkerStatus { job_id, status, .. }
                    if statuses.contains(&status.as_str()) => {
                    assert_eq!(status, statuses[job_ids.iter().position(|id| id == job_id).unwrap()]);
                    Some(status.as_str())
                }
                _ => None,
            }).collect();
            assert_eq!(recorded, expected, "cancel_first={cancel_first}");
        }
        assert!(server.store.active_workers()?.is_empty());
    }
    Ok(())
}

async fn draft_session(server: &Arc<Server>, window_id: &str) -> Result<BufReader<DuplexStream>> {
    let mut connection = connection(server, json!({
        "op": "watch_editor_tab_drafts", "window_id": window_id,
    })).await?;
    assert_eq!(frame(&mut connection).await?.unwrap()["type"], "editor_tab_draft_session");
    Ok(connection)
}

async fn reply_to_check(client: &mut BufReader<DuplexStream>, clean: &[Value]) -> Result<()> {
    let mut bytes = serde_json::to_vec(&json!({"op": "editor_tab_draft_check", "clean": clean}))?;
    bytes.push(b'\n');
    client.write_all(&bytes).await?;
    Ok(())
}

async fn draft_candidates(client: &mut BufReader<DuplexStream>) -> Result<Value> {
    let check = frame(client).await?.context("Missing draft check")?;
    assert_eq!(check["type"], "check_editor_tab_drafts");
    Ok(check["tabs"].clone())
}

async fn check_finished(client: &mut BufReader<DuplexStream>, changed: bool) -> Result<()> {
    let response = frame(client).await?.context("Missing draft check result")?;
    assert_eq!(response, json!({"type": "editor_tab_draft_check_finished", "changed": changed}));
    Ok(())
}

fn age_tab(server: &Server, thread_id: &str) -> Result<i64> {
    server.store.write(|tx| {
        Ok(tx.query_row(
            "UPDATE editor_tabs SET last_used_at = unixepoch() - 7 * 86400
             WHERE thread_id = ?1 RETURNING last_used_at + 7 * 86400",
            [thread_id],
            |row| row.get(0),
        )?)
    })
}

#[tokio::test]
async fn editor_tab_inactivity_boundary_drafts_restart_and_restore() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Idle thread")?.id;
    let target = json!({"type": "conversation", "thread_id": thread});
    let tab = open(&server, &target, "open-idle").await?;
    let document = document(&server, &thread).await?;
    let boundary = age_tab(&server, &thread)?;
    assert!(server.store.inactive_editor_tabs(boundary - 1)?.is_empty());
    assert_eq!(serde_json::to_value(server.store.inactive_editor_tabs(boundary)?)?, json!([tab]));
    let mut first = draft_session(&server, "first").await?;
    let mut second = draft_session(&server, "second").await?;
    let ((), held) = tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut first).await?, json!([tab]));
        assert_eq!(draft_candidates(&mut second).await?, json!([tab]));
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        reply_to_check(&mut second, &[]).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await?;
        Ok::<_, anyhow::Error>(server.store.open_editor_tabs()?)
    })?;
    assert_eq!(held.len(), 1);

    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut first).await?, json!([tab]));
        assert_eq!(draft_candidates(&mut second).await?, json!([tab]));
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        reply_to_check(&mut second, std::slice::from_ref(&tab)).await?;
        check_finished(&mut first, true).await?;
        check_finished(&mut second, true).await
    })?;
    assert!(server.store.open_editor_tabs()?.is_empty());
    assert!(is_archived(&server, &document).await?);
    drop((first, second, server));

    let server = Arc::new(fixture(home.path())?);
    assert!(server.store.open_editor_tabs()?.is_empty());
    assert!(is_archived(&server, &document).await?);
    let searchable = rpc(&server, json!({"op": "list_threads"})).await?;
    assert!(searchable["threads"].as_array().unwrap().iter().any(|item| item["id"] == thread));
    let reopened = open(&server, &target, "search-reopen").await?;
    assert_eq!(reopened["target"], target);
    assert_ne!(reopened["generation"], tab["generation"]);
    assert_eq!(restore(&server, "nothing-left").await?, Value::Null);
    assert_eq!(server.store.open_editor_tabs()?.len(), 1);

    age_tab(&server, &thread)?;
    let mut client = draft_session(&server, "first").await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut client).await?, json!([reopened]));
        reply_to_check(&mut client, std::slice::from_ref(&reopened)).await?;
        check_finished(&mut client, true).await
    })?;
    let restored = restore(&server, "ctrl-shift-t").await?;
    assert_eq!(restored["target"], target);
    assert_ne!(restored["generation"], reopened["generation"]);
    assert_eq!(restore(&server, "ctrl-shift-t").await?, restored);
    assert_eq!(restore(&server, "nothing-left-after-restore").await?, Value::Null);
    assert_eq!(server.store.open_editor_tabs()?.len(), 1);
    assert!(!is_archived(&server, &document).await?);
    Ok(())
}

#[tokio::test]
async fn editor_tab_inactivity_revalidates_use_generation_work_and_session_ownership() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Concurrent thread")?.id;
    let target = json!({"type": "conversation", "thread_id": thread});
    let tab = open(&server, &target, "open-concurrent").await?;
    let mut first = draft_session(&server, "first").await?;
    let mut second = draft_session(&server, "second").await?;

    age_tab(&server, &thread)?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        draft_candidates(&mut first).await?;
        draft_candidates(&mut second).await?;
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        // The first window has answered. Activating the editor to start a new
        // draft records use before the local editor can accept input.
        assert_eq!(open(&server, &target, "activate-during-check").await?, tab);
        reply_to_check(&mut second, std::slice::from_ref(&tab)).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await
    })?;
    assert_eq!(server.store.open_editor_tabs()?.len(), 1);

    age_tab(&server, &thread)?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        draft_candidates(&mut first).await?;
        draft_candidates(&mut second).await?;
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        drop(second);
        check_finished(&mut first, true).await
    })?;
    assert!(server.store.open_editor_tabs()?.is_empty());
    let tab = open(&server, &target, "after-disconnect").await?;
    age_tab(&server, &thread)?;
    let mut second = draft_session(&server, "second").await?;

    let ((), mut third) = tokio::try_join!(server.close_inactive_editor_tabs(), async {
        draft_candidates(&mut first).await?;
        draft_candidates(&mut second).await?;
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        let third = draft_session(&server, "third").await?;
        reply_to_check(&mut second, std::slice::from_ref(&tab)).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await?;
        Ok::<_, anyhow::Error>(third)
    })?;

    let ((), reopened) = tokio::try_join!(server.close_inactive_editor_tabs(), async {
        draft_candidates(&mut first).await?;
        draft_candidates(&mut second).await?;
        draft_candidates(&mut third).await?;
        reply_to_check(&mut first, std::slice::from_ref(&tab)).await?;
        assert_eq!(close(&server, &tab, "concurrent-manual-close").await?["tab"], tab);
        let reopened = open(&server, &target, "concurrent-reopen").await?;
        age_tab(&server, &thread)?;
        reply_to_check(&mut second, std::slice::from_ref(&tab)).await?;
        reply_to_check(&mut third, std::slice::from_ref(&tab)).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await?;
        check_finished(&mut third, false).await?;
        Ok::<_, anyhow::Error>(reopened)
    })?;

    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        draft_candidates(&mut first).await?;
        draft_candidates(&mut second).await?;
        draft_candidates(&mut third).await?;
        reply_to_check(&mut first, std::slice::from_ref(&reopened)).await?;
        server.store.admit(&thread, "concurrent-message", "A new turn starts during the check")?;
        reply_to_check(&mut second, std::slice::from_ref(&reopened)).await?;
        reply_to_check(&mut third, std::slice::from_ref(&reopened)).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await?;
        check_finished(&mut third, false).await
    })?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([reopened]));
    assert!(server.store.active_turn(&thread)?.is_some());
    let boundary = age_tab(&server, &thread)?;
    assert!(server.store.inactive_editor_tabs(boundary)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn editor_tab_inactivity_respects_pin_during_check_and_after_restart() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Pinned thread")?.id;
    let target = json!({"type": "conversation", "thread_id": thread});
    let tab = open(&server, &target, "open").await?;
    assert!(rpc(&server, json!({"op": "list_editor_tabs"})).await?["pinned"].is_null());
    age_tab(&server, &thread)?;

    let mut client = draft_session(&server, "window").await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut client).await?, json!([tab]));
        let result = rpc(&server, json!({
            "op": "set_editor_tab_pinned", "client_request_id": "pin", "tab": tab, "pinned": true,
        })).await?;
        assert_eq!(result["tab"], tab);
        reply_to_check(&mut client, std::slice::from_ref(&tab)).await?;
        check_finished(&mut client, false).await
    })?;
    drop((client, server));

    let server = Arc::new(fixture(home.path())?);
    let mut client = draft_session(&server, "window").await?;
    let snapshot = rpc(&server, json!({"op": "list_editor_tabs"})).await?;
    assert_eq!(snapshot["pinned"], json!([tab]));
    assert_eq!(snapshot["tabs"], json!([tab]));
    assert!(server.store.inactive_editor_tabs(age_tab(&server, &thread)?)?.is_empty());
    server.close_inactive_editor_tabs().await?;
    assert_eq!(server.store.open_editor_tabs()?.len(), 1);

    assert_eq!(rpc(&server, json!({
        "op": "set_editor_tab_pinned", "client_request_id": "unpin", "tab": tab, "pinned": false,
    })).await?["tab"], tab);
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut client).await?, json!([tab]));
        reply_to_check(&mut client, std::slice::from_ref(&tab)).await?;
        check_finished(&mut client, true).await
    })?;
    assert!(server.store.open_editor_tabs()?.is_empty());
    let stale_use = rpc(&server, json!({"op": "record_editor_tab_use", "tab": tab})).await?;
    assert_eq!(stale_use["code"], "tab_closed");
    let stale_pin = rpc(&server, json!({
        "op": "set_editor_tab_pinned", "client_request_id": "stale-pin", "tab": tab, "pinned": true,
    })).await?;
    assert_eq!(stale_pin["code"], "tab_closed");
    Ok(())
}

#[tokio::test]
async fn editor_tab_inactivity_checks_drafts_across_clients_and_revalidates_memo_save() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Conversation with drafts")?.id;
    let chat = open(&server, &json!({"type": "conversation", "thread_id": thread}), "chat").await?;
    let document_id = document(&server, &thread).await?;
    let file = open(&server, &json!({"type": "document", "document_id": document_id}), "file").await?;
    let memo = rpc(&server, json!({"op": "create_memo", "client_request_id": "memo"})).await?["tab"].clone();
    let tabs = vec![chat.clone(), file.clone(), memo.clone()];
    server.store.write(|tx| {
        tx.execute("UPDATE editor_tabs SET last_used_at = 1", [])?;
        Ok(())
    })?;

    let mut first = draft_session(&server, "first").await?;
    let mut second = draft_session(&server, "second").await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut first).await?, json!(tabs));
        assert_eq!(draft_candidates(&mut second).await?, json!(tabs));
        // The first window holds a document and memo. The second holds the conversation.
        reply_to_check(&mut first, std::slice::from_ref(&chat)).await?;
        reply_to_check(&mut second, &[file, memo.clone()]).await?;
        check_finished(&mut first, false).await?;
        check_finished(&mut second, false).await
    })?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!(tabs));

    let destination = server.store.create("New document owner")?.id;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut first).await?, json!(tabs));
        assert_eq!(draft_candidates(&mut second).await?, json!(tabs));
        reply_to_check(&mut first, &tabs).await?;
        let saved = rpc(&server, json!({
            "op": "save_memo", "tab": memo, "expected_revision": 0, "text": "Saved during the check",
        })).await?;
        assert_eq!(saved["memo"]["revision"], 1);
        let reparent = server.store.change_document_parent(
            document_id.as_str().context("Missing document ID")?,
            "new-parent",
            &fuzukue_server_protocol::DocumentParentExpectation::Thread { thread_id: thread.clone() },
            Some(&destination),
            server.settings.chat_defaults().default_permission_mode,
        )?;
        assert!(matches!(reparent, DocumentOutcome::Accepted(parent) if parent == destination));
        reply_to_check(&mut second, &tabs).await?;
        check_finished(&mut first, true).await?;
        check_finished(&mut second, true).await
    })?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tabs[1], memo]));
    Ok(())
}

fn protection(tab: &Value, draft: bool, pending_save: bool) -> Value {
    json!({"tab": tab, "draft": draft, "pending_save": pending_save})
}

async fn sync_drafts(
    server: &Arc<Server>,
    window: &str,
    revision: i64,
    protected: Vec<Value>,
) -> Result<bool> {
    let response = rpc(server, json!({
        "op": "sync_editor_tab_drafts", "window_id": window, "revision": revision,
        "protected": protected,
    })).await?;
    assert_eq!(response["type"], "editor_tab_drafts_synced");
    Ok(response["reopened"].as_bool().unwrap())
}

#[tokio::test]
async fn editor_tab_inactivity_persists_independent_window_protection() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread_a = server.store.create("Window A draft")?.id;
    let thread_b = server.store.create("Window B save")?.id;
    let free = server.store.create("Unprotected")?.id;
    let tab_a = open(&server, &json!({"type":"conversation", "thread_id":thread_a}), "open-a").await?;
    let tab_b = open(&server, &json!({"type":"conversation", "thread_id":thread_b}), "open-b").await?;
    let free_tab = open(&server, &json!({"type":"conversation", "thread_id":free}), "open-free").await?;
    let first = draft_session(&server, "a").await?;
    let second = draft_session(&server, "b").await?;
    sync_drafts(&server, "a", 1, vec![protection(&tab_a, true, false)]).await?;
    sync_drafts(&server, "b", 1, vec![
        protection(&tab_a, true, false), protection(&tab_b, false, true),
    ]).await?;
    for id in [&thread_a, &thread_b, &free] {
        age_tab(&server, id)?;
    }
    drop((first, second));

    server.close_inactive_editor_tabs().await?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tab_a, tab_b]));
    let free_reopened = open(&server, &free_tab["target"], "open-free-again").await?;
    assert_ne!(free_reopened["generation"], free_tab["generation"]);
    age_tab(&server, &free)?;
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    server.close_inactive_editor_tabs().await?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tab_a, tab_b]));
    let first = draft_session(&server, "a").await?;
    sync_drafts(&server, "a", 2, vec![]).await?;
    drop(first);
    server.close_inactive_editor_tabs().await?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tab_a, tab_b]));

    let mut second = draft_session(&server, "b").await?;
    sync_drafts(&server, "b", 2, vec![protection(&tab_a, true, false)]).await?;
    sync_drafts(&server, "b", 1, vec![protection(&tab_b, false, true)]).await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut second).await?, json!([tab_b]));
        // A new pending save during a check wins even when the response says clean.
        sync_drafts(&server, "b", 3, vec![
            protection(&tab_a, true, false), protection(&tab_b, false, true),
        ]).await?;
        reply_to_check(&mut second, std::slice::from_ref(&tab_b)).await?;
        check_finished(&mut second, false).await
    })?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tab_a, tab_b]));
    sync_drafts(&server, "b", 4, vec![protection(&tab_a, true, false)]).await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut second).await?, json!([tab_b]));
        reply_to_check(&mut second, std::slice::from_ref(&tab_b)).await?;
        check_finished(&mut second, true).await
    })?;
    assert_eq!(serde_json::to_value(server.store.open_editor_tabs()?)?, json!([tab_a]));
    sync_drafts(&server, "b", 5, vec![]).await?;
    tokio::try_join!(server.close_inactive_editor_tabs(), async {
        assert_eq!(draft_candidates(&mut second).await?, json!([tab_a]));
        reply_to_check(&mut second, std::slice::from_ref(&tab_a)).await?;
        check_finished(&mut second, true).await
    })?;
    assert!(server.store.open_editor_tabs()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn editor_tab_inactivity_recovers_first_offline_draft_once() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let first = draft_session(&server, "a").await?;
    let second = draft_session(&server, "b").await?;
    let memo = rpc(&server, json!({"op": "create_memo", "client_request_id": "make-memo"})).await?["tab"].clone();
    let memo_id = memo["target"]["memo_id"].as_str().unwrap();
    let explicit_thread = server.store.create("Explicitly closed")?.id;
    let explicit = open(&server, &json!({"type":"conversation", "thread_id":explicit_thread}), "open-explicit").await?;
    close(&server, &explicit, "close-explicit").await?;
    server.store.write(|tx| {
        tx.execute("UPDATE editor_tabs SET last_used_at = unixepoch() - 7 * 86400 WHERE memo_id = ?1", [memo_id])?;
        Ok(())
    })?;
    drop((first, second, server));

    let server = Arc::new(fixture(home.path())?);
    server.close_inactive_editor_tabs().await?;
    assert!(server.store.open_editor_tabs()?.is_empty());
    assert_eq!(server.store.memo(memo_id)?.unwrap().text, "");
    let _first = draft_session(&server, "a").await?;
    let _second = draft_session(&server, "b").await?;
    assert!(!sync_drafts(&server, "a", 1, vec![protection(&memo, false, true)]).await?);
    let (a, b) = tokio::try_join!(
        sync_drafts(&server, "a", 2, vec![protection(&memo, true, true), protection(&explicit, true, false)]),
        sync_drafts(&server, "b", 1, vec![protection(&memo, true, false)]),
    )?;
    assert_ne!(a, b);
    assert!(!sync_drafts(&server, "a", 2, vec![protection(&memo, true, true)]).await?);
    let tabs = serde_json::to_value(server.store.open_editor_tabs()?)?;
    assert_eq!(tabs.as_array().unwrap().len(), 1);
    let restored = &tabs[0];
    assert_eq!(restored["target"], memo["target"]);
    assert_eq!(restored["generation"], 2);
    assert_eq!(rpc(&server, json!({
        "op": "save_memo", "tab": restored, "expected_revision": 0,
        "text": "A draft first typed offline",
    })).await?["memo"]["text"], "A draft first typed offline");

    // An explicit close already in flight can still win against recovery.
    assert_eq!(close(&server, &memo, "close-recovered").await?["tab"], memo);
    assert!(!sync_drafts(&server, "b", 2, vec![protection(&memo, true, false)]).await?);
    assert!(server.store.open_editor_tabs()?.is_empty());
    Ok(())
}

/// Exercise the real JSON-RPC route and framing against a private desktop peer.
pub(super) async fn ui_round_trip(
    mut server: Server,
    workspace: &str,
    directory: Option<&str>,
    files: &[(&str, Value)],
) -> Result<()> {
    let (listener, connection_info) = memory::bind().await?;
    let address = listener.local_addr()?;
    let bearer = connection_info.bearer.clone();
    server.memory_mcp = connection_info;
    let server = Arc::new(server);
    let thread = server.store.create("Live UI")?.id;
    let tab = open(
        &server,
        &json!({"type":"conversation","thread_id":thread}),
        "ui-source",
    )
    .await?;
    let offer = Hello::local(&[negotiation::DESK_PAPERS, negotiation::DESK_UI]);
    let mut peer = connection(&server, serde_json::to_value(Request::Hello { offer })?).await?;
    assert_eq!(frame(&mut peer).await?.unwrap()["type"], "hello_ack");
    let post = json!({"op":"post_from_editor_tab","source":tab,"client_request_id":"live","text":"Open a file","attachment_ids":[]});
    peer.get_mut()
        .write_all(format!("{post}\n").as_bytes())
        .await?;
    assert_eq!(frame(&mut peer).await?.unwrap()["type"], "accepted");
    let turn = server.store.active_turn(&thread)?.unwrap();
    let scope = server.desk.ui.scope(&turn).unwrap();
    let path = format!("{thread}?post={scope}");
    let runner = tokio::spawn(memory::serve(listener, server.clone()));
    let listed = mcp_request(address, &bearer, &path, "tools/list", json!({})).await?;
    for name in [
        "ui_state",
        "open_file",
        "open_paper",
        "ui_action",
        "ui_catalog",
    ] {
        assert!(listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == name));
    }
    let mcp = async |name: &str, args: Value| -> Result<Value> {
        Ok(mcp_request(
            address,
            &bearer,
            &path,
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
        .await?["result"]
            .clone())
    };
    let bad = mcp_request(
        address,
        &bearer,
        &format!("{thread}?post=expired"),
        "tools/call",
        json!({"name":"ui_state","arguments":{}}),
    )
    .await?;
    assert_eq!(bad["result"]["isError"], true);
    for bad in [
        json!({"path":"../file"}),
        json!({"path":".env"}),
        json!({"path":"source.txt","page":1}),
        json!({"path":"source.txt","line":null}),
        json!({"path":"file","thread_id":"other"}),
        json!({"path":"missing","workspace":workspace}),
    ] {
        assert_eq!(mcp("open_file", bad).await?["isError"], true);
    }
    let catalog = mcp("ui_catalog", json!({})).await?;
    let catalog: Value = serde_json::from_str(catalog["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(
        catalog["actions"].as_array().unwrap().len(),
        fuzukue_server_protocol::ui::Action::ALL.len()
    );
    let mut requests = vec![
        ("ui_state", json!({})),
        (
            "ui_action",
            json!({"action":"sidebar_toggle","request_id":"one"}),
        ),
    ];
    for (file, options) in files {
        let mut args = options.clone();
        args["workspace"] = json!(workspace);
        args["path"] = json!(file);
        if let Some(dir) = directory {
            args["working_directory"] = json!(dir);
        }
        if let Some(dir) = directory {
            let mut absolute = args.clone();
            absolute.as_object_mut().unwrap().remove("working_directory");
            absolute["path"] = json!(format!("{dir}/{file}"));
            requests.push(("open_file", absolute));
        }
        requests.push(("open_file", args));
    }
    if directory.is_none() {
        requests.push((
            "open_paper",
            json!({"workspace":workspace,"path":"sample.pdf"}),
        ));
    }
    for (index, (name, args)) in requests.into_iter().enumerate() {
        let client = async {
            let request = frame(&mut peer).await?.context("Missing UI frame")?;
            assert_eq!(request["type"], "ui_requested");
            assert_eq!(request["client_request_id"], "live");
            assert_eq!(request["sequence"], index + 1);
            if name.starts_with("open_") {
                let command = &request["command"];
                assert_eq!(command["kind"], "open");
                for k in ["line", "column", "page"] {
                    assert_eq!(command[k], args[k]);
                }
                assert!(command["locator"]["relative_path"]
                    .as_str()
                    .unwrap()
                    .ends_with(args["path"].as_str().unwrap()));
            }
            let tabs = if name.starts_with("open_") {
                json!([{"tab":index+1,"kind":"document","source":false,"active":true,"pinned":false,"dirty":false}])
            } else {
                json!([])
            };
            let receipt = json!({"sequence":index+1,"status":"applied","tabs":tabs,"blocked":false,
                "window":{"sidebar":true,"search":false,"menu":false,"research":false,"update":false,"right":null}});
            peer.get_mut()
                .write_all(format!("{receipt}\n").as_bytes())
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::try_join!(mcp(name, args.clone()), client)
        })
        .await??;
        assert_eq!(result["isError"], false, "{result}");
        if name=="open_file" && directory.is_some() {
            let changed = mcp("ui_action",json!({"action":"editor_save","tab":index+1,
                "request_id":format!("no-write-{index}")})).await?;
            assert_eq!(changed["isError"],true,"environment file writes must be denied");
        }
        if name != "ui_state" {
            let retry = mcp(name, args).await?;
            if name == "open_paper" {
                assert_eq!(retry["isError"], true);
            } else {
                assert_eq!(retry, result);
            }
        }
    }
    close(&server, &tab, "ui-close").await?;
    assert!(frame(&mut peer).await?.is_none());
    assert_eq!(mcp("ui_state", json!({})).await?["isError"], true);
    runner.abort();
    Ok(())
}
