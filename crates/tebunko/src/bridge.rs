//! Owner and agent requests over a WSL stdio bridge or a native Windows pipe.

use crate::settings::Toryo;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fmt, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

const MAX_FRAME: u64 = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
pub struct Reply {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub value: Value,
}

impl Reply {
    pub fn expect(self, kind: &str) -> Result<Value> {
        ensure!(
            self.kind == kind,
            "Expected Toryo {kind}, got {}",
            self.kind
        );
        Ok(self.value)
    }
}

#[derive(Debug)]
pub struct RemoteError(pub Value);

impl RemoteError {
    pub fn kind(&self) -> &str {
        self.0
            .as_str()
            .or_else(|| self.0.as_object()?.keys().next().map(String::as_str))
            .unwrap_or("Unknown")
    }
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(reason) = self.0["AgentSettings"].as_str() {
            return write!(f, "Toryo rejected the Codex settings: {reason}");
        }
        write!(f, "Toryo rejected the request ({})", self.kind())
    }
}

impl std::error::Error for RemoteError {}

pub struct Session {
    _child: Option<Child>,
    _input: Box<dyn AsyncWrite + Unpin + Send>,
    output: BufReader<Box<dyn AsyncRead + Unpin + Send>>,
}

impl Session {
    async fn start(
        reader: impl AsyncRead + Unpin + Send + 'static,
        mut writer: impl AsyncWrite + Unpin + Send + 'static,
        child: Option<Child>,
        frame: &[u8],
    ) -> Result<Self> {
        let mut output = BufReader::new(Box::new(reader) as Box<dyn AsyncRead + Unpin + Send>);
        read(&mut output).await?.expect("authenticated")?;
        writer.write_all(frame).await?;
        writer.flush().await?;
        // Input EOF detaches the caller, including while following job events.
        Ok(Self {
            _child: child,
            _input: Box::new(writer),
            output,
        })
    }

    pub async fn next(&mut self) -> Result<Reply> {
        read(&mut self.output).await
    }
}

async fn read(output: &mut BufReader<impl AsyncRead + Unpin>) -> Result<Reply> {
    let mut frame = Vec::new();
    output.take(MAX_FRAME).read_until(b'\n', &mut frame).await?;
    ensure!(
        frame.ends_with(b"\n"),
        "Toryo bridge closed without a complete response"
    );
    let reply = serde_json::from_slice::<Reply>(&frame)?;
    if reply.kind == "error" {
        return Err(RemoteError(reply.value).into());
    }
    Ok(reply)
}

impl Toryo {
    pub async fn command(&self, command: Value, reply: &str) -> Result<Value> {
        self.call("command", command, reply).await
    }

    pub async fn agent(&self, call: Value, reply: &str) -> Result<Value> {
        self.call("agent", call, reply).await
    }

    async fn call(&self, scope: &str, call: Value, reply: &str) -> Result<Value> {
        // On Windows these calls copy and fingerprint the full working tree.
        // Keep the connection deadline short while allowing that disk work to finish.
        let copies_tree = self.management_directory.is_some()
            && matches!(
                call["op"].as_str(),
                Some("observe_workspace" | "submit" | "develop")
            );
        let mut session = timeout(DEADLINE, self.connect(scope, call))
            .await
            .context("Timed out connecting to Toryo")??;
        let deadline = if copies_tree {
            Duration::from_secs(600)
        } else {
            DEADLINE
        };
        timeout(deadline, session.next())
            .await
            .context("Timed out waiting for Toryo")??
            .expect(reply)
    }

    pub async fn events(&self, job: &str, after: Option<u64>) -> Result<Session> {
        timeout(
            DEADLINE,
            self.connect("agent", json!({"op":"events", "job":job, "after":after})),
        )
        .await
        .context("Timed out opening the Toryo event stream")?
    }

    async fn connect(&self, scope: &str, call: Value) -> Result<Session> {
        let from_file;
        let key = if let Some(key) = self.stdin_owner_key.as_deref() {
            key
        } else {
            from_file = tokio::fs::read_to_string(&self.owner_key_file)
                .await
                .with_context(|| {
                    format!(
                        "Read the Toryo owner key file {}",
                        self.owner_key_file.display()
                    )
                })?;
            from_file.trim_start_matches('\u{feff}').trim()
        };
        ensure!(!key.is_empty(), "The Toryo owner key file is empty");
        let request = match scope {
            "agent" => json!({"op":"agent", "owner_key":key, "call":call}),
            _ => json!({"op":"owner_command", "owner_key":key, "command":call}),
        };
        let mut frame = serde_json::to_vec(&request)?;
        frame.push(b'\n');
        ensure!(
            frame.len() as u64 <= MAX_FRAME,
            "Toryo request exceeds its 1 MiB frame limit"
        );

        #[cfg(windows)]
        if let Some(directory) = &self.management_directory {
            use toryo_core::local::{connect_pipe, discover_pipe};
            let path = discover_pipe(directory)?;
            let (reader, writer) = tokio::io::split(connect_pipe(&path).await?);
            return Session::start(reader, writer, None, &frame).await;
        }

        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("wsl.exe");
            command.args([
                "--distribution",
                &self.distro,
                "--user",
                &self.user,
                "--exec",
                &self.bridge,
            ]);
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
            command
        };
        // Exercise the same bridge locally without wsl.exe when developing on Linux.
        #[cfg(not(windows))]
        let mut command = Command::new(&self.bridge);
        let mut child = command
            .args(["--bridge", &self.socket])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("Start the Toryo bridge")?;
        let output = child.stdout.take().expect("piped stdout");
        let input = child.stdin.take().expect("piped stdin");
        Session::start(output, input, Some(child), &frame).await
    }
}
