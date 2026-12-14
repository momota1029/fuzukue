use super::CodexAdapter;
use crate::StopToken;
use fuzukue_server_protocol::rate_limits::{self, RateLimits};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
#[cfg(unix)]
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::process::{Child, Command};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::time::{interval, timeout};

const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 4 * 1024 * 1024;

/// Supervised stdio transport for a native Codex app-server.
pub struct Server {
    #[cfg(unix)]
    child: Child,
    #[cfg(windows)]
    job: crate::windows::Job,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    frame: Vec<u8>,
    queued: VecDeque<Value>,
    sequence: u64,
    rate_limits: Option<RateLimits>,
}

fn launch_args(provider: crate::ModelProvider) -> Vec<&'static str> {
    let mut args = vec![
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
    ];
    if provider == crate::ModelProvider::Openrouter {
        args.extend([
            "-c",
            "model_provider=\"openrouter\"",
            "-c",
            "model_providers.openrouter.name=\"OpenRouter\"",
            "-c",
            "model_providers.openrouter.base_url=\"https://openrouter.ai/api/v1\"",
            "-c",
            "model_providers.openrouter.wire_api=\"responses\"",
            "-c",
            "model_providers.openrouter.env_key=\"OPENROUTER_API_KEY\"",
            "-c",
            "model_providers.openrouter.requires_openai_auth=false",
        ]);
    }
    args
}

// A Finder launch has no login shell. Keep inherit=none for credentials
// and supply only known tool directories to native command processes.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn mac_shell_path(home: Option<&Path>) -> String {
    let mut path = "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin".to_owned();
    if let Some(home) = home.and_then(Path::to_str)
        .filter(|s| s.starts_with('/') && !s.contains(':') && !s.contains(char::is_control))
    {
        path.push_str(&format!(":{home}/.cargo/bin"));
    }
    format!("shell_environment_policy.set.PATH={}", toml::Value::String(path))
}

impl Server {
    pub(super) fn start(
        adapter: &CodexAdapter,
        cwd: &Path,
        stderr: Option<File>,
        provider: crate::ModelProvider,
        target: Option<&Path>,
    ) -> Result<Self, String> {
        Self::spawn(&adapter.executable, cwd, stderr, false, provider, target)
    }

    /// Start the transport for a resident read-only desk.
    pub fn start_resident(executable: &std::ffi::OsStr, cwd: &Path) -> Result<Self, String> {
        Self::spawn(executable, cwd, None, true, crate::ModelProvider::Openai, None)
    }

