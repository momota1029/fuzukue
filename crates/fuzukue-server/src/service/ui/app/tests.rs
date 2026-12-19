use super::*;
use crate::{
    service::{document_tests::fixture, tab_tests::mcp_request},
    store::{
        documents::DocumentOutcome,
        tabs::{TabChange, TabOutcome},
    },
};
use fuzukue_server_protocol::EditorTabTarget;
use serde_json::json;
use std::sync::Arc;

const VIEW: &str = "yumark_app_view";
const CALL: &str = "yumark_app_call";

fn call() -> Value {
    json!({"tab":5,"revision":1,"session":"book","name":"add_chapter","arguments":{"title":"序論"}})
}

fn applied() -> Receipt {
    serde_json::from_value(json!({
        "sequence":1, "status":"applied", "blocked":false,
        "window":{"sidebar":true,"search":false,"menu":false,"research":false,"update":false,"right":null},
        "tabs":[{"tab":5,"kind":"document","active":true,"source":false,"pinned":false,"dirty":true}],
        "app":{"session":"book","revision":2}
    })).unwrap()
}

#[test]
fn strict_commands_and_private_views() -> Result<()> {
    let view = parse(VIEW, json!({"tab":5}))?;
    let invoke = parse(CALL, call())?;
    assert_eq!(view, Command::AppView { tab: 5 });
    assert_eq!(serde_json::to_value(&invoke)?["arguments"]["title"], "序論");
    for bad in [
        json!({"tab":0}),
        json!({"tab":5,"request_id":"id"}),
        json!({"tab":5,"kind":"state"}),
    ] {
        assert!(parse(VIEW, bad).is_err());
    }
    for (field, value) in [
        ("tab", json!(-1)),
        ("session", json!("")),
        ("revision", json!(0)),
        ("arguments", json!([])),
        ("name", json!("not::registered")),
        ("extra", json!(1)),
    ] {
        let mut args = call();
        args[field] = value;
        assert!(parse(CALL, args).is_err(), "{field}");
    }
    let mut receipt = applied();
    validate_receipt(&invoke, &receipt)?;
    assert_eq!(
        serde_json::to_value(&receipt)?["app"],
        json!({"revision":2,"session":"book"})
    );
    receipt.app.as_mut().unwrap().session = "other".into();
    assert!(validate_receipt(&invoke, &receipt).is_err());
    receipt.app.as_mut().unwrap().session = "book".into();
    receipt.app.as_mut().unwrap().revision = 1;
    assert!(validate_receipt(&invoke, &receipt).is_err());

    let mut receipt = applied();
    receipt
        .app
        .as_mut()
        .unwrap()
        .screen
        .push(json!({"kind":"editor","value":"private draft"}));
    validate_receipt(&view, &receipt)?;
    assert!(!format!("{receipt:?}").contains("private draft"));
    assert!(validate_receipt(&Command::State, &receipt).is_err());
    assert!(validate_receipt(&invoke, &receipt).is_err());
    receipt.tabs[0].active = false;
    assert!(validate_receipt(&view, &receipt).is_err());
    receipt.status = Status::Stale;
    assert!(validate_receipt(&view, &receipt).is_err());
    receipt.app = None;
    validate_receipt(&view, &receipt)?;
    assert!(serde_json::to_value(&receipt)?.get("app").is_none());
    receipt.status = Status::Queued;
    validate_receipt(&invoke, &receipt)?;
    assert!(validate_receipt(&view, &receipt).is_err());
    Ok(())
}

