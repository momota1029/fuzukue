//! The stdio bridge provided by the Toryo server candidate at 65b3b77.

use crate::settings::Toryo;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fmt, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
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
    _child: Child,
    _input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Session {
    pub async fn next(&mut self) -> Result<Reply> {
        read(&mut self.output).await
    }
}

async fn read(output: &mut BufReader<ChildStdout>) -> Result<Reply> {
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
        timeout(DEADLINE, async {
            self.connect(scope, call).await?.next().await?.expect(reply)
        })
        .await
        .context("Timed out waiting for Toryo")?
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
        let key = tokio::fs::read_to_string(&self.owner_key_file)
            .await
            .with_context(|| {
                format!(
                    "Read the Toryo owner key file {}",
                    self.owner_key_file.display()
                )
            })?;
        let key = key.trim();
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
        let mut output = BufReader::new(child.stdout.take().expect("piped stdout"));
        read(&mut output).await?.expect("authenticated")?;
        let mut input = child.stdin.take().expect("piped stdin");
        input.write_all(&frame).await?;
        input.flush().await?;
        // Keep stdin open until the response or event stream ends. The Unix
        // listener treats its input EOF as the caller detaching.
        Ok(Session {
            _child: child,
            _input: input,
            output,
        })
    }
}
