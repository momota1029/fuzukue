use crate::local::{Request, Response};
#[cfg(any(test, feature = "developer-release"))]
use crate::local::OwnedJobRequest;
use crate::{
    Command, Error, ExecutionPolicy, JobId, JobResult, Mode, Placement, RequestId, RunSettings,
    WorkspaceExecution, WorkspaceId,
};
use anyhow::{bail, Context as _, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(any(test, feature = "developer-release"))]
pub(crate) struct OwnedJob {
    pub(crate) id: JobId,
    _connection: Box<dyn AsyncWrite + Unpin + Send>,
}
const RESULT_TIMEOUT: Duration = Duration::from_secs(75);
const LOG_PREVIEW_BYTES: u64 = 8192;

#[derive(Clone)]
pub enum Endpoint {
    /// Connect directly to a local Unix-domain socket.
    Unix(PathBuf),
    Windows(PathBuf),
    Wsl {
        distro: String,
        bridge: String,
        socket: String,
    },
}

#[derive(Clone)]
pub struct Workspace {
    pub endpoint: Endpoint,
    pub id: WorkspaceId,
    pub execution: WorkspaceExecution,
}

pub struct Completed {
    pub result: JobResult,
    pub logs: Vec<Result<Vec<u8>>>,
}

impl Endpoint {
    /// Read the named pipe published by a native server in its management directory.
    #[cfg(windows)]
    pub fn windows_discover(management: &Path) -> Result<Self> {
        Ok(Self::Windows(crate::local::discover_pipe(management)?))
    }

