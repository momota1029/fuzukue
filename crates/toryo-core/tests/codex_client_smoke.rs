#![cfg(any(target_os = "linux", windows))]

use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};
use toryo_core::{
    client::Endpoint,
    local::{Request, Response},
    RunSettings,
};
#[cfg(target_os = "linux")]
use toryo_core::{
    local::AgentCall, AgentAdapter, AgentInput, AgentPermissions, AgentRequest, JobEnd, Mode,
};

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[tokio::test]
async fn owner_key_file_keeps_credential_off_stdout() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let key_path = temp.path().join("owner-key");
    let management = temp.path().join("management");
    let mut server = Command::new(env!("CARGO_BIN_EXE_toryo-server"))
        .arg(&management)
        .args(["test-owner", "--agent-owner", "--owner-key-file"])
        .arg(&key_path)
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn().unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let socket = lines.next_line().await.unwrap().unwrap();
    assert!(!socket.is_empty());
    assert!(tokio::time::timeout(Duration::from_millis(100), lines.next_line()).await.is_err());
    #[cfg(unix)]
    assert_eq!(std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
    let key = std::fs::read_to_string(&key_path).unwrap();
    assert!(!key.trim().is_empty());
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    git(&workspace, &["init", "-q"]);
    #[cfg(unix)]
    let endpoint = Endpoint::Unix(socket.into());
    #[cfg(windows)]
    let endpoint = {
        assert!(
            std::fs::read_to_string(management.join("endpoint")).unwrap().trim() == socket,
            "expected only the named pipe on stdout"
        );
        Endpoint::windows_discover(&management).unwrap()
    };
    let request = Request::RegisterWorkspace {
        request: "register".into(),
        root: workspace,
        settings: RunSettings::default(),
    };
    assert!(endpoint.owner_call("incorrect-key", request.clone()).await.is_err());
    let Response::Workspace(receipt) = endpoint.owner_call(key.trim(), request).await.unwrap()
    else {
        panic!("expected a workspace receipt");
    };
    #[cfg(unix)]
    let _ = receipt;
    #[cfg(windows)]
    {
        use tokio::io::AsyncWriteExt as _;

        let mut client = Command::new(env!("CARGO_BIN_EXE_toryo"))
            .arg(&management)
            .arg(&key_path)
            .arg("owner")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let request = Request::GetWorkspace { workspace: receipt.accepted.id.clone() };
        let mut input = client.stdin.take().unwrap();
        input.write_all(b"\xef\xbb\xbf").await.unwrap();
        input.write_all(&serde_json::to_vec(&request).unwrap()).await.unwrap();
        drop(input);
        let reply = tokio::time::timeout(Duration::from_secs(10), client.wait_with_output())
            .await.unwrap().unwrap();
        assert!(reply.status.success());
        let Response::WorkspaceInfo(workspace) = serde_json::from_slice(&reply.stdout).unwrap()
        else {
            panic!("expected workspace from toryo.exe");
        };
        assert_eq!(workspace.id, receipt.accepted.id);
    }
    server.kill().await.unwrap();
}

