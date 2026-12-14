//! Supervised newline-delimited Claude CLI transport.

use super::ClaudeLaunch;
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::time::timeout;

const MAX_FRAME: usize = 4 * 1024 * 1024;

/// A single supervised Claude CLI process.
pub struct ClaudeProcess {
    #[cfg(unix)]
    child: tokio::process::Child,
    #[cfg(windows)]
    job: crate::windows::Job,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    frame: Vec<u8>,
}

impl ClaudeProcess {
    /// Build a Claude command with the login location used by both probes and turns.
    pub fn command(executable: &OsStr) -> std::process::Command {
        #[cfg(windows)]
        let native = (executable == OsStr::new("claude"))
            .then(std::env::home_dir)
            .flatten()
            .map(|home| home.join(r".local\bin\claude.exe"))
            .filter(|path| path.is_file());
        #[cfg(windows)]
        let executable = native.as_deref().map(Path::as_os_str).unwrap_or(executable);
        let mut command = std::process::Command::new(executable);
        #[cfg(not(target_os = "macos"))]
        if let Some(dir) = config_directory(
            std::env::var_os("CLAUDE_CONFIG_DIR"),
            std::env::home_dir().as_deref(),
        ) {
            command.env("CLAUDE_CONFIG_DIR", dir);
        }
        command
    }

