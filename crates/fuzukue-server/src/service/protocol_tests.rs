use super::{document_tests::fixture, *};
use serde_json::json;
use tokio::{net::TcpStream, time::timeout};

async fn connect(server: Arc<Server>) -> Result<BufReader<TcpStream>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (input, output) = stream.into_split();
        server.client(input, output).await.unwrap();
    });
    Ok(BufReader::new(TcpStream::connect(address).await?))
}

async fn request(io: &mut BufReader<TcpStream>, request: Value) -> Result<()> {
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    io.write_all(&frame).await?;
    Ok(())
}

async fn reply(io: &mut BufReader<TcpStream>) -> Result<Value> {
    let mut frame = String::new();
    timeout(Duration::from_secs(3), io.read_line(&mut frame)).await??;
    Ok(serde_json::from_str(&frame)?)
}

async fn hello(io: &mut BufReader<TcpStream>, offer: Hello) -> Result<Value> {
    let request_frame = Request::Hello { offer };
    request(io, serde_json::to_value(request_frame)?).await?;
    reply(io).await
}

#[tokio::test]
async fn protocol_handshake_accepts_previous_tcp_clients_and_rejects_incompatible_peers(
) -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);

    // The V1 peer sends its first operation without waiting for a greeting.
    let mut old = connect(Arc::clone(&server)).await?;
    request(&mut old, json!({"op":"list_threads"})).await?;
    assert_eq!(
        reply(&mut old).await?,
        json!({"type":"threads", "threads":[]})
    );

    let mut previous = connect(Arc::clone(&server)).await?;
    let offer = Hello {
        protocol_current: negotiation::LEGACY,
        protocol_min: negotiation::LEGACY,
        protocol_max: negotiation::LEGACY,
        ..Hello::local(&[negotiation::DURABLE_REPLAY])
    };
    let response = hello(&mut previous, offer).await?;
    assert_eq!(response["type"], "hello_ack");
    assert_eq!(response["version"], negotiation::LEGACY);
    assert_eq!(response["enabled_capabilities"], json!([]));
    request(&mut previous, json!({"op":"list_threads"})).await?;
    assert_eq!(reply(&mut previous).await?["type"], "threads");

    let mut incompatible = connect(server).await?;
    let response = hello(
        &mut incompatible,
        Hello {
            protocol_current: negotiation::CURRENT + 2,
            protocol_min: negotiation::LEGACY,
            protocol_max: negotiation::CURRENT + 2,
            ..Hello::local(&[])
        },
    )
    .await?;
    assert_eq!(response["type"], "error");
    assert_eq!(response["code"], negotiation::INCOMPATIBLE_VERSION);
    assert!(response["message"]
        .as_str()
        .unwrap()
        .contains("intermediate release"));
    Ok(())
}

#[tokio::test]
async fn protocol_replay_and_request_dedup_survive_reopening_the_server_database() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Replay")?.id;
    let post = json!({"op":"post_message", "thread_id":thread, "client_request_id":"message-1", "text":"Start"});
    let mut connection = connect(Arc::clone(&server)).await?;
    request(&mut connection, post.clone()).await?;
    let accepted = reply(&mut connection).await?;
    assert_eq!(accepted["type"], "accepted");
    assert_eq!(accepted["cursor"], 1);
    request(
        &mut connection,
        json!({"op":"subscribe", "thread_id":thread, "after":0}),
    )
    .await?;
    assert_eq!(reply(&mut connection).await?["event"]["cursor"], 1);
    drop(connection);

    let turn = server
        .store
        .active_turn(&thread)?
        .context("missing admitted turn")?;
    server.checkpoint(
        &turn,
        None,
        Some("prompt-fixture"),
        &[
            EventBody::Progress {
                text: "Working".into(),
                worker_report: None,
            },
            EventBody::Question {
                prompt_id: "prompt-fixture".into(),
                text: "Continue?".into(),
            },
        ],
    )?;
    drop(server);

    let server = Arc::new(fixture(home.path())?);
    let offer = Hello::local(&[negotiation::DURABLE_REPLAY]);
    let mut connection = connect(Arc::clone(&server)).await?;
    let Response::HelloAck { ack } =
        serde_json::from_value(hello(&mut connection, offer.clone()).await?)?
    else {
        panic!("missing hello acknowledgement");
    };
    assert!(offer.accepts(&ack));
    request(&mut connection, post.clone()).await?;
    assert_eq!(reply(&mut connection).await?, accepted);
    let mut conflict = post;
    conflict["text"] = json!("Different");
    request(&mut connection, conflict).await?;
    assert_eq!(reply(&mut connection).await?["code"], "conflict");
    request(
        &mut connection,
        json!({"op":"subscribe", "thread_id":thread, "after":1}),
    )
    .await?;
    assert_eq!(reply(&mut connection).await?["event"]["cursor"], 2);
    assert_eq!(reply(&mut connection).await?["event"]["cursor"], 3);
    drop(connection);

    // Simulate an expired part of the log. Keep the admitted request and current prompt.
    rusqlite::Connection::open(home.path().join("conversations.sqlite3"))?.execute(
        "DELETE FROM events WHERE thread_id = ?1 AND cursor = 2",
        [&thread],
    )?;
    let mut resumed = connect(Arc::clone(&server)).await?;
    hello(&mut resumed, offer).await?;
    request(
        &mut resumed,
        json!({"op":"subscribe", "thread_id":thread, "after":1}),
    )
    .await?;
    let snapshot = reply(&mut resumed).await?;
    assert_eq!(snapshot["type"], "cursor_expired");
    assert_eq!(snapshot["cursor"], 3);
    assert_eq!(snapshot["thread"]["pending"]["id"], "prompt-fixture");
    assert_eq!(snapshot["thread"]["events"].as_array().unwrap().len(), 2);

    let turn = server
        .store
        .active_turn(&thread)?
        .context("missing recovered turn")?;
    server.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "completed".into(),
        }],
    )?;
    assert_eq!(reply(&mut resumed).await?["event"]["cursor"], 4);
    Ok(())
}

