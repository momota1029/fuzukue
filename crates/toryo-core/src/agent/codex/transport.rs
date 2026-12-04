use super::CodexAdapter;
use crate::StopToken;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{interval, timeout};

const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 4 * 1024 * 1024;

pub(super) struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    frame: Vec<u8>,
    queued: VecDeque<Value>,
    sequence: u64,
}

impl Server {
    pub(super) fn start(
        adapter: &CodexAdapter,
        cwd: &Path,
        stderr: Option<File>,
    ) -> Result<Self, String> {
        let mut command = Command::new(&adapter.executable);
        command
            .args([
                "app-server",
                "--stdio",
                "-c",
                "mcp_servers={}",
                "-c",
                "features.apps=false",
                "-c",
                "features.plugins=false",
                "-c",
                "shell_environment_policy.inherit=\"none\"",
            ])
            .current_dir(cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.map_or_else(Stdio::null, Stdio::from))
            .process_group(0)
            .kill_on_drop(true);
        // The trusted native harness needs account, provider and TLS configuration.
        // Job owner credentials and service-specific environment are kept in Toryo.
        for name in [
            "HOME",
            "CODEX_HOME",
            "PATH",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "TMP",
            "TEMP",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not launch Codex app-server: {error}"))?;
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("piped Codex stdout"));
        Ok(Self {
            child,
            stdin,
            stdout,
            frame: Vec::new(),
            queued: VecDeque::new(),
            sequence: 0,
        })
    }

    pub(super) async fn initialize(&mut self) -> Result<(), String> {
        self.call(
            "initialize",
            json!({
                "clientInfo":{"name":"toryo","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true}
            }),
            None,
        )
        .await?;
        self.send(json!({"method":"initialized"})).await
    }

    pub(super) async fn call(
        &mut self,
        method: &str,
        params: Value,
        stop: Option<&StopToken>,
    ) -> Result<Value, String> {
        let id = self.allocate();
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        let mut poll = interval(Duration::from_millis(40));
        timeout(RPC_TIMEOUT, async {
            loop {
                let frame = tokio::select! {
                    value = self.read() => value?,
                    _ = poll.tick(), if stop.is_some() => {
                        if stop.is_some_and(|stop| stop.reason().is_some()) {
                            return Err("Codex launch was interrupted".into());
                        }
                        continue;
                    }
                };
                if frame["id"] == id && frame.get("method").is_none() {
                    if let Some(result) = frame.get("result") {
                        return Ok(result.clone());
                    }
                    let error = frame["error"]["message"]
                        .as_str()
                        .unwrap_or("invalid JSON-RPC response");
                    return Err(format!("Codex {method}: {error}"));
                }
                if method == "turn/start" && self.queued.len() < 128 {
                    self.queued.push_back(frame);
                } else if let Some(id) = frame.get("id").filter(|_| frame.get("method").is_some()) {
                    self.reject(id, "Toryo is waiting for Codex to open the turn")
                        .await?;
                }
            }
        })
        .await
        .map_err(|_| format!("Codex {method} timed out"))?
    }

    pub(super) async fn next(&mut self) -> Result<Value, String> {
        match self.queued.pop_front() {
            Some(value) => Ok(value),
            None => self.read().await,
        }
    }

    async fn read(&mut self) -> Result<Value, String> {
        let remaining = MAX_FRAME.saturating_sub(self.frame.len());
        let count = (&mut self.stdout)
            .take(remaining as u64)
            .read_until(b'\n', &mut self.frame)
            .await
            .map_err(|error| format!("Codex stdout: {error}"))?;
        if count == 0 && self.frame.is_empty() {
            return Err("Codex app-server closed stdout".into());
        }
        if !self.frame.ends_with(b"\n") {
            return Err("Codex sent an incomplete or oversized protocol frame".into());
        }
        let parsed = serde_json::from_slice(&self.frame)
            .map_err(|error| format!("invalid Codex protocol frame: {error}"));
        self.frame.clear();
        parsed
    }

    pub(super) async fn reply(&mut self, id: &Value, result: Value) -> Result<(), String> {
        self.send(json!({"id":id,"result":result})).await
    }

    pub(super) async fn reject(&mut self, id: &Value, reason: &str) -> Result<(), String> {
        self.send(json!({"id":id,"error":{"code":-32601,"message":reason}}))
            .await
    }

    pub(super) async fn send_interrupt(&mut self, thread: &str, turn: &str) -> Result<(), String> {
        let id = self.allocate();
        self.send(
            json!({"id":id,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}}),
        )
        .await
    }

    fn allocate(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    async fn send(&mut self, value: Value) -> Result<(), String> {
        let mut frame = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        frame.push(b'\n');
        let stdin = self.stdin.as_mut().ok_or("Codex stdin is closed")?;
        timeout(RPC_TIMEOUT, stdin.write_all(&frame))
            .await
            .map_err(|_| "Codex stdin timed out".to_owned())?
            .map_err(|error| format!("Codex stdin: {error}"))
    }

    pub(super) async fn shutdown(mut self) -> Result<(), String> {
        // Closing stdin gives the native server time to flush the rollout. Keep the
        // PID unreaped until the group has been signalled.
        drop(self.stdin.take());
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some(pid) = self.child.id() {
            // SAFETY: this PID is owned by the un-reaped child and is its process group ID.
            if unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(format!("could not stop Codex process group: {error}"));
                }
            }
        }
        timeout(Duration::from_secs(3), self.child.wait())
            .await
            .map_err(|_| "Codex did not stop".to_owned())?
            .map_err(|error| format!("could not reap Codex: {error}"))?;
        Ok(())
    }
}
