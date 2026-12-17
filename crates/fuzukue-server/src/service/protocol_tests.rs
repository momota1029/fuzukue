use super::{document_tests::fixture, *};
use serde_json::json;
use tokio::{net::TcpStream, time::timeout};

mod research;

#[tokio::test]
async fn chat_defaults_survive_regenerated_config_and_apply_to_new_chats() -> Result<()> {
    use fuzukue_server_protocol::{ChatDefaults, PermissionMode};

    let home = tempfile::tempdir()?;
    let config_path = home.path().join("config.toml");
    std::fs::write(
        &config_path,
        r#"# Keep the owner settings.
[models]
front = "fixture"
[toryo]
host = "fixture"
project_model = "worker"
distro = "Ubuntu"
user = "worker"
bridge = "/toryo-server"
socket = "/toryo.sock"
owner_key_file = "owner-key"
"#,
    )?;
    let generated_config = std::fs::read_to_string(&config_path)?;
    let server = Arc::new(fixture(home.path())?);
    let (client_stream, server_stream) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(server_stream);
    let serving = server.clone();
    let task = tokio::spawn(async move { serving.client(input, output).await });
    let mut io = BufReader::new(client_stream);
    request(&mut io, json!({"op":"get_chat_defaults"})).await?;
    assert_eq!(
        reply(&mut io).await?["settings"],
        json!(ChatDefaults::default())
    );

    request(&mut io, json!({"op":"create_thread", "title":"Existing"})).await?;
    let existing = reply(&mut io).await?;
    assert_eq!(existing["thread"]["permission_mode"], "accept_edits");

    request(
        &mut io,
        json!({"op":"set_chat_defaults", "default_permission_mode":"plan"}),
    )
    .await?;
    assert_eq!(
        reply(&mut io).await?["settings"]["default_permission_mode"],
        "plan"
    );
    request(
        &mut io,
        json!({"op":"set_chat_defaults", "max_active_jobs_per_thread":8, "toryo_slots_per_workspace":5}),
    )
    .await?;
    let updated = ChatDefaults {
        default_permission_mode: PermissionMode::Plan,
        max_active_jobs_per_thread: 8,
        toryo_slots_per_workspace: 5,
    };
    assert_eq!(reply(&mut io).await?["settings"], json!(updated));
    assert_eq!(server.settings.chat_defaults(), updated);
    assert_eq!(std::fs::read_to_string(&config_path)?, generated_config);
    // The Windows supervisor regenerates this file when it launches a release.
    let next_config = generated_config.replace("front = \"fixture\"", "front = \"next-release\"");
    std::fs::write(&config_path, &next_config)?;
    assert_eq!(
        Settings::load_with_routes(home.path(), None)?.chat_defaults(),
        updated
    );
    let preferences = home.path().join("chat-defaults.toml");
    let saved_defaults = std::fs::read_to_string(&preferences)?;

    request(
        &mut io,
        json!({"op":"set_chat_defaults", "max_active_jobs_per_thread":17}),
    )
    .await?;
    assert_eq!(reply(&mut io).await?["code"], "invalid_request");
    for slots in [0, 9] {
        request(&mut io, json!({"op":"set_chat_defaults", "toryo_slots_per_workspace":slots})).await?;
        assert_eq!(reply(&mut io).await?["code"], "invalid_request");
    }
    assert_eq!(std::fs::read_to_string(&preferences)?, saved_defaults);
    assert_eq!(std::fs::read_to_string(&config_path)?, next_config);
    assert_eq!(server.settings.chat_defaults(), updated);

    request(&mut io, json!({"op":"create_thread", "title":"New"})).await?;
    let new = reply(&mut io).await?;
    assert_eq!(new["thread"]["permission_mode"], "plan");
    let id = new["thread"]["id"]
        .as_str()
        .context("missing new thread id")?;
    assert_eq!(
        server.store.get(id)?.unwrap().permission_mode,
        PermissionMode::Plan
    );
    request(
        &mut io,
        json!({"op":"set_permission_mode", "thread_id":id, "mode":"confirm"}),
    )
    .await?;
    assert_eq!(reply(&mut io).await?["type"], "accepted");
    assert_eq!(
        server.store.get(id)?.unwrap().permission_mode,
        PermissionMode::Confirm
    );

    let id = existing["thread"]["id"]
        .as_str()
        .context("missing existing thread id")?;
    assert_eq!(
        server.store.get(id)?.unwrap().permission_mode,
        PermissionMode::AcceptEdits
    );
    drop(io);
    task.await??;
    Ok(())
}

#[test]
fn managed_tailnet_listener_excludes_non_tailnet_interfaces() {
    let address = managed_tailnet_address("100.94.101.24", 49964).unwrap();
    assert_eq!(address.to_string(), "100.94.101.24:49964");
    for invalid in ["0.0.0.0", "127.0.0.1", "192.168.0.1", "100.128.0.1", "::"] {
        assert!(managed_tailnet_address(invalid, 49964).is_err());
    }
}