    /// Launch with the user's native authentication and the specified CLI options.
    pub fn start(executable: &OsStr, cwd: &Path, launch: &ClaudeLaunch) -> Result<Self, String> {
        let mut command = Self::command(executable);
        launch.apply(&mut command).map_err(|_| "invalid Claude launch options")?;
        command.current_dir(cwd);
        #[cfg(unix)]
        let (child, stdin, stdout) = {
            use std::process::Stdio;
            let mut command = tokio::process::Command::from(command);
            let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped())
                .stderr(Stdio::null()).process_group(0).kill_on_drop(true)
                .spawn().map_err(|error| format!("could not launch Claude Code: {error}"))?;
            let stdin = child.stdin.take().ok_or("Claude stdin unavailable")?;
            let stdout = child.stdout.take().ok_or("Claude stdout unavailable")?;
            (child, stdin, stdout)
        };
        #[cfg(windows)]
        let (job, stdin, stdout) = {
            let args: Vec<&str> = command.get_args().map(|arg| arg.to_str()
                .ok_or("Claude requires Unicode arguments")).collect::<Result<_, _>>()?;
            let mut environment: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString> =
                std::env::vars_os().collect();
            for (name, value) in command.get_envs() {
                environment.retain(|key, _| !key.eq_ignore_ascii_case(name));
                if let Some(value) = value {
                    environment.insert(name.to_owned(), value.to_owned());
                }
            }
            let environment: Vec<_> = environment.into_iter().map(|(name, value)| {
                name.into_string().map(|name| (name, value))
                    .map_err(|_| "Claude requires Unicode environment names")
            }).collect::<Result<_, _>>()?;
            let borrowed: Vec<_> = environment.iter().map(|(name, value)| (name.as_str(), value.clone())).collect();
            let job = crate::windows::Job::create()
                .map_err(|error| format!("could not create Claude Job Object: {error}"))?;
            let (stdin, stdout) = job.spawn_stdio(executable, &args, cwd, &borrowed, None)
                .map_err(|error| format!("could not launch Claude Code: {error}"))?;
            (job, ChildStdin::from_std(stdin).map_err(|error| error.to_string())?,
                ChildStdout::from_std(stdout).map_err(|error| error.to_string())?)
        };
        Ok(Self {
            #[cfg(unix)]
            child,
            #[cfg(windows)]
            job,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            frame: Vec::new(),
        })
    }

    /// Send one user message; delivery is confirmed only by later CLI events.
    pub async fn send(&mut self, text: &str) -> Result<(), String> {
        self.send_content(&Value::String(text.to_owned())).await
    }

    /// Encodes a supported image for Claude Code's streaming input.
    /// Files above the native image limit are available to the caller by path.
    pub async fn image_content(path: &Path, media_type: &str, size: u64) -> Result<Option<Value>, String> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        if !matches!(media_type, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
            || size > fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT
        {
            return Ok(None);
        }
        let bytes = tokio::fs::read(path).await.map_err(|error| error.to_string())?;
        Ok(Some(json!({
            "type": "image",
            "source": {"type":"base64","media_type":media_type,"data":STANDARD.encode(bytes)},
        })))
    }

    /// Sends a string or native Claude Code content blocks in a user message.
    pub async fn send_content(&mut self, content: &Value) -> Result<(), String> {
        self.write_frame(&json!({
            "type":"user", "message":{"role":"user","content":content}, "parent_tool_use_id":null
        })).await
    }

    /// Send a control response on the same stream as turn input.
    pub async fn write_frame(&mut self, frame: &Value) -> Result<(), String> {
        let mut frame = serde_json::to_vec(frame).map_err(|error| error.to_string())?;
        frame.push(b'\n');
        let stdin = self.stdin.as_mut().ok_or("Claude stdin is closed")?;
        timeout(Duration::from_secs(15), stdin.write_all(&frame)).await
            .map_err(|_| "Claude stdin timed out".to_owned())?
            .map_err(|error| format!("Claude stdin: {error}"))
    }

    /// Read one bounded JSON frame. EOF is reported separately from malformed output.
    pub async fn next(&mut self) -> Result<Option<Value>, String> {
        let remaining = MAX_FRAME.saturating_sub(self.frame.len());
        let count = (&mut self.stdout).take(remaining as u64)
            .read_until(b'\n', &mut self.frame).await
            .map_err(|error| format!("Claude stdout: {error}"))?;
        if count == 0 && self.frame.is_empty() {
            return Ok(None);
        }
        if !self.frame.ends_with(b"\n") {
            return Err("Claude sent an incomplete or oversized protocol frame".into());
        }
        let result = serde_json::from_slice(&self.frame)
            .map(Some).map_err(|_| "invalid Claude protocol frame".to_owned());
        self.frame.clear();
        result
    }

    /// Request a graceful interrupt where native signaling supports it.
    #[cfg(unix)]
    pub fn interrupt(&mut self) -> Result<(), String> {
        let pid = self.child.id().ok_or("Claude process already exited")?;
        // SAFETY: the unreaped child owns the process group created at spawn.
        if unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGINT) } != 0 {
            return Err(format!("could not interrupt Claude: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    /// Native Windows graceful interruption has not yet been verified.
    #[cfg(windows)]
    pub fn interrupt(&mut self) -> Result<(), String> {
        Err("Claude graceful interrupt is not yet verified on Windows".into())
    }

    /// Close the input and let the CLI flush its session before reaping its process tree.
    pub async fn finish(mut self) -> Result<(), String> {
        drop(self.stdin.take());
        let _ = timeout(Duration::from_secs(3), async {
            while let Ok(Some(_)) = self.next().await {}
        }).await;
        self.shutdown().await
    }

    /// Stop the owned process tree and wait for cleanup.
    pub async fn shutdown(mut self) -> Result<(), String> {
        drop(self.stdin.take());
        #[cfg(target_os = "macos")]
        return crate::macos::stop_agent_group(&mut self.child, "Claude").await;
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            self.kill_group()?;
            timeout(Duration::from_secs(3), self.child.wait()).await
                .map_err(|_| "Claude did not stop".to_owned())?
                .map_err(|error| format!("could not reap Claude: {error}"))?;
            Ok(())
        }
        #[cfg(windows)]
        {
            self.job.stop().map_err(|error| format!("could not stop Claude Job Object: {error}"))
        }
    }

    #[cfg(unix)]
    fn kill_group(&mut self) -> Result<(), String> {
        if let Some(pid) = self.child.id() {
            // SAFETY: the unreaped child owns the process group created at spawn.
            if unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(format!("could not stop Claude process group: {error}"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn config_directory(
    override_dir: Option<std::ffi::OsString>,
    home: Option<&Path>,
) -> Option<std::path::PathBuf> {
    if let Some(dir) = override_dir.filter(|dir| !dir.is_empty()) {
        return Some(dir.into());
    }
    home.filter(|home| home.is_absolute()).map(|home| home.join(".claude"))
}

#[test]
fn claude_config_defaults_to_the_user_profile_and_honors_an_override() {
    let profile = tempfile::tempdir().unwrap();
    let home = profile.path();
    assert_eq!(config_directory(None, Some(home)), Some(home.join(".claude")));
    assert_eq!(config_directory(Some("".into()), Some(home)), Some(home.join(".claude")));
    let custom = home.join("claude-custom");
    assert_eq!(config_directory(Some(custom.clone().into()), Some(home)), Some(custom));
    assert_eq!(config_directory(None, Some(Path::new("relative-home"))), None);
}

#[cfg(unix)]
impl Drop for ClaudeProcess {
    fn drop(&mut self) {
        let _ = self.kill_group();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    #[ignore = "requires signed-in Claude Code and makes one model request"]
    async fn cli_transport_live_mcp_environment_smoke() {
        use axum::{extract::State, http::{HeaderMap, StatusCode}, response::IntoResponse,
            routing::post, Json, Router};
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        async fn mcp(State(seen): State<Arc<AtomicBool>>, headers: HeaderMap, Json(input): Json<Value>)
            -> axum::response::Response {
            if headers.get("authorization").and_then(|value| value.to_str().ok())
                != Some("Bearer synthetic-mcp-value") {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            seen.store(true, Ordering::SeqCst);
            let Some(id) = input.get("id") else { return StatusCode::ACCEPTED.into_response(); };
            let result = match input["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion":input["params"]["protocolVersion"],
                    "capabilities":{"tools":{}}, "serverInfo":{"name":"fixture","version":"1"}
                }),
                Some("tools/list") => json!({"tools":[]}),
                Some("ping") => json!({}),
                _ => return StatusCode::BAD_REQUEST.into_response(),
            };
            Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(AtomicBool::new(false));
        let app = Router::new().route("/mcp", post(mcp)).with_state(seen.clone());
        let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
        let temp = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"])
            .current_dir(temp.path()).status().unwrap().success());
        let launch = ClaudeLaunch {
            model: "haiku".into(), no_session_persistence: true,
            mcp: Some(crate::AgentMcpConnection {
                url: format!("http://{address}/mcp"), bearer: "synthetic-mcp-value".into(),
            }),
            ..Default::default()
        };
        let mut process = ClaudeProcess::start(OsStr::new("claude"), temp.path(), &launch).unwrap();
        process.send("Reply with exactly READY. Do not use tools.").await.unwrap();
        let connected = tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(frame) = process.next().await.unwrap() {
                if frame["type"] == "system" && frame["subtype"] == "init" {
                    return frame["mcp_servers"].as_array().is_some_and(|servers|
                        servers.iter().any(|server| server["name"] == "toryo" && server["status"] == "connected"));
                }
            }
            false
        }).await.unwrap();
        process.shutdown().await.unwrap();
        server.abort();
        assert!(seen.load(Ordering::SeqCst));
        assert!(connected);
    }

    #[tokio::test]
    #[ignore = "requires signed-in Claude Code and makes one model request"]
    async fn cli_transport_live_stream_input_smoke() {
        let temp = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"])
            .current_dir(temp.path()).status().unwrap().success());
        let launch = ClaudeLaunch {
            model: "haiku".into(), no_session_persistence: true, ..Default::default()
        };
        let mut process = ClaudeProcess::start(OsStr::new("claude"), temp.path(), &launch).unwrap();
        process.send("Reply with exactly READY. Do not use tools.").await.unwrap();
        let mut decoder = crate::ClaudeStreamDecoder::default();
        let mut text = String::new();
        let complete = tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(frame) = process.next().await.unwrap() {
                for event in decoder.decode(&frame) {
                    match event {
                        crate::ClaudeStreamEvent::Text { text: part } => text.push_str(&part),
                        crate::ClaudeStreamEvent::Completed { success, .. } => return success,
                        _ => {}
                    }
                }
            }
            false
        }).await.unwrap();
        process.shutdown().await.unwrap();
        assert!(complete);
        assert_eq!(text.trim(), "READY");
    }

    #[tokio::test]
    async fn cli_transport_interrupts_its_process_group() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("mock-claude");
        std::fs::write(&executable, r##"#!/bin/sh
trap 'printf "%s\n" "{\"type\":\"result\",\"subtype\":\"interrupted\"}"; exit 0' INT
printf '%s\n' '{"type":"system","subtype":"ready"}'
while :; do :; done
"##).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let launch = ClaudeLaunch { model: "mock".into(), ..Default::default() };
        let mut process = ClaudeProcess::start(executable.as_os_str(), temp.path(), &launch).unwrap();
        assert_eq!(process.next().await.unwrap().unwrap()["subtype"], "ready");
        process.interrupt().unwrap();
        let event = tokio::time::timeout(Duration::from_secs(3), process.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(event["subtype"], "interrupted");
        process.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cli_transport_sends_input_and_reads_framed_events() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("mock-claude");
        std::fs::write(&executable, concat!(
            "#!/bin/sh\n",
            "IFS= read -r input\n",
            "printf '%s\\n' '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"session\"}'\n",
            "printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}'\n",
        )).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let launch = ClaudeLaunch { model: "mock".into(), ..Default::default() };
        let mut process = ClaudeProcess::start(executable.as_os_str(), temp.path(), &launch).unwrap();
        process.send("synthetic").await.unwrap();
        assert_eq!(process.next().await.unwrap().unwrap()["session_id"], "session");
        assert_eq!(process.next().await.unwrap().unwrap()["subtype"], "success");
        assert!(process.next().await.unwrap().is_none());
        process.shutdown().await.unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[tokio::test]
    async fn cli_transport_runs_a_native_mock_process() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("mock.rs");
        let executable = temp.path().join("mock-claude.exe");
        std::fs::write(&source, r##"
            use std::io;
            fn main() {
                let mut input = String::new();
                io::stdin().read_line(&mut input).unwrap();
                println!("{}", r#"{"type":"system","session_id":"session"}"#);
                println!("{}", r#"{"type":"result","subtype":"success"}"#);
            }
        "##).unwrap();
        assert!(std::process::Command::new("rustc")
            .arg(&source).arg("-o").arg(&executable)
            .status().unwrap().success());
        let launch = ClaudeLaunch { model: "mock".into(), ..Default::default() };
        let mut process = ClaudeProcess::start(executable.as_os_str(), temp.path(), &launch).unwrap();
        process.send("synthetic").await.unwrap();
        assert_eq!(process.next().await.unwrap().unwrap()["session_id"], "session");
        assert_eq!(process.next().await.unwrap().unwrap()["subtype"], "success");
        assert!(process.next().await.unwrap().is_none());
        process.shutdown().await.unwrap();
    }
}