    fn spawn(
        executable: &std::ffi::OsStr,
        cwd: &Path,
        stderr: Option<File>,
        resident: bool,
        provider: crate::ModelProvider,
        target: Option<&Path>,
    ) -> Result<Self, String> {
        let mut args = launch_args(provider);
        #[cfg(target_os = "macos")]
        let shell_path = mac_shell_path(std::env::home_dir().as_deref());
        #[cfg(target_os = "macos")]
        args.extend(["-c", shell_path.as_str()]);
        if resident {
            // The desk uses a read-only sandbox and needs native file reads for attachments.
            args.extend([
                "-c",
                "features.shell_tool=true",
                "-c",
                "features.unified_exec=true",
                "-c",
                "features.code_mode=false",
                "-c",
                "features.code_mode_only=false",
                "-c",
                "features.codex_hooks=false",
                "-c",
                "features.computer_use=false",
                "-c",
                "features.shell_snapshot=false",
                "-c",
                "features.multi_agent=false",
                "-c",
                "features.multi_agent_v2=false",
                "-c",
                "features.skill_mcp_dependency_install=false",
                "-c",
                "web_search=\"disabled\"",
            ]);
        }
        // The trusted native harness needs account, provider and TLS configuration.
        // Job owner credentials and service-specific environment are kept in Toryo.
        let mut variables: Vec<_> = [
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
            #[cfg(windows)]
            "APPDATA",
            #[cfg(windows)]
            "LOCALAPPDATA",
            #[cfg(windows)]
            "USERPROFILE",
            #[cfg(windows)]
            "SystemRoot",
            #[cfg(windows)]
            "ComSpec",
            #[cfg(windows)]
            "ProgramFiles",
            #[cfg(windows)]
            "ProgramFiles(x86)",
            #[cfg(windows)]
            "ProgramData",
        ]
        .into_iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (name, value)))
        .collect();
        if let Some(target) = target {
            variables.extend(["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"]
                .map(|name| (name, target.as_os_str().to_owned())));
        }
        if provider == crate::ModelProvider::Openrouter {
            variables.retain(|(name, _)| *name != "OPENAI_API_KEY" && *name != "CODEX_API_KEY");
            if let Some(key) = std::env::var_os("OPENROUTER_API_KEY") {
                variables.push(("OPENROUTER_API_KEY", key));
            }
        }
        let launch_error = |error| format!("could not launch Codex app-server: {error}");
        #[cfg(unix)]
        let (child, stdin, stdout) = {
            let mut command = Command::new(executable);
            #[cfg(target_os = "linux")]
            if resident {
                supervise_parent(&mut command);
            }
            let mut child = command
                .args(&args)
                .current_dir(cwd)
                .env_clear()
                .envs(variables)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(stderr.map_or_else(Stdio::null, Stdio::from))
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .map_err(launch_error)?;
            let stdin = child.stdin.take().expect("piped Codex stdin");
            let stdout = child.stdout.take().expect("piped Codex stdout");
            (child, stdin, stdout)
        };
        #[cfg(windows)]
        let (job, stdin, stdout) = {
            let job = crate::windows::Job::create().map_err(launch_error)?;
            let (stdin, stdout) = job
                .spawn_stdio(executable, &args, cwd, &variables, stderr)
                .map_err(launch_error)?;
            let stdin = ChildStdin::from_std(stdin).map_err(launch_error)?;
            let stdout = ChildStdout::from_std(stdout).map_err(launch_error)?;
            (job, stdin, stdout)
        };
        Ok(Self {
            #[cfg(unix)]
            child,
            #[cfg(windows)]
            job,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            frame: Vec::new(),
            queued: VecDeque::new(),
            sequence: 0,
            rate_limits: None,
        })
    }

    pub(super) async fn initialize(&mut self) -> Result<(), String> {
        self.initialize_as("toryo").await
    }

    pub async fn initialize_as(&mut self, client: &str) -> Result<(), String> {
        self.call(
            "initialize",
            json!({
                "clientInfo":{"name":client,"version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true}
            }),
            None,
        )
        .await?;
        self.send(json!({"method":"initialized"})).await
    }

    /// Make a request before handing off the transport to a multiplexed caller.
    pub async fn call(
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
                        if method == "account/rateLimits/read" {
                            self.observe_rate_limits(result);
                        }
                        return Ok(result.clone());
                    }
                    let error = frame["error"]["message"]
                        .as_str()
                        .unwrap_or("invalid JSON-RPC response");
                    return Err(format!("Codex {method}: {error}"));
                }
                if frame["method"] == "account/rateLimits/updated" && frame.get("id").is_none() {
                    continue;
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

    /// Read one frame, retaining any partial line if the caller cancels the read.
    pub async fn read(&mut self) -> Result<Value, String> {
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
        let parsed: Result<Value, String> = serde_json::from_slice(&self.frame)
            .map_err(|error| format!("invalid Codex protocol frame: {error}"));
        self.frame.clear();
        if let Ok(frame) = &parsed {
            if frame["method"] == "account/rateLimits/updated" && frame.get("id").is_none() {
                self.observe_rate_limits(frame);
            }
        }
        parsed
    }

    fn observe_rate_limits(&mut self, frame: &Value) {
        let update = RateLimits::codex_account(frame, rate_limits::now());
        if !update.windows.is_empty() {
            if let Some(previous) = &mut self.rate_limits {
                previous.merge(update);
            } else {
                self.rate_limits = Some(update);
            }
        }
    }

    pub fn take_rate_limits(&mut self) -> Option<RateLimits> {
        self.rate_limits.take()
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

    pub fn request_sequence(&self) -> u64 {
        self.sequence
    }

    fn allocate(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    pub async fn send(&mut self, value: Value) -> Result<(), String> {
        let mut frame = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        frame.push(b'\n');
        let stdin = self.stdin.as_mut().ok_or("Codex stdin is closed")?;
        timeout(RPC_TIMEOUT, stdin.write_all(&frame))
            .await
            .map_err(|_| "Codex stdin timed out".to_owned())?
            .map_err(|error| format!("Codex stdin: {error}"))
    }

    pub async fn shutdown(mut self) -> Result<(), String> {
        // Give the native server time to flush the rollout before stopping its tree.
        drop(self.stdin.take());
        tokio::time::sleep(Duration::from_millis(100)).await;
        #[cfg(unix)]
        return self.stop_group().await;
        #[cfg(windows)]
        self.job
            .stop()
            .map_err(|error| format!("could not stop Codex Job Object: {error}"))
    }

    #[cfg(unix)]
    async fn stop_group(&mut self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        let mut group = {
            use crate::macos_cleanup::{GroupMembers, ProcessGroup};
            let Some(pid) = self.child.id() else { return Ok(()) };
            let mut group = crate::macos::ChildGroup(pid as libc::pid_t);
            // waitid(WNOWAIT) reserves the PID until our last possible signal.
            // Darwin returns EPERM for a group containing only a zombie.
            let done = group.poll_leader().map_err(|e| format!("could not observe Codex leader: {e}"))?.is_some();
            if !done || !matches!(group.group_members(), GroupMembers::LeaderOnly) {
                if let Err(error) = group.signal_group() {
                    // The child may have exited between waitid and kill. Require
                    // positive evidence of exit, then verify the group below.
                    if !matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM))
                        || !matches!(group.poll_leader(), Ok(Some(_)))
                    {
                        return Err(format!("could not stop Codex process group: {error}"));
                    }
                }
            }
            group
        };
        #[cfg(not(target_os = "macos"))]
        self.signal_group()?;
        timeout(Duration::from_secs(3), self.child.wait())
            .await
            .map_err(|_| "Codex did not stop".to_owned())?
            .map_err(|error| format!("could not reap Codex: {error}"))?;
        #[cfg(target_os = "macos")]
        {
            use crate::macos_cleanup::ProcessGroup;
            // No signals after reaping. libproc snapshots can miss a new child.
            timeout(Duration::from_secs(3), async {
                while !group.group_is_empty().map_err(|e| format!("could not verify Codex process group: {e}"))? {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Ok::<_, String>(())
            }).await.map_err(|_| "Codex process group still has descendants".to_owned())??;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn signal_group(&mut self) -> Result<(), String> {
        // Keep the PID unreaped until the group has been signalled.
        if let Some(pid) = self.child.id() {
            // SAFETY: this PID is owned by the un-reaped child and is its process group ID.
            if unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(format!("could not stop Codex process group: {error}"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod shutdown_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fixture(dir: &Path, script: &str) -> CodexAdapter {
        let path = dir.join("app-server");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        CodexAdapter::new(path)
    }

    #[test]
    fn settings_return_the_catalog_result_when_the_leader_exits_on_eof() {
        let temp = tempfile::tempdir().unwrap();
        let adapter = fixture(temp.path(), r#"
            read -r initialize
            echo '{"id":1,"result":{}}'
            read -r initialized
            read -r list
            echo '{"id":2,"result":{"data":[{"id":"alias","model":"fixture"}]}}'
            while read -r ignored; do :; done
            exit 0
        "#);
        let check = |name| {
            let request = serde_json::from_value(json!({
                "workspace":"test", "snapshot":"snapshot", "adapter":"codex",
                "model":name, "instruction":"", "permissions":{"mode":"ReadOnly"}
            })).unwrap();
            adapter.validate(temp.path(), &request, crate::ModelProvider::Openai)
        };
        assert_eq!(check("alias").unwrap(), "fixture");
        assert!(check("unknown").unwrap_err().to_string().contains("model unknown is unavailable"));
    }

    #[tokio::test]
    async fn exited_leader_does_not_hide_a_live_descendant() {
        let temp = tempfile::tempdir().unwrap();
        let adapter = fixture(temp.path(), "sleep 30 & echo ready; exit 0");
        let mut server = Server::start(&adapter, temp.path(), None, crate::ModelProvider::Openai, None).unwrap();
        let mut line = String::new();
        server.stdout.read_line(&mut line).await.unwrap();
        assert_eq!(line, "ready\n");
        // Only the descendant still holds the write end. EOF proves cleanup.
        tokio::time::sleep(Duration::from_millis(100)).await;
        server.stop_group().await.unwrap();
        assert_eq!(timeout(Duration::from_secs(2), server.stdout.read_line(&mut line)).await.unwrap().unwrap(), 0);
    }
}

#[cfg(test)]
mod provider_tests {
    use super::launch_args;
    use crate::ModelProvider;

    #[cfg(unix)]
    #[test]
    fn mac_worker_path_only_adds_known_tool_directories() {
        let setting = super::mac_shell_path(Some(std::path::Path::new("/Users/My Home")));
        let parsed: toml::Table = toml::from_str(&setting).unwrap();
        assert_eq!(parsed["shell_environment_policy"]["set"]["PATH"].as_str(),
            Some("/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin:/Users/My Home/.cargo/bin"));
        assert_eq!(super::mac_shell_path(Some(std::path::Path::new("/x:."))), super::mac_shell_path(None));
        assert!(launch_args(ModelProvider::Openai).contains(&"shell_environment_policy.inherit=\"none\""));
    }

    #[test]
    fn openrouter_overrides_are_per_process_and_reference_only_an_env_name() {
        let normal = launch_args(ModelProvider::Openai);
        let router = launch_args(ModelProvider::Openrouter);
        assert_eq!(&router[..normal.len()], normal);
        assert!(router.contains(&"model_provider=\"openrouter\""));
        assert!(router.contains(&"model_providers.openrouter.env_key=\"OPENROUTER_API_KEY\""));
        assert!(router.contains(&"model_providers.openrouter.wire_api=\"responses\""));
        assert!(!normal.iter().any(|arg| arg.contains("openrouter")));
    }
}

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.signal_group();
    }
}

#[cfg(target_os = "linux")]
fn supervise_parent(command: &mut Command) {
    // The child can be orphaned before pre_exec runs. Check both sides of prctl.
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: only async-signal-safe system calls run between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
            }
            Ok(())
        });
    }
}

#[cfg(all(test, windows))]
mod windows_provider_tests {
    use super::*;

    #[test]
    fn openrouter_process_receives_the_environment_not_a_key_argument() {
        if std::env::var_os("TORYO_ROUTER_WINDOWS_MOCK").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "agent::codex::transport::windows_provider_tests::openrouter_process_receives_the_environment_not_a_key_argument"])
                .env("TORYO_ROUTER_WINDOWS_MOCK", "1")
                .env("OPENROUTER_API_KEY", "synthetic-value")
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("mock.rs");
        let executable = temp.path().join("mock-codex.exe");
        std::fs::write(&source, r##"
            fn main() {
                let args: Vec<_> = std::env::args().collect();
                if std::env::var("OPENROUTER_API_KEY").ok().as_deref() != Some("synthetic-value")
                    || !args.iter().any(|arg| arg == "model_provider=\"openrouter\"")
                    || args.iter().any(|arg| arg.contains("synthetic-value")) {
                    std::process::exit(3);
                }
                println!("{}", r#"{"ready":true}"#);
            }
        "##).unwrap();
        assert!(std::process::Command::new("rustc").arg(&source).arg("-o")
            .arg(&executable).status().unwrap().success());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let adapter = super::super::CodexAdapter::new(executable);
            let mut server = Server::start(&adapter, temp.path(), None, crate::ModelProvider::Openrouter, None).unwrap();
            assert_eq!(server.next().await.unwrap()["ready"], true);
            server.shutdown().await.unwrap();
        });
    }
}