#[tokio::test]
async fn native_serve_keeps_loopback_ready_and_authenticates_tailnet_peers() -> Result<()> {
    use fuzukue_server_protocol::enrollment::{tls, Reprovision};
    use tokio::{net::TcpSocket, sync::oneshot};

    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let (ready, mut readiness) = mpsc::channel(1);
    let publish_ready = |address| {
        ready.try_send(address)?;
        Ok(())
    };
    let native = NativeService {
        root: home.path(),
        publish_ready: &publish_ready,
        check_workers: &|| Ok(()),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let client_socket = || -> Result<TcpSocket> {
        let socket = TcpSocket::new_v4()?;
        socket.bind("127.0.0.1:0".parse()?)?;
        Ok(socket)
    };
    let authorized = client_socket()?;
    let unauthorized = client_socket()?;
    let (auth, settings, seed) = remote_enrollment::tests::listener_fixture(
        home.path(), address, authorized.local_addr()?, unauthorized.local_addr()?,
    );
    let (start_tailnet, start) = oneshot::channel();
    let (tailnet_ready, bound) = oneshot::channel();
    let serve = server.serve_with_tailnet(Some(&native), |clients| async move {
        start.await?;
        tailnet_ready.send(()).map_err(|_| anyhow::anyhow!("listener test ended"))?;
        forward_tailnet(listener, Arc::new(auth), clients).await
    });
    let exercise = async move {
        let local = readiness.recv().await.context("Native loopback never became ready")?;
        assert!(local.ip().is_loopback());
        assert_ne!(local, address);
        let mut loopback = BufReader::new(TcpStream::connect(local).await?);
        request(&mut loopback, json!({"op":"list_threads"})).await?;
        assert_eq!(reply(&mut loopback).await?["type"], "threads");

        start_tailnet.send(()).map_err(|_| anyhow::anyhow!("tailnet listener was not started"))?;
        bound.await?;
        let socket = authorized.connect(address).await?;
        let stream = tls::authenticate(socket, &settings, &seed).await?;
        let mut remote = BufReader::new(stream);
        assert_eq!(hello(&mut remote, Hello::local(&[])).await?["type"], "hello_ack");
        request(&mut remote, json!({"op":"list_threads"})).await?;
        assert_eq!(reply(&mut remote).await?["type"], "threads");

        let socket = unauthorized.connect(address).await?;
        let error = tls::authenticate(socket, &settings, &seed).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<Reprovision>().map(|error| error.0),
            Some("The server denied this enrollment"),
        );
        request(&mut loopback, json!({"op":"list_threads"})).await?;
        assert_eq!(reply(&mut loopback).await?["type"], "threads");

        std::fs::write(native.root.join("native-force-stop"), b"")?;
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(8), async { tokio::try_join!(serve, exercise) }).await??;
    Ok(())
}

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

async fn request(io: &mut (impl AsyncWrite + Unpin), request: Value) -> Result<()> {
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    io.write_all(&frame).await?;
    Ok(())
}

async fn reply(io: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Value> {
    let mut frame = String::new();
    timeout(Duration::from_secs(3), io.read_line(&mut frame)).await??;
    Ok(serde_json::from_str(&frame)?)
}

async fn hello(
    io: &mut (impl tokio::io::AsyncBufRead + AsyncWrite + Unpin),
    offer: Hello,
) -> Result<Value> {
    let request_frame = Request::Hello { offer };
    request(io, serde_json::to_value(request_frame)?).await?;
    reply(io).await
}

#[tokio::test]
async fn writing_queries_require_negotiation_before_document_resolution() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let build = fuzukue_server_protocol::PdfRevision::from_build(b"pdf", b"sync");
    let (client, transport) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(transport);
    let mut client = BufReader::new(client);
    let exercise = async {
        let offer = Hello::local(&[]).with_writing();
        let ack = hello(&mut client, offer).await?;
        assert_eq!(ack["enabled_capabilities"], json!(Hello::local(&[]).with_writing().capabilities));
        for frame in [
            json!({"op":"locate_pdf","document":"pdf","pdf_revision":build,"page":0,"x":0.5,"y":0.25}),
            json!({"op":"locate_source_in_pdf","document":"pdf","pdf_revision":build,"file":"main.tex","line":3}),
            json!({"op":"search_citations","document":"root","query":"foo","limit":8}),
            json!({"op":"check_citations","document":"root"}),
            json!({"op":"list_citation_locations","document":"root","key":"a","offset":0}),
            json!({"op":"list_citation_literature","document":"root","key":"a","bib_file":"book.bib","offset":0}),
        ] {
            let query: Request = serde_json::from_value(frame.clone())?;
            let capability = query.writing_capability().unwrap();
            request(&mut client, frame).await?;
            let response = reply(&mut client).await?;
            if negotiation::WritingCapabilities::IMPLEMENTED.supports(capability) {
                assert_eq!(response["code"], "not_found");
            } else {
                assert_eq!(response["code"], "unsupported_capability");
                assert_eq!(response["message"], format!("{capability} is not implemented"));
            }
            // Exercise the gated branch separately. Only the server resolves IDs.
            let response = server.document_request(query).await;
            assert!(matches!(response, Response::Error { code, .. } if code == "not_found"));
        }
        drop(client);
        Ok(())
    };
    tokio::try_join!(server.client(input, output), exercise)?;
    Ok(())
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
async fn desk_text_reaches_the_subscriber_before_turn_completion() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let thread = server.store.create("Streaming reply")?.id;
    let (client, transport) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(transport);
    let mut client = BufReader::new(client);
    let exercise = async {
        let ack = hello(&mut client, Hello::local(&[negotiation::DESK_REPLY_PREVIEW])).await?;
        assert_eq!(ack["enabled_capabilities"], json!([negotiation::DESK_REPLY_PREVIEW]));
        request(&mut client, json!({
            "op":"post_message", "thread_id":thread, "client_request_id":"stream", "text":"Start",
        })).await?;
        assert_eq!(reply(&mut client).await?["type"], "accepted");
        request(&mut client, json!({"op":"subscribe", "thread_id":thread, "after":0})).await?;
        assert_eq!(reply(&mut client).await?["event"]["type"], "user_message");
        let turn = server.store.active_turn(&thread)?.context("Missing active turn")?;
        for (text, replace) in [("Hello", true), (" there", false)] {
            server.checkpoint(&turn, None, None, &[EventBody::ReplyPreview {
                text: text.into(),
                replace,
            }])?;
            let event = reply(&mut client).await?;
            assert_eq!(event["event"]["type"], "reply_preview");
            assert_eq!(event["event"]["text"], text);
            assert_eq!(event["event"]["replace"], replace);
            assert!(server.store.active_turn(&thread)?.is_some());
        }
        server.checkpoint(&turn, None, None, &[EventBody::TurnFinished {
            outcome: "completed".into(),
        }])?;
        assert_eq!(reply(&mut client).await?["event"]["type"], "turn_finished");
        drop(client);
        Ok(())
    };
    tokio::try_join!(server.client(input, output), exercise)?;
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
    server.store.set_conversation(&first.id, &crate::store::Conversation {
        id: "old-session".into(),
        runtime: crate::desk::Desk::runtime(server.settings.desk.adapter).into(),
        fast: false,
        model_provider: None,
        model: Some("previous-default".into()),
        effort: None,
    })?;
    let server = Arc::new(server);
    let mut io = connect(Arc::clone(&server)).await?;
    let ack = hello(&mut io, Hello::local(&[negotiation::CONVERSATION_MODEL_CHOICES])).await?;
    assert!(ack["enabled_capabilities"].as_array().unwrap().iter().any(|v| v == negotiation::CONVERSATION_MODEL_CHOICES));
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":first.id})).await?;
    assert_eq!(reply(&mut io).await?, json!({"type":"conversation_model_choices","models":["fixture","consult-model"],"model":null,"default":"fixture","current":"previous-default"}));
    request(&mut io, json!({"op":"set_conversation_model","thread_id":first.id,"model":"consult-model"})).await?;
    assert_eq!(reply(&mut io).await?["model"], "consult-model");
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":first.id})).await?;
    let choices = reply(&mut io).await?;
    assert_eq!(choices["model"], "consult-model");
    assert!(choices.get("current").is_none());
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":second.id})).await?;
    assert_eq!(reply(&mut io).await?["model"], Value::Null);
    request(&mut io, json!({"op":"get_conversation_model_choices","thread_id":"missing"})).await?;
    assert_eq!(reply(&mut io).await?["type"], "error");
    Ok(())
}

