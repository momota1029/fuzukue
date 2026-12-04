#![cfg(target_os = "linux")]

use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};
use toryo_core::{
    client::Endpoint,
    local::{AgentCall, Request, Response},
    AgentAdapter, AgentInput, AgentPermissions, AgentRequest, JobEnd, Mode, RunSettings,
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
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let key_path = temp.path().join("owner-key");
    let mut server = Command::new(env!("CARGO_BIN_EXE_toryo-server"))
        .arg(temp.path().join("management"))
        .args(["test-owner", "--agent-owner", "--owner-key-file"])
        .arg(&key_path)
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn().unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let socket = lines.next_line().await.unwrap().unwrap();
    assert!(!socket.is_empty());
    assert!(tokio::time::timeout(Duration::from_millis(100), lines.next_line()).await.is_err());
    assert_eq!(std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
    let key = std::fs::read_to_string(&key_path).unwrap();
    assert!(!key.trim().is_empty());
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    git(&workspace, &["init", "-q"]);
    let response = Endpoint::Unix(socket.into()).owner_call(key.trim(), Request::RegisterWorkspace {
        request: "register".into(), root: workspace, settings: RunSettings::default(),
    }).await.unwrap();
    assert!(matches!(response, Response::Workspace(_)));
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
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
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
