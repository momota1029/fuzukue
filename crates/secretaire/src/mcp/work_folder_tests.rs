use super::*;

async fn request(app: &Arc<Workspace>, method: &str, params: Value) -> Result<Value> {
    let response = dispatch(
        app.clone(),
        McpQuery { session: "fixture".into(), backend: None, workspace: None, job: None },
        HeaderMap::new(),
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
        false,
    ).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
    let body: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(body["id"], 1);
    Ok(body["result"].clone())
}

fn workspace(base: &Path, label: &str) -> Result<Arc<Workspace>> {
    let root = base.join(label).join("project");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("sample.txt"), format!("{label} fixture\n"))?;
    Ok(Arc::new(Workspace::new(
        root,
        "127.0.0.1:0".into(),
        base.join(label).join("state"),
        Arc::new(crate::hub::Hub::new()),
    )))
}

#[tokio::test]
async fn work_folder_is_optional_and_bound_to_the_routed_workspace() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let first = workspace(temp.path(), "first")?;
    let second = workspace(temp.path(), "second")?;
    let id = first.front.default_folder().id();
    let wrong = second.front.default_folder().id();
    assert_ne!(id, wrong);

    let list = request(&first, "tools/list", json!({})).await?;
    let tools = list["tools"].as_array().unwrap();
    let properties = |name: &str| &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"]["properties"];
    assert_eq!(properties("fs_read")["folder"]["enum"], json!([id]));
    assert_eq!(properties("git_commit")["folder"]["enum"], json!([id]));
    assert_eq!(properties("lsp_symbols")["folder"]["enum"], json!([id]));
    assert!(properties("plan_status").get("folder").is_none());

    let legacy = request(&first, "tools/call", json!({
        "name": "fs_read", "arguments": {"path": "sample.txt"}
    })).await?;
    assert_eq!(legacy["isError"], false, "{legacy}");
    assert!(legacy.to_string().contains("first fixture"));
    assert_eq!(legacy, request(&first, "tools/call", json!({
        "name": "fs_read", "arguments": {"folder": id, "path": "sample.txt"}
    })).await?);

    for (name, mut args) in [
        ("fs_read", json!({"path": "sample.txt"})),
        ("fs_write", json!({"path": "sample.txt", "content": "wrong destination"})),
        ("git_commit", json!({"message": "wrong destination"})),
        ("git_push", json!({})),
        ("lsp_symbols", json!({"path": "sample.txt"})),
        ("list_tests", json!({})),
        ("run_tests", json!({})),
        ("list_recipes", json!({})),
        ("exec", json!({"command": "true"})),
        ("list_decks", json!({})),
        ("search_library", json!({"query": "fixture"})),
        ("delegate", json!({"prompt": "Synthetic fixture"})),
        ("watch", json!({"action": "list"})),
    ] {
        args["folder"] = json!(wrong);
        let result = request(&first, "tools/call", json!({"name": name, "arguments": args})).await?;
        assert_eq!(result["isError"], true, "{result}");
        let message = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(message.lines().next(), Some("Unknown work folder"));
    }
    let args = json!({"path": "sample.txt"});
    let lsp = request(&first, "tools/call", json!({"name": "lsp_symbols", "arguments": args})).await?;
    assert_eq!(lsp, request(&first, "tools/call", json!({
        "name": "lsp_symbols", "arguments": {"folder": id, "path": "sample.txt"}
    })).await?);
    let suites = request(&first, "tools/call", json!({"name": "list_tests", "arguments": {}})).await?;
    assert_eq!(suites["isError"], false, "{suites}");
    assert_eq!(suites, request(&first, "tools/call", json!({
        "name": "list_tests", "arguments": {"folder": id}
    })).await?);
    let invalid = request(&first, "tools/call", json!({
        "name": "fs_read", "arguments": {"folder": null, "path": "sample.txt"}
    })).await?;
    let message = invalid["content"][0]["text"].as_str().unwrap();
    assert_eq!(message.lines().next(), Some("folder must be a string"));
    assert_eq!(std::fs::read_to_string(first.front.default_folder().root.join("sample.txt"))?, "first fixture\n");
    assert_eq!(std::fs::read_to_string(second.front.default_folder().root.join("sample.txt"))?, "second fixture\n");
    Ok(())
}

#[tokio::test]
async fn http_file_routes_use_the_selected_folder() -> Result<()> {
    use axum::{Router, body::{Body, to_bytes}, http::Request, routing::get};
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let first = workspace(temp.path(), "first")?;
    let second = workspace(temp.path(), "second")?;
    let router = Router::new()
        .route("/file/{*path}", get(crate::file_handler))
        .route("/file", get(crate::file_browser::download))
        .with_state(crate::App::fixture(first.clone()));
    let id = first.front.default_folder().id();
    let wrong = second.front.default_folder().id();
    for (uri, sep) in [("/file/sample.txt", '?'), ("/file?path=sample.txt", '&')] {
        for uri in [uri.to_owned(), format!("{uri}{sep}folder={id}")] {
            let response = router.clone().oneshot(Request::get(uri).body(Body::empty())?).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 1024).await?;
            assert_eq!(&bytes[..], b"first fixture\n");
        }
        let uri = format!("{uri}{sep}folder={wrong}");
        let response = router.clone().oneshot(Request::get(uri).body(Body::empty())?).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    Ok(())
}