#[tokio::test]
async fn role_model_settings_inherit_and_persist_per_conversation() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let first = server.store.create("First")?.id;
    let second = server.store.create("Second")?.id;
    server.store.set_conversation_model(&first, Some("legacy-front"))?;
    server.store.admit(&first, "active", "This turn is already running")?;

    let mut io = connect(Arc::clone(&server)).await?;
    let ack = hello(&mut io, Hello::local(&[negotiation::ROLE_MODEL_SETTINGS])).await?;
    assert_eq!(ack["enabled_capabilities"], json!([negotiation::ROLE_MODEL_SETTINGS]));

    request(&mut io, json!({"op":"get_role_model_settings","thread_id":first})).await?;
    let settings = reply(&mut io).await?;
    assert_eq!(settings["defaults"].as_object().unwrap().len(), 5);
    assert_eq!(settings["overrides"]["front"]["model"], "legacy-front");
    assert_eq!(settings["overrides"].as_object().unwrap().len(), 1);
    let light = &settings["defaults"]["light"];

    request(&mut io, json!({"op":"set_role_model","role":"light","selection":light})).await?;
    assert_eq!(reply(&mut io).await?["defaults"]["light"], *light);
    request(&mut io, json!({"op":"set_role_model","thread_id":first,"role":"light","selection":light})).await?;
    assert_eq!(reply(&mut io).await?["overrides"]["light"], *light);
    let mut changed = server.default_role_model(ModelRole::Light)?;
    changed.effort = Some("high".into());
    server.store.set_role_model(None, ModelRole::Light, Some(&changed))?;
    assert_eq!(server.resolve_role_model(&second, ModelRole::Light)?, changed);
    assert_ne!(server.resolve_role_model(&first, ModelRole::Light)?, changed);

    let legacy_front = server.resolve_role_model(&first, ModelRole::Front)?;
    let changed_front = ConversationModelSelection {
        automatic: false,
        fast: Default::default(),
        backend: Some(fuzukue_server_protocol::ConversationBackend::Claude),
        model: "fixture-sonnet".into(),
        effort: Some("high".into()),
    };
    server.store.set_role_model(None, ModelRole::Front, Some(&changed_front))?;
    assert_eq!(server.resolve_role_model(&second, ModelRole::Front)?, changed_front);
    assert_eq!(server.resolve_role_model(&first, ModelRole::Front)?, legacy_front);
    request(&mut io, json!({"op":"get_role_model_settings","thread_id":first})).await?;
    let settings = reply(&mut io).await?;
    assert_eq!(settings["overrides"]["front"], json!(legacy_front));
    assert_eq!(settings["defaults"]["front"], json!(changed_front));

    request(&mut io, json!({"op":"set_role_model","thread_id":first,"role":"front","selection":null})).await?;
    let settings = reply(&mut io).await?;
    assert!(settings["overrides"].get("front").is_none());
    assert_eq!(server.resolve_role_model(&first, ModelRole::Front)?, changed_front);
    assert!(server.store.active_turn(&first)?.is_some());

    let reopened = fixture(home.path())?;
    assert_eq!(reopened.resolve_role_model(&second, ModelRole::Light)?, changed);
    assert_eq!(
        json!(reopened.resolve_role_model(&first, ModelRole::Light)?),
        *light
    );
    assert_eq!(reopened.resolve_role_model(&first, ModelRole::Front)?, changed_front);
    assert!(reopened.store.role_model(Some(&second), ModelRole::Light)?.is_none());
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

    server.checkpoint(&first_turn, None, None, &[EventBody::WorkerStatus {
        job_id: "job".into(), workspace: "workspace".into(), status: "completed".into(),
        title: None, model: None,
    }])?;
    assert_eq!(reply(&mut io).await?["type"], "conversation_alert");

    let before_progress = server.store.conversation_event_tail()?;
    server.checkpoint(&first_turn, None, None, &[
        EventBody::Progress { text: "Still waiting".into(), worker_report: None },
        EventBody::WorkerStatus {
            job_id: "job".into(), workspace: "workspace".into(), status: "running".into(),
            title: None, model: None,
        },
    ])?;
    assert!(!server.store.has_conversation_alert(before_progress, server.store.conversation_event_tail()?)?);
    Ok(())
}