#[tokio::test]
async fn owner_key_stdout_compatibility_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        Command::new(env!("CARGO_BIN_EXE_toryo-server"))
            .arg(temp.path().join("management"))
            .args(["test-owner", "--agent-owner"])
            .kill_on_drop(true)
            .output(),
    ).await.unwrap().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--agent-owner requires --owner-key-file"));
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "uses an authenticated Codex account and sends two model requests"]
async fn standalone_codex_client_interactive_smoke() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    git(&workspace, &["init", "-q"]);
    git(
        &workspace,
        &[
            "-c",
            "user.name=Smoke Test",
            "-c",
            "user.email=smoke@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "initial",
        ],
    );

    let key_path = temp.path().join("owner-key");
    let mut server = Command::new(env!("CARGO_BIN_EXE_toryo-server"))
        .arg(temp.path().join("management"))
        .args(["smoke-owner", "--agent-owner", "--owner-key-file"])
        .arg(&key_path)
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let socket = lines.next_line().await.unwrap().unwrap();
    let key = std::fs::read_to_string(&key_path).unwrap().trim().to_owned();
    std::fs::remove_file(&key_path).unwrap();
    let endpoint = Endpoint::Unix(socket.into());

    let Response::Workspace(receipt) = endpoint
        .owner_call(
            &key,
            Request::RegisterWorkspace {
                request: "register".into(),
                root: workspace,
                settings: RunSettings::default(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected workspace")
    };
    let workspace = receipt.accepted.id;
    endpoint
        .owner_call(
            &key,
            Request::OpenWorkspace {
                request: "open".into(),
                workspace: workspace.clone(),
            },
        )
        .await
        .unwrap();
    let Response::Version(version) = endpoint
        .owner_call(
            &key,
            Request::ObserveWorkspace {
                workspace: workspace.clone(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected version")
    };
    let input = AgentRequest {
        workspace,
        snapshot: version.id,
        adapter: AgentAdapter::Codex,
        model: std::env::var("TORYO_CODEX_SMOKE_MODEL").expect("select a model"),
        instruction: "Reply with only FIRST. Do not use tools.".into(),
        commit_message: None,
        todo_title: None,
        attachments: Vec::new(),
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
        claude_prompts: false,
        claude_manual: false,
        fast: false,
        permissions: AgentPermissions {
            mode: Mode::ReadOnly,
            allow_network: false,
        },
    };
    let Response::Accepted(receipt) = endpoint
        .agent_call(
            &key,
            AgentCall::Submit {
                request: "submit".into(),
                input,
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected acceptance")
    };
    let job = receipt.accepted.id;
    endpoint
        .agent_call(
            &key,
            AgentCall::Input {
                request: "followup".into(),
                job: job.clone(),
                input: AgentInput::Instruction {
                    text: "Reply with only SECOND. Do not use tools.".into(),
                },
            },
        )
        .await
        .unwrap();
    let Response::AgentResult(result) = tokio::time::timeout(
        Duration::from_secs(90),
        endpoint.agent_call(&key, AgentCall::Result { job }),
    )
    .await
    .unwrap()
    .unwrap() else {
        panic!("expected agent result")
    };
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.commands.len(), 2, "{result:?}");
    let mut cursor = None;
    let mut replies = Vec::new();
    loop {
        match endpoint
            .agent_call(
                &key,
                AgentCall::Events {
                    job: result.job.job.clone(),
                    after: cursor,
                },
            )
            .await
            .unwrap()
        {
            Response::AgentProgress(progress) => {
                cursor = Some(progress.cursor);
                if let toryo_core::AgentEvent::Native {
                    method, details, ..
                } = progress.event
                {
                    if method == "item/completed" && details["item"]["type"] == "agentMessage" {
                        replies.push(details["item"]["text"].as_str().unwrap().to_owned());
                    }
                }
            }
            Response::End => break,
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(replies, ["FIRST", "SECOND"]);
    println!(
        "Codex interactive replies: {replies:?}; commands: {:?}",
        result.commands
    );
    server.kill().await.unwrap();
}

#[tokio::test]
async fn running_work_cli_discovers_fixture_endpoint_and_uses_report_language() -> anyhow::Result<()> {
    use fuzukue_server_protocol::{
        server_home::USER_HOME_VAR, Request, Response, RunningWorkQuery, RunningWorkReport,
    };
    use ring::hmac;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    let home = tempfile::tempdir()?;
    let config = home.path().join(".fuzukue-server");
    std::fs::create_dir(&config)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    std::fs::write(config.join("config.toml"), format!(
        "port = {}\n[toryo]\nhost = 'fixture'\nowner_key_file = 'fixture.key'\n",
        listener.local_addr()?.port(),
    ))?;
    std::fs::write(config.join("fixture.key"), "fixture-owner\n")?;
    let endpoint = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut stream = BufReader::new(stream);
        let mut frame = String::new();
        stream.read_line(&mut frame).await?;
        assert!(matches!(serde_json::from_str(&frame)?, Request::RunningWorkChallenge));
        let nonce = [7; 32];
        let mut challenge = serde_json::to_vec(&Response::RunningWorkChallenge { nonce })?;
        challenge.push(b'\n');
        stream.write_all(&challenge).await?;
        frame.clear();
        stream.read_line(&mut frame).await?;
        let Request::RunningWorkStatus { query, proof } = serde_json::from_str(&frame)? else {
            anyhow::bail!("expected a status request");
        };
        assert!(query.language.is_none());
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"fixture-owner");
        hmac::verify(&key, &RunningWorkQuery::default().proof_message(&nonce), &proof)
            .map_err(|_| anyhow::anyhow!("fixture key did not sign the request"))?;
        let mut result = serde_json::to_vec(&Response::RunningWorkStatus {
            report: RunningWorkReport { language: "ja".into(), ..RunningWorkReport::default() },
        })?;
        result.push(b'\n');
        stream.write_all(&result).await?;
        Ok::<_, anyhow::Error>(())
    });

    let output = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(env!("CARGO_BIN_EXE_toryo"))
            .arg("status")
            .env(USER_HOME_VAR, home.path())
            .env_remove("FUZUKUE_ENVIRONMENT_ROUTES")
            .env_remove("TORYO_OWNER_KEY_FILE")
            .kill_on_drop(true)
            .output(),
    ).await??;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    endpoint.await??;
    assert_eq!(String::from_utf8(output.stdout)?.trim(), "実行中のジョブはありません。");
    Ok(())
}