#[tokio::test]
async fn conversation_model_choices_and_selection() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut server = fixture(home.path())?;
    server.settings.models.consult = Some("consult-model".into());
    let first = server.store.create("first")?;
    let second = server.store.create("second")?;
    let server = Arc::new(server);
    let mut io = connect(Arc::clone(&server)).await?;
    let ack = hello(&mut io, Hello::local(&[negotiation::CONVERSATION_MODEL_CHOICES])).await?;
    assert!(ack["enabled_capabilities"].as_array().unwrap().iter().any(|v| v == negotiation::CONVERSATION_MODEL_CHOICES));
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":first.id})).await?;
    assert_eq!(reply(&mut io).await?, json!({"type":"conversation_model_choices","models":["fixture","consult-model"],"model":null,"default":"fixture"}));
    request(&mut io, json!({"op":"set_conversation_model","thread_id":first.id,"model":"consult-model"})).await?;
    assert_eq!(reply(&mut io).await?["model"], "consult-model");
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":first.id})).await?;
    assert_eq!(reply(&mut io).await?["model"], "consult-model");
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":second.id})).await?;
    assert_eq!(reply(&mut io).await?["model"], Value::Null);
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":"missing"})).await?;
    assert_eq!(reply(&mut io).await?["type"], "error");
    Ok(())
}

#[tokio::test]
async fn conversation_model_choices_report_claude_image_limit() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut server = fixture(home.path())?;
    server.settings.desk.adapter = Some(toryo_core::AgentAdapter::Claude);
    let thread = server.store.create("Claude desk")?;
    let mut io = connect(Arc::new(server)).await?;
    hello(&mut io, Hello::local(&[negotiation::CONVERSATION_MODEL_CHOICES])).await?;
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":thread.id})).await?;
    assert_eq!(reply(&mut io).await?["claude_image_limit"], fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT);
    Ok(())
}

#[tokio::test]
async fn conversation_alerts_follow_live_completion_and_approvals_across_threads() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let first = server.store.create("approval")?;
    let second = server.store.create("completion")?;
    let mut io = connect(Arc::clone(&server)).await?;
    let ack = hello(&mut io, Hello::local(&[negotiation::CONVERSATION_ALERTS])).await?;
    assert!(ack["enabled_capabilities"].as_array().unwrap().iter().any(|cap| cap == negotiation::CONVERSATION_ALERTS));
    request(&mut io, json!({"op":"watch_conversation_alerts"})).await?;
    assert_eq!(reply(&mut io).await?["type"], "conversation_alerts_ready");

    server.store.admit(&first.id, "first", "wait for approval")?;
    let first_turn = server.store.active_turn(&first.id)?.unwrap();
    server.checkpoint(&first_turn, None, Some("approval-id"), &[EventBody::Approval {
        prompt_id: "approval-id".into(),
        text: "Approve fixture request".into(),
    }])?;
    assert_eq!(reply(&mut io).await?["type"], "conversation_alert");

    server.store.admit(&second.id, "second", "complete a separate conversation")?;
    let second_turn = server.store.active_turn(&second.id)?.unwrap();
    server.checkpoint(&second_turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    assert_eq!(reply(&mut io).await?["type"], "conversation_alert");

    let before_progress = server.store.conversation_event_tail()?;
    server.checkpoint(&first_turn, None, None, &[EventBody::Progress { text: "Still waiting".into(), worker_report: None }])?;
    assert!(!server.store.has_conversation_alert(before_progress, server.store.conversation_event_tail()?)?);
    Ok(())
}