#[tokio::test]
async fn views_are_live_and_only_calls_are_deduplicated() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(
        r#"
[models]
front = "fixture"
[[toryo]]
host = "local"
owner_key_file = "fixture"
project_model = "fixture"
project_workspace = "root"
protected_paths = ["private"]
"#,
    )?;
    let (listener, connection) = crate::desk::memory::bind().await?;
    let address = listener.local_addr()?;
    let bearer = connection.bearer.clone();
    server.memory_mcp = connection;
    let server = Arc::new(server);
    let thread = server.store.create("Read a shared book")?.id;
    let target = EditorTabTarget::Conversation {
        thread_id: thread.clone(),
    };
    let TabOutcome::Applied(Some(tab)) = server
        .store
        .change_editor_tab("chat", TabChange::Open(target))?
    else {
        anyhow::bail!("missing chat");
    };
    server.store.admit(&thread, "post", "Show the outline")?;
    let mut turn = server.store.active_turn(&thread)?.unwrap();
    let cursor = turn.cursor.try_into()?;
    let ui = &server.desk.ui;
    {
        let mut old = ui.listen(&thread, cursor, tab.generation, false);
        let session = ui.get(&turn).unwrap();
        assert!(session.deliver(&Command::AppView { tab: 5 }).await.is_err());
        assert!(old.receiver.try_recv().is_err());
    }
    let mut pending = ui.listen(&thread, cursor, tab.generation, true);
    let session = ui.get(&turn).unwrap();
    let path = format!("{thread}?post={}", session.scope);
    let runner = tokio::spawn(crate::desk::memory::serve(listener, server.clone()));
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
    let view = json!({"tab":5});
    assert_eq!(mcp(VIEW, view.clone()).await?["isError"], true);
    let mut locator = DocumentLocator {
        toryo_id: "local".into(),
        root_id: "root".into(),
        relative_path: "book.yu".into(),
    };
    for forbidden in ["book.md", "private/book.yu", "../outside.yu"] {
        let mut bad = locator.clone();
        bad.relative_path = forbidden.into();
        assert!(check_target(&server, &bad).is_err());
    }
    let DocumentOutcome::Accepted(doc) =
        server.store.register_document(&locator, "book.yu", None)?
    else {
        anyhow::bail!("missing book");
    };
    // Stand in for a successful open_file receipt on this post.
    session
        .calls
        .lock()
        .await
        .opened
        .insert(5, (doc.id.clone(), locator.clone()));
    let mut args = call();
    args["request_id"] = json!("append");
    assert_eq!(mcp(CALL, call()).await?["isError"], true);
    turn.permission_mode = fuzukue_server_protocol::PermissionMode::Plan;
    assert!(server
        .ui_tool(Some(&turn), Some(&session.scope), CALL, args.clone())
        .await
        .is_err());

    let mut first = applied();
    first.app.as_mut().unwrap().revision = 1;
    first
        .app
        .as_mut()
        .unwrap()
        .screen
        .push(json!({"kind":"editor","value":"draft"}));
    let mut stopped = applied();
    stopped.status = Status::Unavailable;
    stopped.app = None;
    for (name, request, receipt) in [
        (VIEW, view.clone(), first),
        (CALL, args.clone(), applied()),
        (VIEW, view.clone(), stopped),
    ] {
        let editor = async {
            let (command, return_to) = pending.receiver.recv().await.unwrap();
            assert_eq!(
                command,
                if name == VIEW {
                    parse(VIEW, view.clone())?
                } else {
                    parse(CALL, call())?
                }
            );
            return_to.send(receipt.clone()).unwrap();
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::try_join!(mcp(name, request.clone()), editor)
        })
        .await??;
        assert_eq!(result["isError"], receipt.status != Status::Applied);
        assert_eq!(
            serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap())?,
            serde_json::to_value(&receipt)?
        );
        if name == CALL {
            assert_eq!(mcp(name, request).await?, result);
            let mut conflict = args.clone();
            conflict["name"] = json!("other");
            assert_eq!(mcp(name, conflict).await?["isError"], true);
        }
    }
    assert_eq!(session.calls.lock().await.receipts.len(), 1);
    locator.relative_path = "moved.yu".into();
    session
        .calls
        .lock()
        .await
        .opened
        .insert(5, (doc.id, locator));
    assert_eq!(mcp(VIEW, view).await?["isError"], true);
    assert!(pending.receiver.try_recv().is_err());
    runner.abort();
    Ok(())
}