#[tokio::test]
async fn title_updates_are_delivered_without_a_conversation_alert() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("New chat")?;
    server.store.admit(&thread.id, "first", "First question")?;
    let turn = server.store.active_turn(&thread.id)?.unwrap();
    assert!(server.store.checkpoint_with_title_claim(&turn, None, None, &[
        EventBody::ReplyDelta { text: "First answer".into(), document_edit: None },
        EventBody::TurnFinished { outcome: "completed".into() },
    ], true)?);
    let mut io = connect(Arc::clone(&server)).await?;
    hello(&mut io, Hello::local(&[negotiation::CONVERSATION_ALERTS, negotiation::CHAT_TITLE_UPDATES])).await?;
    request(&mut io, json!({"op":"watch_conversation_alerts"})).await?;
    assert_eq!(reply(&mut io).await?["type"], "conversation_alerts_ready");
    assert_eq!(reply(&mut io).await?["titles"][thread.id.as_str()], "New chat");

    assert!(server.store.save_generated_title(&thread.id, "Generated title")?);
    server.announce_changes();
    let update = reply(&mut io).await?;
    assert_eq!(update["type"], "thread_titles");
    assert_eq!(update["titles"][thread.id.as_str()], "Generated title");
    Ok(())
}

#[tokio::test]
async fn client_update_push_catchup_and_signed_tls_download() -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use fuzukue_server_protocol::{
        enrollment::tls,
        signed_update::{hash, Artifact, Channel, Protocol, Release, Role, SignedChannel, LINUX_X64, ORDER, SCHEMA, WINDOWS_LAUNCHER, WINDOWS_X64},
        update::ClientIdentity,
    };
    use ring::signature::{Ed25519KeyPair, KeyPair as _};
    use std::fs;

    async fn connect(server: Arc<Server>) -> Result<BufReader<tokio::io::DuplexStream>> {
        let (client, stream) = tokio::io::duplex(4096);
        let (input, output) = tokio::io::split(stream);
        tokio::spawn(async move { server.client(input, output).await.unwrap() });
        Ok(BufReader::new(client))
    }

    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let feed = home.path().join("feed");
    let revision = "b".repeat(40);
    let root = feed.join("releases").join(&revision);
    let windows_bytes = vec![0x5a; 160 * 1024];
    let platform_bytes = |platform| if platform == WINDOWS_X64 { windows_bytes.as_slice() } else { b"linux".as_slice() };
    let mut release = Release {
        schema: SCHEMA,
        revision: revision.clone(),
        protocol: Protocol { current: negotiation::CURRENT, min: negotiation::LEGACY, max: negotiation::CURRENT },
        artifacts: Vec::new(),
        windows_launcher: None,
        windows_enrollment: Vec::new(),
    };
    for platform in [LINUX_X64, WINDOWS_X64] {
        for role in ORDER {
            for file in platform.files(role) {
                let bytes = platform_bytes(platform);
                let artifact = Artifact {
                    platform, role, file, size: bytes.len() as u64, sha256: hash(bytes),
                };
                let path = artifact.path(&root);
                fs::create_dir_all(path.parent().unwrap())?;
                fs::write(path, bytes)?;
                release.artifacts.push(artifact);
            }
        }
    }
    let launcher_bytes = b"Write-Output 'test launcher'\n";
    let launcher = Artifact {
        platform: WINDOWS_X64,
        role: Role::Server,
        file: WINDOWS_LAUNCHER.into(),
        size: launcher_bytes.len() as u64,
        sha256: hash(launcher_bytes),
    };
    fs::write(launcher.path(&root), launcher_bytes)?;
    release.windows_launcher = Some(launcher);
    let manifest = serde_json::to_vec(&release)?;
    fs::write(root.join("manifest.json"), &manifest)?;
    let key = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    let public = home.path().join("trusted-public-key");
    fs::write(&public, key.public_key().as_ref())?;
    let pointer = feed.join("channels/dogfood/manifest.json");
    fs::create_dir_all(pointer.parent().unwrap())?;
    let payload = serde_json::to_vec(&Channel {
        schema: SCHEMA, name: "dogfood".into(), sequence: 8,
        revision: revision.clone(), manifest_sha256: hash(&manifest),
    })?;
    let envelope = SignedChannel {
        payload: STANDARD.encode(&payload), signature: STANDARD.encode(key.sign(&payload).as_ref()),
    };

    let identity = |platform, sequence| ClientIdentity {
        platform, sequence, revision: "a".repeat(40), build_id: "a".repeat(40),
    };
    let mut windows = connect(Arc::clone(&server)).await?;
    let mut linux = connect(Arc::clone(&server)).await?;
    for (socket, platform) in [(&mut windows, WINDOWS_X64), (&mut linux, LINUX_X64)] {
        let ack = hello(socket, Hello::local(&[negotiation::CLIENT_PUSH_UPDATE])).await?;
        assert_eq!(ack["version"], 3);
        request(socket, serde_json::to_value(Request::WatchClientUpdates { client: identity(platform, 7) })?).await?;
        assert_eq!(reply(socket).await?, json!({"type":"client_updates_ready","update":null}));
    }

    fs::write(&pointer, serde_json::to_vec(&envelope)?)?;
    let config = serde_json::from_value(json!({
        "feed": feed, "trusted_public_key": public, "channel": "dogfood"
    }))?;
    let watcher = {
        let server = Arc::clone(&server);
        tokio::spawn(async move { server.client_updates.watch_feed(config).await })
    };
    for (socket, platform) in [(&mut windows, WINDOWS_X64), (&mut linux, LINUX_X64)] {
        let response: Response = serde_json::from_value(reply(socket).await?)?;
        let Response::UpdateAvailable { update } = response else { panic!("Missing update push") };
        assert_eq!(update.platform, platform);
        assert_eq!(update.sequence, 8);
        assert_eq!(update.revision, revision);
        assert_eq!(update.sha256, hash(platform_bytes(platform)));
        assert!(update.location.ends_with(&platform.files(fuzukue_server_protocol::signed_update::Role::Client)[0]));
    }

    for (sequence, available) in [(7, true), (8, false)] {
        let mut offline = connect(Arc::clone(&server)).await?;
        hello(&mut offline, Hello::local(&[negotiation::CLIENT_PUSH_UPDATE])).await?;
        request(&mut offline, serde_json::to_value(Request::WatchClientUpdates { client: identity(WINDOWS_X64, sequence) })?).await?;
        let response = reply(&mut offline).await?;
        assert_eq!(response["type"], "client_updates_ready");
        assert_eq!(!response["update"].is_null(), available);
    }

    let mut v2 = connect(Arc::clone(&server)).await?;
    let ack = hello(&mut v2, Hello {
        protocol_current: 2, protocol_max: 2,
        ..Hello::local(&[negotiation::DURABLE_REPLAY])
    }).await?;
    assert_eq!(ack["version"], 2);
    assert_eq!(ack["enabled_capabilities"], json!([negotiation::DURABLE_REPLAY]));
    request(&mut v2, json!({"op":"list_threads"})).await?;
    assert_eq!(reply(&mut v2).await?["type"], "threads");

    let artifact_path = release.client_artifact(WINDOWS_X64).unwrap().path(&root);
    for truncated in [false, true] {
        let expected = if truncated {
            let prefix = &windows_bytes[..96 * 1024];
            fs::write(&artifact_path, prefix)?;
            prefix
        } else {
            windows_bytes.as_slice()
        };
        let enrollment = tempfile::tempdir()?;
        let (client_io, server_io) = tokio::io::duplex(4096);
        let (auth, settings, peer, seed) = remote_enrollment::tests::fixture(enrollment.path());
        let serve = async {
            let (stream, id) = auth.authenticate_peer(server_io, &peer, async { Ok(true) }).await?;
            let (input, output) = tokio::io::split(stream);
            server.client_with_shutdown(input, output, &RwLock::new(false), Access::Enrolled(&auth, id)).await
        };
        let fetch = async {
            let stream = tls::authenticate(client_io, &settings, &seed).await?;
            let mut download = BufReader::new(stream);
            hello(&mut download, Hello::local(&[negotiation::CLIENT_PUSH_UPDATE])).await?;
            request(&mut download, serde_json::to_value(Request::FetchClientUpdate { platform: WINDOWS_X64, sequence: 8 })?).await?;
            let Response::ClientUpdateMetadata { metadata } = serde_json::from_value(reply(&mut download).await?)? else {
                panic!("Missing signed metadata");
            };
            assert!(metadata.verify("dogfood", &[0; 32]).unwrap_err().to_string().contains("invalid channel signature"));
            let mut tampered = metadata.clone();
            tampered.release.push(' ');
            assert!(tampered.verify("dogfood", key.public_key().as_ref()).unwrap_err().to_string().contains("manifest SHA-256 mismatch"));
            let (_, release) = metadata.verify("dogfood", key.public_key().as_ref())?;
            let artifact = release.client_artifact(WINDOWS_X64).unwrap();
            let mut bytes = Vec::new();
            loop {
                match serde_json::from_value(reply(&mut download).await?)? {
                    Response::ClientUpdateChunk { data } => bytes.extend(STANDARD.decode(data)?),
                    Response::ClientUpdateComplete if !truncated => break,
                    Response::Error { code, message } if truncated => {
                        assert_eq!(code, "client_update_unavailable");
                        assert!(message.contains("client artifact"));
                        break;
                    }
                    response => panic!("Unexpected download response: {response:?}"),
                }
            }
            assert_eq!(bytes, expected);
            assert_eq!(download.read(&mut [0]).await?, 0, "Expected a clean TLS close");
            if !truncated {
                artifact.copy_verified(bytes.as_slice(), std::io::sink())?;
                bytes[0] ^= 1;
                assert!(artifact.copy_verified(bytes.as_slice(), std::io::sink()).unwrap_err().to_string().contains("SHA-256 mismatch"));
            }
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(8), async { tokio::try_join!(serve, fetch) }).await??;
    }
    watcher.abort();
    Ok(())
}

