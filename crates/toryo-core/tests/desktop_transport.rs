#![cfg(any(target_os = "linux", windows))]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use toryo_core::local::{Request, Response};
use toryo_core::{ArtifactKind, Error, JobEnd, Mode, Placement, RunSettings};

const WAIT: Duration = Duration::from_secs(30);
const SERVER: &str = env!("CARGO_BIN_EXE_toryo-server");
const OUTPUT: &str = "toryo desktop transport fixture";

struct Server {
    endpoint: PathBuf,
    _process: Child,
}

impl Server {
    async fn start(management: &Path) -> Self {
        Self::start_with_models(management, None).await
    }

    async fn start_with_models(management: &Path, models: Option<&Path>) -> Self {
        let mut command = Command::new(SERVER);
        command.args([management.as_os_str(), "desktop-test".as_ref()]);
        if let Some(models) = models {
            command.arg("--models-file").arg(models);
        }
        let mut process = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut endpoint = String::new();
        tokio::time::timeout(
            WAIT,
            BufReader::new(process.stdout.take().unwrap()).read_line(&mut endpoint),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!endpoint.trim().is_empty());
        Self {
            endpoint: endpoint.trim().into(),
            _process: process,
        }
    }

    async fn call(&self, request: Request) -> Response {
        #[cfg(windows)]
        let response = {
            let pipe = toryo_core::local::connect_pipe(&self.endpoint)
                .await
                .unwrap();
            let (reader, writer) = tokio::io::split(pipe);
            exchange(reader, writer, request).await
        };
        #[cfg(target_os = "linux")]
        let response = {
            let mut command = if let Ok(distro) = std::env::var("TORYO_TEST_WSL_DISTRO") {
                let mut command = Command::new("wsl.exe");
                command.args(["-d", &distro, "--exec", SERVER]);
                command
            } else {
                Command::new(SERVER)
            };
            let mut helper = command
                .arg("--bridge")
                .arg(&self.endpoint)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let response = exchange(
                helper.stdout.take().unwrap(),
                helper.stdin.take().unwrap(),
                request,
            )
            .await;
            assert!(tokio::time::timeout(WAIT, helper.wait())
                .await
                .unwrap()
                .unwrap()
                .success());
            response
        };
        response
    }
}

async fn exchange(
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    request: Request,
) -> Response {
    let mut reader = BufReader::new(reader);
    assert_eq!(reply(&mut reader).await, Response::Authenticated);
    let mut frame = serde_json::to_vec(&request).unwrap();
    frame.push(b'\n');
    writer.write_all(&frame).await.unwrap();
    reply(&mut reader).await
}