    pub fn wsl(distro: String, bridge: String, socket: String) -> Result<Self> {
        // wsl.exe interprets -d before processing --exec and its arguments.
        anyhow::ensure!(
            !distro.starts_with('-')
                && !distro
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '"'),
            "Invalid WSL distribution name"
        );
        anyhow::ensure!(
            [&bridge, &socket]
                .into_iter()
                .all(|path| path.starts_with('/') && !path.chars().any(char::is_control)),
            "Use absolute WSL paths for the bridge and socket"
        );
        Ok(Self::Wsl {
            distro,
            bridge,
            socket,
        })
    }

    pub async fn prepare(self, input: String) -> Result<Workspace> {
        let is_path = match &self {
            Self::Unix(_) | Self::Windows(_) => Path::new(&input).is_absolute(),
            Self::Wsl { .. } => input.starts_with('/'),
        };
        let id = if is_path {
            let mut request = serde_json::to_value(Request::RegisterWorkspace {
                request: request_id(),
                root: PathBuf::from(&input),
                settings: RunSettings::default(),
            })?;
            // Paths on the local wire are encoded for the machine that owns them.
            if matches!(&self, Self::Wsl { .. }) {
                request["root"] = serde_json::to_value(input.as_bytes())?;
            }
            let Response::Workspace(receipt) = self.call_value(request, CALL_TIMEOUT).await? else {
                bail!("Expected a workspace registration receipt");
            };
            receipt.accepted.id
        } else {
            WorkspaceId(input)
        };
        let execution = self
            .policy(&id)
            .await
            .with_context(|| format!("Workspace {}", id.0))?;
        Ok(Workspace {
            endpoint: self,
            id,
            execution,
        })
    }

    async fn policy(&self, id: &WorkspaceId) -> Result<WorkspaceExecution> {
        let Response::WorkspaceExecution(execution) = self
            .call(Request::WorkspaceExecution {
                workspace: id.clone(),
                mode: Mode::ReadOnly,
            })
            .await?
        else {
            bail!("Expected an execution policy");
        };
        Ok(execution)
    }

    /// Send a command using the owner key created by `toryo-server --owner-key-file`.
    pub async fn owner_call(&self, owner_key: &str, command: Request) -> Result<Response> {
        self.owner_call_with_timeout(owner_key, command, CALL_TIMEOUT).await
    }

    pub(crate) async fn owner_call_with_timeout(
        &self, owner_key: &str, command: Request, timeout: Duration,
    ) -> Result<Response> {
        let request = Request::OwnerCommand {
            owner_key: owner_key.to_owned(),
            command: Box::new(command),
        };
        self.call_value(serde_json::to_value(request)?, timeout).await
    }

    /// Keep the command job owned until the returned connection is dropped.
    #[cfg(any(test, feature = "developer-release"))]
    pub(crate) async fn own_job(
        &self,
        owner_key: &str,
        target: OwnedJobRequest,
        timeout: Duration,
    ) -> Result<OwnedJob> {
        let request = serde_json::to_value(Request::OwnJob {
            owner_key: owner_key.to_owned(),
            target,
        })?;
        tokio::time::timeout(timeout, async {
            match self {
                #[cfg(unix)]
                Self::Unix(path) => {
                    let socket = tokio::net::UnixStream::connect(path).await
                        .with_context(|| format!("Cannot connect to {}", path.display()))?;
                    let (reader, writer) = socket.into_split();
                    owned_exchange(reader, writer, request).await
                }
                #[cfg(windows)]
                Self::Windows(path) => {
                    let pipe = crate::local::connect_pipe(path).await
                        .with_context(|| format!("Cannot connect to {}", path.display()))?;
                    let (reader, writer) = tokio::io::split(pipe);
                    owned_exchange(reader, writer, request).await
                }
                _ => bail!("Owning a Toryo job requires a native local connection"),
            }
        })
        .await
        .context("Timed out waiting for Toryo job ownership")?
    }

    /// Send an agent operation using the server's owner key.
    pub async fn agent_call(
        &self,
        owner_key: &str,
        call: crate::local::AgentCall,
    ) -> Result<Response> {
        use crate::local::AgentCall;
        let timeout = match call {
            AgentCall::IntegrateNext { .. } => None,
            AgentCall::Result { .. } | AgentCall::Events { .. } | AgentCall::CommonEvents { .. } => Some(RESULT_TIMEOUT),
            _ => Some(CALL_TIMEOUT),
        };
        let request = serde_json::to_value(Request::Agent {
            owner_key: owner_key.to_owned(),
            call,
        })?;
        if let Some(timeout) = timeout {
            self.call_value(request, timeout).await
        } else {
            // A queue step can wait for another build and then run the full test timeout.
            match self.exchange(request).await? {
                Response::Error(error) => Err(error.into()),
                response => Ok(response),
            }
        }
    }

    async fn call(&self, request: Request) -> Result<Response> {
        self.call_value(serde_json::to_value(request)?, CALL_TIMEOUT)
            .await
    }

    async fn call_value(&self, request: Value, timeout: Duration) -> Result<Response> {
        let response = tokio::time::timeout(timeout, self.exchange(request))
            .await
            .context("Timed out waiting for Toryo")??;
        match response {
            Response::Error(error) => Err(error.into()),
            response => Ok(response),
        }
    }

    async fn exchange(&self, request: Value) -> Result<Response> {
        match self {
            Self::Unix(path) => {
                #[cfg(unix)]
                {
                    let stream = tokio::net::UnixStream::connect(path)
                        .await
                        .with_context(|| format!("Cannot connect to {}", path.display()))?;
                    let (reader, writer) = stream.into_split();
                    exchange(reader, writer, request).await
                }
                #[cfg(not(unix))]
                bail!("Unix sockets require Unix ({})", path.display());
            }
            Self::Windows(path) => {
                #[cfg(windows)]
                {
                    let pipe = crate::local::connect_pipe(path)
                        .await
                        .with_context(|| format!("Cannot connect to {}", path.display()))?;
                    let (reader, writer) = tokio::io::split(pipe);
                    exchange(reader, writer, request).await
                }
                #[cfg(not(windows))]
                bail!("Windows pipes require Windows ({})", path.display());
            }
            Self::Wsl {
                distro,
                bridge,
                socket,
            } => {
                let mut command = wsl_command(distro);
                let mut child = command
                    .args(["--exec", bridge, "--bridge", socket])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .context("Cannot start wsl.exe")?;
                let output = child.stdout.take().expect("piped stdout");
                let input = child.stdin.take().expect("piped stdin");
                let response = exchange(output, input, request).await.with_context(|| {
                    format!("WSL bridge {bridge} could not exchange a request with {socket}")
                })?;
                Ok(response)
            }
        }
    }

    pub async fn completed(&self, job: JobId) -> Result<Completed> {
        let request = serde_json::to_value(Request::Result { job })?;
        let Response::Result(result) = self.call_value(request, RESULT_TIMEOUT).await? else {
            bail!("Expected a terminal job result");
        };
        let mut logs = Vec::with_capacity(result.artifacts.len());
        for artifact in &result.artifacts {
            let log = self
                .call(Request::ReadLog {
                    artifact: artifact.id.clone(),
                    bytes: artifact.size.min(LOG_PREVIEW_BYTES),
                })
                .await
                .and_then(|reply| match reply {
                    Response::Log(bytes) => Ok(bytes),
                    _ => bail!("Expected a job log"),
                });
            logs.push(log);
        }
        Ok(Completed { result, logs })
    }
}

impl Workspace {
    pub async fn approve(mut self) -> Result<Self> {
        let reviewed = self.execution.policy.clone();
        let Response::Workspace(_) = self
            .endpoint
            .call(Request::ApproveWeakIsolation {
                request: request_id(),
                workspace: self.id.clone(),
                reviewed,
            })
            .await?
        else {
            bail!("Expected a workspace approval receipt");
        };
        self.execution = self.endpoint.policy(&self.id).await?;
        Ok(self)
    }