#[tokio::test]
async fn protocol_history_pages_preserve_legacy_snapshot_and_resume_after_live_append() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let id = server.store.create("Paged conversation")?.id;
    for number in 0..40 {
        server.store.admit(&id, &format!("old-{number}"), "An earlier question")?;
        let turn = server.store.active_turn(&id)?.unwrap();
        server.checkpoint(&turn, None, None, &[
            EventBody::ReplyDelta { text: "An earlier reply".into(), document_edit: None },
            EventBody::TurnFinished { outcome: "completed".into() },
        ])?;
    }
    let page_request = json!({"op":"get_thread_page", "thread_id":id});
    let mut legacy = connect(Arc::clone(&server)).await?;
    request(&mut legacy, page_request.clone()).await?;
    assert_eq!(reply(&mut legacy).await?["code"], "unsupported_capability");
    request(&mut legacy, json!({"op":"get_thread", "thread_id":id})).await?;
    assert_eq!(reply(&mut legacy).await?["thread"]["events"].as_array().unwrap().len(), 120);

    let offer = Hello::local(&[
        negotiation::DOCUMENT_EVENTS, negotiation::DURABLE_REPLAY, negotiation::THREAD_HISTORY_PAGES,
    ]);
    let mut client = connect(Arc::clone(&server)).await?;
    let Response::HelloAck { ack } = serde_json::from_value(hello(&mut client, offer.clone()).await?)? else {
        panic!("Missing HelloAck");
    };
    assert_eq!(ack.version, 3);
    assert!(ack.supports(negotiation::THREAD_HISTORY_PAGES));
    request(&mut client, page_request).await?;
    let Response::ThreadPage { page } = serde_json::from_value(reply(&mut client).await?)? else {
        panic!("Missing initial history page");
    };
    assert_eq!(page.older, Some(97));
    assert_eq!(page.thread.events.len(), 24);
    assert_eq!(page.thread.events.last().unwrap().cursor, 120);

    request(&mut client, serde_json::to_value(Request::OpenEditorTab {
        target: fuzukue_server_protocol::EditorTabTarget::Conversation { thread_id: id.clone() },
        client_request_id: "open".into(),
    })?).await?;
    let Response::EditorTabChanged { tab: Some(tab) } = serde_json::from_value(reply(&mut client).await?)? else {
        panic!("Missing editor tab");
    };
    server.store.admit(&id, "new", "Stream while opening")?;
    let turn = server.store.active_turn(&id)?.unwrap();
    server.checkpoint(&turn, None, None, &[
        EventBody::ReplyDelta { text: "First delta".into(), document_edit: None },
    ])?;
    let subscribe = |after| serde_json::to_value(Request::SubscribeEditorTabWithDocumentEvents {
        tab: tab.clone(), thread_id: id.clone(), after,
    });
    request(&mut client, subscribe(120)?).await?;
    assert_eq!(reply(&mut client).await?["event"]["cursor"], 121);
    assert_eq!(reply(&mut client).await?["event"]["cursor"], 122);
    drop(client);

    let mut older = connect(Arc::clone(&server)).await?;
    hello(&mut older, offer.clone()).await?;
    request(&mut older, json!({"op":"get_thread_page", "thread_id":id, "before":page.older})).await?;
    let Response::ThreadPage { page } = serde_json::from_value(reply(&mut older).await?)? else {
        panic!("Missing older page");
    };
    assert!(page.older.is_none());
    assert_eq!(page.thread.events.len(), 96);
    assert_eq!(page.thread.events.last().unwrap().cursor, 96);

    let mut resumed = connect(server.clone()).await?;
    hello(&mut resumed, offer).await?;
    request(&mut resumed, subscribe(122)?).await?;
    server.checkpoint(&turn, None, None, &[
        EventBody::ReplyDelta { text: " after reconnect".into(), document_edit: None },
        EventBody::TurnFinished { outcome: "completed".into() },
    ])?;
    assert_eq!(reply(&mut resumed).await?["event"]["cursor"], 123);
    assert_eq!(reply(&mut resumed).await?["event"]["cursor"], 124);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn running_work_protocol_requires_a_query_bound_owner_proof() -> Result<()> {
    use fuzukue_server_protocol::RunningWorkQuery;
    use ring::hmac;

    let home = tempfile::tempdir()?;
    let credential = home.path().join("fixture-key");
    std::fs::write(&credential, "fixture-status-owner-key")?;
    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&format!(
        "port = 0\n[models]\nfront = 'test'\n[[toryo]]\nhost = 'fixture'\nproject_model = 'test'\nowner_key_file = {:?}\n[toryo.connection]\nkind = 'this_pc'\nendpoint = {:?}\n",
        credential, home.path().join("absent.sock"),
    ))?;
    let server = Arc::new(server);
    let query = RunningWorkQuery::default();
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"fixture-status-owner-key");
    let mut first = connect(Arc::clone(&server)).await?;
    request(&mut first, json!({"op":"running_work_challenge"})).await?;
    let nonce: [u8; 32] = serde_json::from_value(reply(&mut first).await?["nonce"].clone())?;
    let sig = hmac::sign(&key, &query.proof_message(&nonce));
    request(&mut first, json!({
        "op":"running_work_status","proof":sig.as_ref(),"query":{"job_id":"other","language":"en"},
    })).await?;
    assert_eq!(reply(&mut first).await?["code"], "unauthorized");

    let mut second = connect(Arc::clone(&server)).await?;
    request(&mut second, json!({"op":"running_work_challenge"})).await?;
    let nonce: [u8; 32] = serde_json::from_value(reply(&mut second).await?["nonce"].clone())?;
    let sig = hmac::sign(&key, &query.proof_message(&nonce));
    request(&mut second, json!({"op":"running_work_status","proof":sig.as_ref(),"query":query})).await?;
    let response = reply(&mut second).await?;
    assert_eq!(response["type"], "running_work_status", "{response}");
    assert_eq!(response["report"]["unavailable"][0]["host"], "fixture");
    assert_eq!(response["report"]["language"], "en");

    let mut replay = connect(server).await?;
    request(&mut replay, json!({"op":"running_work_status","proof":sig.as_ref(),"query":query})).await?;
    assert_eq!(reply(&mut replay).await?["code"], "unauthorized");
    Ok(())
}

