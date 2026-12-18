use super::*;
use fuzukue_server_protocol::{
    source_reference::{SourceLocation, SourceReference},
    WorkerReport,
};

fn desk(thread: &str, action: Value) -> Value {
    json!({"op":"research_desk", "thread_id":thread, "action":action})
}

fn save(thread: &str, id: &str, revision: u64, content: Value) -> Value {
    desk(
        thread,
        json!({"kind":"save","question_id":id,"expected_revision":revision,"content":content}),
    )
}

fn post(thread: &str, id: &str, request: &str) -> Value {
    desk(
        thread,
        json!({"kind":"post","question_id":id,"expected_revision":1,
        "client_request_id":request,"text":"Explicit message"}),
    )
}

fn get(thread: &str, id: &str, after: u64) -> Value {
    desk(thread, json!({"kind":"get","question_id":id,"after":after}))
}

async fn exchange(io: &mut BufReader<TcpStream>, frame: Value) -> Result<Value> {
    request(io, frame).await?;
    let value = reply(io).await?;
    serde_json::from_value::<Response>(value.clone())?;
    Ok(value)
}

async fn open(server: &Arc<Server>) -> Result<BufReader<TcpStream>> {
    let mut io = connect(server.clone()).await?;
    let offer = Hello::local(&[negotiation::RESEARCH_DESK, negotiation::DURABLE_REPLAY]);
    let ack = hello(&mut io, offer).await?;
    assert!(ack["enabled_capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!(negotiation::RESEARCH_DESK)));
    Ok(io)
}

fn finish(server: &Server, thread: &str, text: &str) -> Result<()> {
    let turn = server.store.active_turn(thread)?.unwrap();
    server.checkpoint(
        &turn,
        None,
        None,
        &[
            EventBody::ReplyDelta {
                text: text.into(),
                document_edit: None,
            },
            EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        ],
    )
}

#[tokio::test]
async fn reconnect_replays_only_accepted_chat_and_preserves_private_edits() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Synthetic")?.id;
    let source = SourceReference::new(
        &thread,
        "memo",
        b"abc",
        SourceLocation::Utf8Span {
            bytes: [0, 2].try_into().unwrap(),
        },
    )
    .unwrap();
    let content =
        json!({"text":"Private question","sources":[source],"open_points":["private point"]});
    let create = save(&thread, "q", 0, content);
    let mut old = connect(server.clone()).await?;
    assert_eq!(
        exchange(&mut old, create.clone()).await?["code"],
        "unsupported_capability"
    );
    let mut io = open(&server).await?;
    let saved = exchange(&mut io, create.clone()).await?;
    assert_eq!(saved["revision"], 1);
    assert_eq!(exchange(&mut io, create).await?, saved);
    assert!(server.store.events_after(&thread, 0)?.is_empty());
    let send = post(&thread, "q", "lost");
    request(&mut io, send.clone()).await?;
    // Wait for the transaction, then abandon the socket without consuming Accepted.
    timeout(Duration::from_secs(3), async {
        while server.store.active_turn(&thread).unwrap().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    drop(io);
    let legacy = exchange(&mut old, json!({"op":"get_thread","thread_id":thread})).await?;
    assert_eq!(
        legacy["thread"]["events"],
        json!([{
            "cursor":1,"type":"user_message","client_request_id":"lost","text":"Explicit message"
        }])
    );
    drop(old);
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    let mut io = open(&server).await?;
    let accepted = exchange(&mut io, send.clone()).await?;
    assert_eq!(
        accepted,
        json!({"type":"accepted","thread_id":thread,"cursor":1})
    );
    finish(&server, &thread, "Original reply")?;
    let page = exchange(&mut io, get(&thread, "q", 1)).await?;
    assert_eq!(page["question"]["content"]["sources"][0], json!(source));
    assert_eq!(page["events"][0]["event"]["text"], "Original reply");
    assert_eq!(page["events"][1]["event"]["outcome"], "completed");
    assert_eq!(page["question"]["latest_cursor"], 3);
    assert_eq!(page["question"]["content"]["reviewed_through"], 0);
    let mut edited = page["question"]["content"].clone();
    edited["open_points"] = json!(["revised"]);
    edited["archived"] = true.into();
    edited["reviewed_through"] = 3.into();
    assert_eq!(
        exchange(&mut io, save(&thread, "q", 1, edited.clone())).await?["revision"],
        2
    );
    assert_eq!(exchange(&mut io, send).await?, accepted);
    let mut archived = post(&thread, "q", "new");
    archived["action"]["expected_revision"] = 2.into();
    assert_eq!(exchange(&mut io, archived).await?["code"], "conflict");
    assert_eq!(
        server.store.regenerate_reply(&thread, 3)?,
        Action::Accepted(4)
    );
    finish(&server, &thread, "Regenerated")?;
    let next = exchange(&mut io, get(&thread, "q", 3)).await?;
    assert_eq!(next["question"]["content"], edited);
    assert_eq!(next["events"][1]["handoff_cursor"], 1);
    assert_eq!(next["events"][1]["revision"], 1);
    assert_eq!(next["events"][1]["turn_cursor"], 4);
    assert_eq!(next["events"][1]["event"]["text"], "Regenerated");
    request(
        &mut io,
        json!({"op":"subscribe","thread_id":thread,"after":3}),
    )
    .await?;
    for link in next["events"].as_array().unwrap() {
        assert_eq!(reply(&mut io).await?["event"], link["event"]);
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_turn_recovers_while_archived_without_a_second_send() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Interrupted")?.id;
    let mut io = open(&server).await?;
    let question = json!({"text":"Draft"});
    exchange(&mut io, save(&thread, "q", 0, question.clone())).await?;
    let send = post(&thread, "q", "once");
    let receipt = exchange(&mut io, send.clone()).await?;
    let turn = server.store.active_turn(&thread)?.unwrap();
    server.checkpoint(&turn, Some(&json!({"desk_backend":"codex"})), None, &[])?;
    let archived = json!({"text":"Draft","archived":true,"reviewed_through":1});
    assert_eq!(
        exchange(&mut io, save(&thread, "q", 1, archived)).await?["revision"],
        2
    );
    drop(io);
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    let recovered = server.store.active_turn(&thread)?.unwrap();
    // This checkpoint must take the interrupted branch without invoking a provider.
    assert!(recovered.desk_backend().is_some());
    jobs::run_desk(&server, recovered).await?;
    let mut io = open(&server).await?;
    assert_eq!(exchange(&mut io, send).await?, receipt);
    let page = exchange(&mut io, get(&thread, "q", 1)).await?;
    assert_eq!(
        page["events"][0]["event"]["worker_report"]["kind"],
        "backend_disconnected"
    );
    assert_eq!(page["events"][1]["event"]["outcome"], "failed");
    assert_eq!(page["question"]["content"]["archived"], true);
    assert_eq!(page["question"]["content"]["reviewed_through"], 1);
    assert_eq!(page["question"]["latest_cursor"], 3);
    assert!(server.store.active_turn(&thread)?.is_none());
    assert_eq!(
        exchange(&mut io, save(&thread, "q", 2, question)).await?["revision"],
        3
    );
    assert_eq!(
        exchange(&mut io, get(&thread, "q", 0)).await?["events"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    Ok(())
}

#[tokio::test]
async fn rejected_posts_and_cross_thread_inputs_leave_no_binding() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let one = server.store.create("One")?.id;
    let two = server.store.create("Two")?.id;
    let mut io = open(&server).await?;
    for key in ["a", "b"] {
        assert_eq!(
            exchange(&mut io, save(&one, key, 0, json!({"text":key}))).await?["revision"],
            1
        );
    }
    assert_eq!(
        exchange(&mut io, get(&two, "a", 0)).await?["code"],
        "not_found"
    );
    assert_eq!(
        exchange(&mut io, post(&two, "a", "same")).await?["code"],
        "not_found"
    );
    let source = SourceReference::new(
        &one,
        "pdf",
        b"sample",
        SourceLocation::PdfPage {
            page: 1.try_into().unwrap(),
        },
    )
    .unwrap();
    for bad in [
        json!({"text":"x","sources":[source]}),
        json!({"text":"x","sources":[{"path":"local.pdf"}]}),
        json!({"text":"x","open_points":[" "]}),
        json!({"text":"x".repeat(MAX_SAVE_BYTES)}),
    ] {
        assert_eq!(
            exchange(&mut io, save(&two, "a", 0, bad)).await?["code"],
            "invalid_request"
        );
    }
    assert_eq!(
        exchange(&mut io, save(&two, "a", 0, json!({"text":"separate"}))).await?["revision"],
        1
    );
    server
        .store
        .insert_attachment(&fuzukue_server_protocol::Attachment {
            id: "file".into(),
            thread_id: two.clone(),
            name: "example".into(),
            media_type: "text/plain".into(),
            size: 3,
            uploaded_at: 0,
        })?;
    let mut foreign = post(&one, "a", "same");
    foreign["action"]["attachment_ids"] = json!(["file"]);
    assert_eq!(exchange(&mut io, foreign).await?["code"], "not_found");
    let mut stale = post(&one, "a", "same");
    stale["action"]["expected_revision"] = 7.into();
    assert_eq!(exchange(&mut io, stale).await?["code"], "conflict");
    assert_eq!(
        exchange(&mut io, post(&one, "a", "worker:1")).await?["code"],
        "invalid_request"
    );
    assert_eq!(
        exchange(&mut io, get(&one, "a", 0)).await?["events"],
        json!([])
    );
    let normal = json!({"op":"post_message","thread_id":one,"client_request_id":"normal","text":"Explicit message"});
    assert_eq!(exchange(&mut io, normal.clone()).await?["cursor"], 1);
    assert_eq!(
        exchange(&mut io, post(&one, "a", "normal")).await?["code"],
        "conflict"
    );
    assert_eq!(
        exchange(&mut io, post(&one, "a", "same")).await?["code"],
        "busy"
    );
    finish(&server, &one, "unrelated")?;
    assert_eq!(
        exchange(&mut io, post(&one, "a", "same")).await?["cursor"],
        4
    );
    assert_eq!(
        exchange(&mut io, post(&one, "b", "same")).await?["code"],
        "conflict"
    );
    let mut plain = normal;
    plain["client_request_id"] = "same".into();
    assert_eq!(exchange(&mut io, plain).await?["code"], "conflict");
    assert_eq!(
        exchange(
            &mut io,
            save(&one, "b", 1, json!({"text":"b","reviewed_through":4}))
        )
        .await?["code"],
        "conflict"
    );
    assert_eq!(
        exchange(&mut io, get(&one, "b", 0)).await?["events"],
        json!([])
    );
    assert_eq!(
        exchange(&mut io, post(&two, "a", "same")).await?["cursor"],
        1
    );
    let list = exchange(&mut io, desk(&one, json!({"kind":"list"}))).await?;
    assert_eq!(list["questions"].as_array().unwrap().len(), 2);
    assert_eq!(list["questions"][0]["latest_cursor"], 4);
    assert_eq!(list["questions"][1]["latest_cursor"], 0);
    Ok(())
}

#[tokio::test]
async fn late_worker_outcome_and_notification_follow_origin_after_todo_completion() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Overlapping work")?.id;
    let mut io = open(&server).await?;
    for key in ["first", "second"] {
        exchange(&mut io, save(&thread, key, 0, json!({"text":"identical"}))).await?;
    }
    assert_eq!(
        exchange(&mut io, post(&thread, "first", "p1")).await?["cursor"],
        1
    );
    let todo = server.store.todo_add(&thread, "Synthetic TODO")?;
    let (job_id, _) = server.store.delegate(
        &thread,
        "sample",
        &json!({"instruction":"synthetic","closes":[todo]}),
        1,
    )?;
    let job = server.store.active_workers()?.pop().unwrap();
    finish(&server, &thread, "Delegated")?;
    let second = exchange(&mut io, post(&thread, "second", "p2")).await?["cursor"]
        .as_u64()
        .unwrap();
    // A report and the result of the first question arrive during the second.
    server.store.checkpoint_worker(
        &job,
        Some(r#"{"reported_outcome":"succeeded"}"#),
        &[EventBody::Progress {
            text: "Finished".into(),
            worker_report: Some(WorkerReport::Outcome {
                job_id: job_id.clone(),
                outcome: "succeeded".into(),
                summary: "Evidence".into(),
                evidence: vec![],
                reason: None,
            }),
        }],
    )?;
    assert!(server.store.finish_worker(
        &job,
        "completed",
        "Report",
        Some(("host", "remote-id")),
        None,
        None
    )?);
    assert!(server.store.todo_list(&thread, false)?.is_empty());
    let turn = server.store.active_turn(&thread)?.unwrap();
    server.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "failed".into(),
        }],
    )?;
    drop(io);
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    assert!(server.store.admit_external_events()?);
    let notice = server.store.active_turn(&thread)?.unwrap();
    assert_eq!(notice.source(), "worker_event");
    finish(&server, &thread, "Desk interpretation")?;
    let mut io = open(&server).await?;
    let first = exchange(&mut io, get(&thread, "first", 0)).await?;
    let events = first["events"].as_array().unwrap();
    assert!(events
        .iter()
        .all(|e| e["handoff_cursor"] == 1 && e["event"]["cursor"] != second));
    assert!(events
        .iter()
        .any(|e| e["event"]["worker_report"]["summary"] == "Evidence"));
    let linked = events
        .iter()
        .find(|e| e["event"]["type"] == "result_linked")
        .unwrap();
    assert_eq!(linked["job_id"], job_id);
    assert_eq!(linked["turn_cursor"], 1);
    assert_eq!(linked["event"]["result_id"], job_id);
    assert_eq!(linked["event"]["job_id"], "remote-id");
    assert_eq!(
        server.store.result_link(&thread, &job_id)?,
        Some(("host".into(), "remote-id".into()))
    );
    assert!(events
        .iter()
        .any(|e| e["turn_cursor"] == notice.cursor && e["event"]["text"] == "Desk interpretation"));
    assert_eq!(first["question"]["content"]["reviewed_through"], 0);
    assert_eq!(first["question"]["content"]["archived"], false);
    let other = exchange(&mut io, get(&thread, "second", 0)).await?;
    assert_eq!(other["events"].as_array().unwrap().len(), 2);
    assert_eq!(other["events"][1]["event"]["outcome"], "failed");
    assert_eq!(other["events"][1]["handoff_cursor"], second);
    Ok(())
}

#[tokio::test]
async fn overview_requires_both_negotiated_capabilities() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let query = json!({"op":"research_overview","after":0});
    let mut old = open(&server).await?;
    assert_eq!(
        exchange(&mut old, query.clone()).await?["code"],
        "unsupported_capability"
    );
    let mut io = connect(server).await?;
    hello(
        &mut io,
        Hello::local(&[negotiation::RESEARCH_DESK, negotiation::RESEARCH_OVERVIEW]),
    )
    .await?;
    assert_eq!(exchange(&mut io, query).await?["page"]["rows"], json!([]));
    Ok(())
}

#[tokio::test]
async fn take_break_requires_negotiation_and_only_admits_one_plain_turn() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let chat = server.store.create("Yulang")?.id;
    let paper = server.store.create("mm-CLT")?.id;
    let id = "1".repeat(32);
    let action = json!({"kind":"take_break", "post":{
        "id":id,"message":"I found a smaller example","context":"Checking · pending"
    }});
    let send = desk(&chat, action.clone());
    let mut old = open(&server).await?;
    assert_eq!(exchange(&mut old, send.clone()).await?["code"], "unsupported_capability");
    let mut io = connect(server.clone()).await?;
    hello(&mut io, Hello::local(&[negotiation::RESEARCH_DESK, negotiation::BREAK_CHAT])).await?;
    let mut invalid = action.clone();
    invalid["post"]["attachment_ids"] = json!(["private"]);
    assert!(serde_json::from_value::<Request>(desk(&chat, invalid)).is_err());
    let accepted = exchange(&mut io, send.clone()).await?;
    assert_eq!(accepted["cursor"], 1);
    assert_eq!(exchange(&mut io, send).await?, accepted);
    let turn = server.store.active_turn(&chat)?.unwrap();
    assert_eq!(turn.text, "I found a smaller example\n\n──\nChecking · pending");
    assert!(turn.attachments.is_empty());
    finish(&server, &chat, "Two bindings!")?;
    let history = json!({"kind":"break_history"});
    assert_eq!(exchange(&mut io, desk(&chat, history.clone())).await?["thread"]["events"][1]["text"], "Two bindings!");
    assert_eq!(exchange(&mut io, desk(&paper, history)).await?["thread"]["events"], json!([]));
    assert!(server.store.todo_list(&chat, true)?.is_empty());
    assert!(server.store.active_workers()?.is_empty());
    assert_eq!(server.store.regenerate_reply(&chat, 3)?, Action::Conflict);
    Ok(())
}