    pub async fn submit(&self, argv: Vec<String>) -> Result<JobId> {
        self.endpoint
            .call(Request::OpenWorkspace {
                request: request_id(),
                workspace: self.id.clone(),
            })
            .await
            .context("Could not open the Toryo workspace")?;
        let Response::Version(input) = self
            .endpoint
            .call(Request::ObserveWorkspace {
                workspace: self.id.clone(),
            })
            .await?
        else {
            bail!("Expected a workspace version");
        };
        let request = request_id();
        let Response::Accepted(receipt) = self
            .endpoint
            .call(Request::Submit {
                request: request.clone(),
                workspace: self.id.clone(),
                snapshot: input.id,
                command: Command {
                    argv,
                    cwd: PathBuf::new(),
                    mode: Mode::ReadOnly,
                    placement: Placement::Auto,
                    timeout: 60_000,
                },
            })
            .await
            .with_context(|| format!("Toryo submit request {}", request.0))?
        else {
            bail!("Expected a job acceptance receipt");
        };
        Ok(receipt.accepted.id)
    }
}

pub fn describe_policy(policy: &ExecutionPolicy) -> String {
    let mut lines = vec![format!(
        "{} · {} · {:?}",
        policy.host, policy.runner, policy.mode
    )];
    if let Some(unavailable) = &policy.unavailable {
        lines.push(unavailable.clone());
    }
    lines.extend(policy.controls.iter().map(|control| {
        format!(
            "{} ({:?}): {}",
            control.control, control.status, control.reason
        )
    }));
    lines.join("\n")
}

fn request_id() -> RequestId {
    RequestId(format!("fuzukue-{:032x}", rand::random::<u128>()))
}

#[cfg(any(test, feature = "developer-release"))]
async fn owned_exchange(
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin + Send + 'static,
    request: Value,
) -> Result<OwnedJob> {
    match exchange(reader, &mut writer, request).await? {
        Response::JobOwned(id) => Ok(OwnedJob { id, _connection: Box::new(writer) }),
        Response::Error(error) => Err(error.into()),
        _ => bail!("Toryo did not confirm ownership of the job"),
    }
}

async fn exchange(
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    request: Value,
) -> Result<Response> {
    let mut reader = BufReader::new(reader);
    use fuzukue_server_protocol::negotiation::{Hello, DOCUMENT_CONFLICT_SNAPSHOT, LARGE_DOCUMENTS};
    let greeting = read_frame(&mut reader).await?;
    match serde_json::from_slice(&greeting)? {
        Response::Authenticated => {}
        Response::Error(error) => return Err(error.into()),
        _ => return Err(Error::Forbidden.into()),
    }
    // Direct CLI calls also use the authenticated endpoint. Leave all
    // non-document commands and older servers on their original handshake.
    if request["call"]["op"] == "read_document" || request["command"]["op"] == "write_document" {
        #[derive(serde::Deserialize)]
        struct Greeting { hello: Option<Hello> }
        let mut large = false;
        if let Some(peer) = serde_json::from_slice::<Greeting>(&greeting)?.hello {
            let offer = Hello::local(&[LARGE_DOCUMENTS, DOCUMENT_CONFLICT_SNAPSHOT]);
            let mut hello = serde_json::to_vec(&Request::Hello { offer: offer.clone() })?;
            hello.push(b'\n');
            writer.write_all(&hello).await?;
            writer.flush().await?;
            let Response::HelloAck(ack) = serde_json::from_slice(&read_frame(&mut reader).await?)?
                else { bail!("Expected a Toryo handshake") };
            anyhow::ensure!(ack.offer == peer && offer.accepts(&ack), "Invalid Toryo handshake");
            large = ack.supports(LARGE_DOCUMENTS);
        }
        anyhow::ensure!(large || !request["command"]["text"].is_object(),
            "Update Toryo before saving large documents");
    }
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    anyhow::ensure!(frame.len() <= fuzukue_server_protocol::DOCUMENT_FRAME_BYTES,
        "Toryo request exceeds 1 MiB");
    writer.write_all(&frame).await?;
    writer.flush().await?;
    // Keep the request direction open until the response arrives. EOF detaches
    // the server's waiter without affecting a job the server already accepted.
    Ok(serde_json::from_slice(&read_frame(&mut reader).await?)?)
}

async fn read_frame(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Vec<u8>> {
    let mut frame = Vec::new();
    reader
        .take(fuzukue_server_protocol::DOCUMENT_FRAME_BYTES as u64)
        .read_until(b'\n', &mut frame)
        .await?;
    anyhow::ensure!(
        frame.ends_with(b"\n"),
        "Toryo closed before sending a complete reply"
    );
    Ok(frame)
}

fn wsl_command(distro: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("wsl.exe");
    if !distro.is_empty() {
        command.args(["-d", distro]);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_distribution_uses_windows_default() {
        let default = wsl_command("");
        assert_eq!(default.as_std().get_args().count(), 0);
        let named = wsl_command("Ubuntu-26.04");
        assert_eq!(
            named.as_std().get_args().collect::<Vec<_>>(),
            ["-d", "Ubuntu-26.04"]
        );
    }
}