#[tokio::test]
async fn running_work_language_is_loaded_from_disk_and_can_be_overridden() -> Result<()> {
    use fuzukue_server_protocol::RunningWorkQuery;

    let home = tempfile::tempdir()?;
    std::fs::write(home.path().join("config.toml"), format!(r#"
running_work_language = "ja"
default_workspace = "fixture"
[models]
front = "fixture"
[toryo]
host = "fixture"
project_model = "fixture"
owner_key_file = "missing-fixture-key"
[toryo.connection]
kind = "this_pc"
endpoint = {:?}
"#, home.path().join("absent.sock")))?;
    let mut server = fixture(home.path())?;
    server.settings = Settings::load_with_routes(home.path(), None)?;
    assert_eq!(server.running_work_status(None, RunningWorkQuery::default()).await?.language, "ja");
    assert_eq!(server.running_work_status(None, RunningWorkQuery {
        language: Some("en".into()),
        ..RunningWorkQuery::default()
    }).await?.language, "en");
    Ok(())
}

#[tokio::test]
async fn followups_and_live_activity_require_negotiation_and_skip_history() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let id = server.store.create("Queue")?.id;
    server.store.admit(&id, "test", "start")?;
    let turn = server.store.active_turn(&id)?.unwrap();
    let queue = json!({
        "op":"change_followup","thread_id":id,"turn_cursor":1,"id":"test-2",
        "change":{"action":"queue","text":"correction"}
    });
    let watch = json!({"op":"watch_open_work","thread_id":id});
    let mut old = connect(server.clone()).await?;
    request(&mut old, queue.clone()).await?;
    assert_eq!(reply(&mut old).await?["code"], "unsupported_capability");
    let mut client = connect(server.clone()).await?;
    hello(&mut client, Hello::local(&[negotiation::CHAT_FOLLOWUPS])).await?;
    let mut subscriber = connect(server.clone()).await?;
    hello(&mut subscriber, Hello::local(&[negotiation::CHAT_FOLLOWUPS, negotiation::DESK_ACTIVITY])).await?;
    request(&mut subscriber, watch.clone()).await?;
    assert_eq!(reply(&mut subscriber).await?["work"]["desk"]["followups"], json!([]));
    request(&mut client, queue).await?;
    assert_eq!(reply(&mut client).await?["type"], "accepted");
    assert_eq!(reply(&mut subscriber).await?["work"]["desk"]["followups"][0]["text"], "correction");
    let mut tracking = crate::desk::activity::Tracking::new(&server, &turn);
    let command = json!({"item":{"type":"commandExecution","id":"1","command":"cargo test"}});
    tracking.observe("item/started", &command);
    assert_eq!(reply(&mut subscriber).await?["work"]["desk"]["activity"]["kind"], "tests");
    request(&mut old, watch).await?;
    let legacy = reply(&mut old).await?;
    assert!(legacy["work"]["desk"].get("activity").is_none());
    assert!(legacy["work"]["desk"].get("followups").is_none());
    tracking.observe("item/started", &json!({"item":{"type":"webSearch","id":"2"}}));
    assert_eq!(reply(&mut subscriber).await?["work"]["desk"]["activity"]["kind"], "search");
    tracking.observe("item/completed", &json!({"item":{"id":"2"}}));
    assert_eq!(reply(&mut subscriber).await?["work"]["desk"]["activity"]["kind"], "tests");
    drop(tracking);
    assert!(reply(&mut subscriber).await?["work"]["desk"].get("activity").is_none());
    assert_eq!(server.store.events_after(&id, 0)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn dependency_states_require_job_orchestration_negotiation() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = Arc::new(fixture(home.path())?);
    let thread = server.store.create("Queue")?.id;
    server.store.admit(&thread, "test", "start")?;
    let (parent, _) = server.store.delegate(&thread, "ws", &json!({"instruction":"First"}), 1)?;
    server.store.delegate(&thread, "ws", &json!({"instruction":"Second","after":[parent]}), 1)?;
    for (enabled, expected) in [(false, "queued"), (true, "waiting_dependency")] {
        let mut client = connect(server.clone()).await?;
        if enabled {
            hello(&mut client, Hello::local(&[negotiation::JOB_ORCHESTRATION])).await?;
        }
        request(&mut client, json!({"op":"watch_open_work","thread_id":thread})).await?;
        let work = reply(&mut client).await?;
        assert_eq!(work["work"]["jobs"][0]["state"], "queued");
        assert_eq!(work["work"]["jobs"][1]["state"], expected);
    }
    Ok(())
}

#[tokio::test]
async fn fast_migrates_old_rows_and_preserves_inheritance_and_legacy_effort_edits() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let thread = server.store.create("Legacy")?.id;
    drop(server);
    {
        let db = rusqlite::Connection::open(home.path().join("conversations.sqlite3"))?;
        db.execute_batch(
            "ALTER TABLE role_models DROP COLUMN fast;
             ALTER TABLE role_models DROP COLUMN automatic;
             ALTER TABLE desk_conversations DROP COLUMN fast;
             ALTER TABLE conversation_models DROP COLUMN fast;
             ALTER TABLE conversation_models DROP COLUMN automatic;
             INSERT INTO role_models(scope, role, backend, model) VALUES ('', 'heavy', 'codex', 'old');"
        )?;
        db.execute("INSERT INTO conversation_models(thread_id, model) VALUES (?1, 'legacy')", [&thread])?;
    }
    let server = fixture(home.path())?;
    let old = server.default_role_model(ModelRole::Heavy)?;
    assert_eq!(json!(old), json!({"backend":"codex","model":"old"}));
    assert_eq!(server.resolve_role_model(&thread, ModelRole::Front)?.model, "legacy");
    let mut choice = old.clone();
    choice.automatic = true;
    choice.fast = FastMode::Auto;
    for role in ModelRole::ALL {
        server.store.set_role_model(None, role, Some(&choice))?;
        server.store.set_role_model(Some(&thread), role, Some(&old))?;
    }
    let reopened = fixture(home.path())?;
    for role in ModelRole::ALL {
        assert_eq!(reopened.resolve_role_model(&thread, role)?, old);
        reopened.store.set_role_model(Some(&thread), role, None)?;
        assert_eq!(reopened.resolve_role_model(&thread, role)?, choice);
        let explicit = ConversationModelSelection { fast: FastMode::On, ..old.clone() };
        reopened.store.set_role_model(Some(&thread), role, Some(&explicit))?;
        assert_eq!(reopened.resolve_role_model(&thread, role)?, explicit);
    }
    let server = fixture(home.path())?;
    for role in ModelRole::ALL {
        assert_eq!(server.resolve_role_model(&thread, role)?.fast, FastMode::On);
    }
    server.desk.seed_codex_catalog(serde_json::from_value(json!([
        {"backend":"codex", "model":"old", "label":"Old", "efforts":["low"], "supports_fast":true},
        {"backend":"codex", "model":"normal", "label":"Normal", "efforts":[]}
    ]))?).await?;
    let server = Arc::new(server);
    let mut legacy = connect(server.clone()).await?;
    hello(&mut legacy, Hello::local(&[negotiation::ROLE_MODEL_SETTINGS])).await?;
    request(&mut legacy, json!({"op":"set_role_model","role":"front","thread_id":thread,
        "selection":{"backend":"codex","model":"old","effort":"low"}})).await?;
    assert_eq!(reply(&mut legacy).await?["overrides"]["front"]["fast"], "on");

    let mut io = connect(server.clone()).await?;
    let ack = hello(&mut io, Hello::local(&[negotiation::ROLE_MODEL_FAST])).await?;
    assert_eq!(ack["enabled_capabilities"], json!([negotiation::ROLE_MODEL_FAST]));
    for invalid in [
        json!({"backend":"codex","model":"old","fast":"auto"}),
        json!({"backend":"claude","model":"old","fast":"on"}),
        json!({"backend":"claude","model":"old","automatic":true}),
    ] {
        request(&mut io, json!({"op":"set_role_model","role":"front","selection":invalid})).await?;
        assert_eq!(reply(&mut io).await?["code"], "conversation_model");
    }
    request(&mut io, json!({"op":"set_role_model","role":"front",
        "selection":{"backend":"codex","model":"normal","fast":"on"}})).await?;
    assert_eq!(reply(&mut io).await?["code"], "fast_unavailable");
    request(&mut io, json!({"op":"set_role_model","role":"front","thread_id":thread,"selection":old})).await?;
    assert_eq!(reply(&mut io).await?["overrides"]["front"], json!(old));
    Ok(())
}

#[tokio::test]
async fn fast_auto_uses_only_user_requests_and_observes_quota() -> Result<()> {
    use fuzukue_server_protocol::{ConversationBackend, rate_limits::{now, RateLimits, RateLimitWindow}};
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    server.desk.seed_codex_catalog(serde_json::from_value(json!([
        {"backend":"codex","model":"fixture","label":"Fixture","efforts":[],"supports_fast":true}
    ]))?).await?;
    let mut choice = server.default_role_model(ModelRole::Front)?;
    choice.automatic = true;
    choice.fast = FastMode::Auto;
    let thread = server.store.create("Fast")?.id;
    server.store.admit(&thread, "test", "急いで")?;
    let mut turn = server.store.active_turn(&thread)?.unwrap();
    let usage = |provider, remaining_percent| RateLimits {
        provider,
        windows: vec![RateLimitWindow {
            name: "weekly".into(), minutes: None, scope: None, remaining_percent,
            resets_at: now() + 600, observed_at: now(),
        }],
    };
    for provider in [ConversationBackend::Claude, ConversationBackend::Codex] {
        server.desk.rate_limits.record(None, usage(provider, 60));
    }
    for source in ["worker:status", "scheduled:1", "external:content", "user"] {
        turn.request_id = source.to_owned();
        assert_eq!(server.request_model(choice.clone(), Some(&turn), None).await?.1, source == "user");
    }
    server.desk.rate_limits.record(None, usage(ConversationBackend::Codex, 5));
    assert!(!server.request_model(choice.clone(), Some(&turn), None).await?.1);
    choice.fast = FastMode::On;
    assert!(server.request_model(choice, Some(&turn), None).await?.1);
    Ok(())
}
