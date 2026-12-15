use super::{document_tests::fixture, tab_tests::mcp_request, *};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn folder_approval_is_required_even_in_allow_all_and_archiving_ends_access() -> Result<()> {
    let home = tempfile::tempdir()?;
    let sample = tempfile::tempdir()?;
    let root = sample.path().canonicalize()?;
    let file = root.join("example.txt");
    fs::write(&file, "fixture")?;
    let server = fixture(home.path())?;
    let thread = server.store.create("Folder")?.id;
    server
        .store
        .set_permission_mode(&thread, PermissionMode::AllowAll)?;
    server.store.admit(&thread, "open", "Read the example")?;
    let turn = server.store.active_turn(&thread)?.unwrap();
    let call = |args| crate::folder_grants::call(&server, Some(&turn), args);
    let request = call(json!({"action":"request","path":root,"expiry":"until_thread_ends"}));
    let mut changed = server.subscribe_changes();
    let approve = async {
        changed.changed().await?;
        let events = server.store.events_after(&thread, 0)?;
        let id = events
            .iter()
            .find_map(|event| match &event.body {
                EventBody::Approval { prompt_id, .. } => Some(prompt_id),
                _ => None,
            })
            .context("Missing folder approval")?;
        assert!(id.starts_with("folder-access-"));
        server.store.approve(&thread, id, true)?;
        server.activity_changed();
        Ok::<_, anyhow::Error>(())
    };
    let (grant, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::try_join!(request, approve)
    })
    .await??;
    let read = json!({"action":"read","grant_id":grant["id"],"path":file});
    assert_eq!(call(read.clone()).await?["text"], "fixture");
    let status = call(json!({"action":"status"})).await?;
    assert_eq!(status["audit"][0]["path"], file.to_str().unwrap());
    for archived in [true, false] {
        server.dispatch(Request::SetThreadArchived {
            thread_id: thread.clone(),
            archived,
        })?;
        assert!(call(read.clone()).await.is_err());
    }
    assert_eq!(call(json!({"action":"status"})).await?["grants"], json!([]));
    Ok(())
}

#[tokio::test]
async fn desk_mcp_only_exposes_configured_mail_and_keeps_drafts_in_mail_files() -> Result<()> {
    for enabled in [false, true] {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let mut server = fixture(&root)?;
        if enabled {
            let config = root.join("mail.toml");
            fs::create_dir_all(root.join("ImapMail/example.invalid"))?;
            fs::write(
                &config,
                format!(
                    r#"
[[accounts]]
kind = "thunderbird"
name = "fixture"
user = "fixture@example.invalid"
profile = '{}'
store = "ImapMail/example.invalid"
folders = {{ INBOX = "INBOX" }}
"#,
                    root.display()
                ),
            )?;
            server.mail = crate::mail::Store::from_file(&config, &root)?;
        }
        let (listener, connection) = memory::bind().await?;
        let address = listener.local_addr()?;
        let bearer = connection.bearer.clone();
        server.memory_mcp = connection;
        let thread = server.store.create("Mail")?.id;
        server
            .store
            .set_permission_mode(&thread, PermissionMode::AllowAll)?;
        server.store.admit(&thread, "draft", "Make a draft")?;
        let runner = tokio::spawn(memory::serve(listener, Arc::new(server)));
        let mcp = |method, params| mcp_request(address, &bearer, &thread, method, params);
        let listed = mcp("tools/list", json!({})).await?;
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "folder_grants"));
        let count = tools
            .iter()
            .filter(|t| crate::mail::tools::handles(t["name"].as_str().unwrap()))
            .count();
        assert_eq!(count, if enabled { 7 } else { 0 });
        let result = mcp(
            "tools/call",
            json!({"name":"draft_mail","arguments":{
                "account":"fixture","to":"reader@example.invalid","subject":"example","body":"draft"
            }}),
        )
        .await?;
        assert_eq!(result["result"]["isError"], !enabled, "{result}");
        let outbox = root.join("mail-files/outbox");
        assert_eq!(outbox.exists(), enabled);
        assert!(!root.join("outbox").exists());
        if enabled {
            assert_eq!(fs::read_dir(outbox)?.count(), 1);
            let text = result["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.starts_with(crate::mail::content_notice()));
        }
        runner.abort();
    }
    Ok(())
}