async fn reply(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Response {
    let mut line = String::new();
    tokio::time::timeout(WAIT, reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).expect("a complete Toryo reply")
}

#[tokio::test]
async fn server_accepts_named_model_file() {
    let temp = tempfile::tempdir().unwrap();
    let models = temp.path().join("models.toml");
    std::fs::write(&models, "[models.review]\nruntime = \"codex\"\nprovider = \"openai\"\nmodel = \"ordinary\"\n").unwrap();
    let server = Server::start_with_models(&temp.path().join("management"), Some(&models)).await;
    assert_eq!(
        server.call(Request::Status { job: "unknown-job".into() }).await,
        Response::Error(Error::NotFound)
    );
}

#[tokio::test]
async fn desktop_transport_runs_and_reads_a_job() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("実行 repo");
    std::fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git")
        .current_dir(&root)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());

    #[cfg(target_os = "linux")]
    let argv = ["/bin/echo", OUTPUT].map(str::to_owned).to_vec();
    #[cfg(windows)]
    let argv = {
        std::fs::copy(std::env::current_exe().unwrap(), root.join("fixture.exe")).unwrap();
        [r".\fixture.exe", "--exact", "prints_fixture", "--nocapture"]
            .map(str::to_owned)
            .to_vec()
    };

    let server = Server::start(&temp.path().join("management")).await;
    assert_eq!(
        server
            .call(Request::Status {
                job: "unknown-job".into()
            })
            .await,
        Response::Error(Error::NotFound)
    );
    let Response::Workspace(receipt) = server
        .call(Request::RegisterWorkspace {
            request: "register".into(),
            root,
            settings: RunSettings::default(),
        })
        .await
    else {
        panic!("expected a workspace receipt")
    };
    let workspace = receipt.accepted.id;
    #[cfg(windows)]
    {
        let client = toryo_core::client::Endpoint::Windows(server.endpoint.clone());
        let prepared = client.prepare(workspace.0.clone()).await.unwrap();
        assert_eq!(prepared.id, workspace);
    }
    let Response::WorkspaceExecution(execution) = server
        .call(Request::WorkspaceExecution {
            workspace: workspace.clone(),
            mode: Mode::ReadOnly,
        })
        .await
    else {
        panic!("expected an execution policy")
    };
    if let Some(reason) = execution.policy.unavailable.as_ref() {
        assert!(cfg!(target_os = "linux"), "{reason}");
        eprintln!("Linux runner unavailable after transport checks: {reason}");
        return;
    }
    if execution.approval_required {
        assert_eq!(
            server
                .call(Request::OpenWorkspace {
                    request: "unapproved".into(),
                    workspace: workspace.clone(),
                })
                .await,
            Response::Error(Error::WorkspaceApprovalRequired(workspace.clone()))
        );
        assert!(matches!(
            server
                .call(Request::ApproveWeakIsolation {
                    request: "approve".into(),
                    workspace: workspace.clone(),
                    reviewed: execution.policy,
                })
                .await,
            Response::Workspace(_)
        ));
    }
    assert!(matches!(
        server
            .call(Request::OpenWorkspace {
                request: "open".into(),
                workspace: workspace.clone(),
            })
            .await,
        Response::Workspace(_)
    ));
    let Response::Version(version) = server
        .call(Request::ObserveWorkspace {
            workspace: workspace.clone(),
        })
        .await
    else {
        panic!("expected a workspace observation")
    };
    let Response::Accepted(receipt) = server
        .call(Request::Submit {
            request: "submit".into(),
            workspace,
            snapshot: version.id,
            command: toryo_core::Command {
                argv,
                cwd: PathBuf::new(),
                mode: Mode::ReadOnly,
                placement: Placement::Auto,
                timeout: 10_000,
            },
        })
        .await
    else {
        panic!("expected a job receipt")
    };
    let Response::Result(result) = server
        .call(Request::Result {
            job: receipt.accepted.id,
        })
        .await
    else {
        panic!("expected a job result")
    };
    assert_eq!(result.end, JobEnd::Exit(0), "{result:?}");
    let stdout = result
        .artifacts
        .iter()
        .find(|item| item.kind == ArtifactKind::Stdout)
        .unwrap();
    let Response::Log(log) = server
        .call(Request::ReadLog {
            artifact: stdout.id.clone(),
            bytes: stdout.size,
        })
        .await
    else {
        panic!("expected stdout")
    };
    assert!(String::from_utf8_lossy(&log).contains(OUTPUT));
}

#[cfg(windows)]
#[test]
fn prints_fixture() {
    println!("{OUTPUT}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires WSL interop with this distro selected as the Windows default"]
async fn wsl_client_uses_default_and_explicit_distribution() {
    use toryo_core::client::Endpoint;

    let explicit = std::env::var("TORYO_TEST_WSL_DISTRO").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("実行 repo");
    std::fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git")
        .current_dir(&root)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());

    let bridge = temp.path().join("Toryo bridge");
    std::os::unix::fs::symlink(SERVER, &bridge).unwrap();
    let server = Server::start(&temp.path().join("management")).await;
    let endpoint = |distro: &str| {
        Endpoint::wsl(
            distro.into(),
            bridge.to_str().unwrap().into(),
            server.endpoint.to_str().unwrap().into(),
        )
        .unwrap()
    };
    let workspace = endpoint("")
        .prepare(root.to_str().unwrap().into())
        .await
        .unwrap();
    let selected = endpoint(&explicit)
        .prepare(workspace.id.0.clone())
        .await
        .unwrap();
    assert_eq!(selected.id, workspace.id);
}
