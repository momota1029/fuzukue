use super::{parse_args, result_spill};
use crate::{Workspace, cancellation::Cancellation};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use fuzukue_proto::{ApprovalOwner, ApprovalRisk, FullApprovalMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::File;
use std::future::{Future, pending, ready};
use std::io::ErrorKind;
use std::os::unix::{fs::MetadataExt, process::ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::watch;

pub(crate) const NAME: &str = "exec";
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
const MAX_COMMAND_BYTES: usize = 16 * 1024;
const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;
const INLINE_STREAM_BYTES: usize = 1024;
const FULL_REQUIRED: &str = "exec requires active workspace full approval. It is off or expired. Use github_issues_read for GitHub issues or github_issue_create from the front desk. For other commands, use the backend's native shell and ask the user to press Allow if an approval card appears.";
pub(super) const TRUST_REQUIRED: &str = "exec requires an active trusted front-desk turn with effective full access, or a trusted worker assignment with exec authority. Automatic front-desk turns qualify with effective full access and no detected external input. Plan mode and external-input turns are excluded. Use github_issues_read or github_pr_read for GitHub and fs_read for local files.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    command: String,
    description: Option<String>,
    cwd: Option<PathBuf>,
    timeout_ms: Option<u64>,
}

pub(super) fn definition() -> Value {
    json!({
        "name": NAME,
        "description": harness_text!(
            "Run Bash with closed stdin in an active front-desk turn with effective full access and no detected external input, or in a trusted worker assignment with exec authority. Eligible automatic turns can call exec without a new chat message. Pushes, external writes, history-destroying Git, administrator and credential commands still wait for the user's approval. Long stdout and stderr include a workspace-relative path and bounded head/tail. The command runs in the host environment with the server's OS permissions.",
            "実効権限が全て許可で外部入力が検出されていない受付ターン、または exec の権限を持つ作業役で Bash を実行する。条件を満たす自動ターンでも、新たな利用者メッセージなしで呼び出せる。プッシュ、外部への書き込み、履歴を失う Git 操作、管理者権限、認証情報を扱うコマンドは引き続き利用者の承認を待つ。標準入力は閉じる。長い標準出力と標準エラーには先頭・末尾と、ワークスペース相対の保存先を付ける。コマンドはサーバーと同じ OS ユーザーの権限で動く。"
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {"type": "string", "maxLength": MAX_COMMAND_BYTES},
                "description": {
                    "type": "string",
                    "description": "Optional description for the approval card, displayed up to 480 UTF-8 bytes and three lines. In the user's language, use one or two sentences to explain what the command does, whether it writes, and whether it sends data externally."
                },
                "cwd": {"type": "string", "description": harness_text!(
                    "Working directory. Accepts absolute paths and paths relative to the workspace or worker checkout, which is also the default.",
                    "受付ではワークスペースからの相対パスを指定する。作業役ではチェックアウトからの相対パスで、既定はそのルート。ルートは . で指定できる。"
                )},
                "timeout_ms": {"type": "integer", "default": DEFAULT_TIMEOUT_MS, "minimum": 1, "maximum": MAX_TIMEOUT_MS}
            },
            "required": ["command"],
            "additionalProperties": false
        }
    })
}

type Lease = (FullApprovalMode, watch::Receiver<()>);

pub(super) fn lease(app: &Workspace, session: &str, _front_desk: bool) -> Result<Option<Lease>> {
    ensure!(!crate::canary(), "{FULL_REQUIRED}");
    ensure!(trusted_session(app, session), "{TRUST_REQUIRED}");
    let mode = app.chat_settings(session).permission_mode;
    ensure!(mode.host_access(), "{FULL_REQUIRED}");
    if app.hub.read_threads(|store| !store.contains(session) || store.uses_legacy_permission_lease(session)) {
        return app.hub.full_approval_lease();
    }
    Ok(None)
}

pub(crate) fn trusted_session(app: &Workspace, session: &str) -> bool {
    app.issue_threads.automatic_policy(session).is_none() && !app.hub.external_approval_input(session)
}

pub(super) fn worker_allow_all(app: &Workspace, session: &str, job: &str) -> bool {
    let trusted = app.delegates.worker_approval_trusted(session, job);
    app.worker_permission(session, !trusted).host_access()
}

pub(super) fn worker_host_access(app: &Workspace, session: &str, job: &str) -> Option<Worker> {
    if !worker_allow_all(app, session, job) {
        return None;
    }
    app.delegates.exec_scope(job).ok()
}

pub(crate) struct Turn {
    pub(crate) cancel: Arc<Cancellation>,
    pub(crate) id: String,
}

impl Default for Turn {
    fn default() -> Self {
        Self {
            cancel: Arc::default(),
            id: crate::mail::session_key(),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Clone)]
pub(crate) struct Worker {
    pub(crate) cwd: PathBuf,
    pub(crate) scratch: PathBuf,
    pub(crate) backend: fuzukue_proto::AgentBackend,
    pub(crate) cancel: Arc<Cancellation>,
    pub(crate) job_cancel: Arc<Cancellation>,
    pub(crate) attempt_cancel: Arc<Cancellation>,
    pub(crate) processes: Weak<crate::job_process::Attempt>,
    pub(crate) turn: String,
}

#[derive(Default)]
struct Processes {
    stopping: bool,
    jobs: Vec<Weak<crate::job_process::Job>>,
}

static PROCESSES: std::sync::LazyLock<Mutex<Processes>> = std::sync::LazyLock::new(Mutex::default);

pub(crate) fn shutdown() {
    let mut processes = PROCESSES.lock().unwrap();
    processes.stopping = true;
    for job in processes.jobs.drain(..).filter_map(|job| job.upgrade()) {
        let _ = job.stop();
    }
}

struct Group(Arc<crate::job_process::Job>);

impl Group {
    fn spawn(
        mut command: Command,
        attempt: Option<&crate::job_process::Attempt>,
    ) -> Result<(crate::job_process::JobChild, Self)> {
        let mut processes = PROCESSES.lock().unwrap();
        ensure!(!processes.stopping, "The server is stopping");
        let (child, job) = crate::job_process::Job::spawn_tracked(&mut command, "exec", attempt)
            .context("Could not start Bash")?;
        processes.jobs.retain(|job| job.strong_count() != 0);
        processes.jobs.push(Arc::downgrade(&job));
        Ok((child, Self(job)))
    }

    fn kill(&self) {
        let _ = self.0.stop();
    }
}

fn directory(root: &Path, cwd: Option<&Path>) -> Result<(PathBuf, File)> {
    let cwd = root.join(cwd.unwrap_or_else(|| Path::new("."))).canonicalize()?;
    let dir = super::workspace_read::open_exec_directory(&cwd)?;
    ensure!(dir.metadata()?.is_dir(), "exec cwd must be a directory");
    Ok((cwd, dir))
}

fn command(args: &str, cwd: File, scratch: &Path) -> Command {
    let mut command = Command::new("/bin/bash");
    command
        .args(["--noprofile", "--norc", "-c", args])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Pass toolchain discovery and locale settings explicitly. Service tokens, shell
    // startup hooks, proxy settings, and credential sockets are absent.
    for name in [
        "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, scratch)));
    // Hold the checked directory through spawn to avoid re-resolving an exchanged pathname.
    // fchdir is async-signal-safe.
    unsafe {
        command.pre_exec(move || rustix::process::fchdir(&cwd).map_err(Into::into));
    }
    command
}

struct Stream {
    bytes: Vec<u8>,
    total: u64,
}

impl Stream {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            total: 0,
        }
    }

    async fn drain(&mut self, mut pipe: impl AsyncRead + Unpin) -> std::io::Result<()> {
        let mut buffer = [0; 8192];
        loop {
            let count = pipe.read(&mut buffer).await?;
            if count == 0 {
                return Ok(());
            }
            self.total = self.total.saturating_add(count as u64);
            let keep = count.min(MAX_STREAM_BYTES - self.bytes.len());
            self.bytes.extend_from_slice(&buffer[..keep]);
            if keep < count {
                return Err(ErrorKind::FileTooLarge.into());
            }
        }
    }

    fn report(self, project: &Path, owner: &result_spill::Owner) -> Value {
        let text = String::from_utf8_lossy(&self.bytes);
        let replaced_invalid_utf8 = matches!(text, std::borrow::Cow::Owned(_));
        let binary = replaced_invalid_utf8 || self.bytes.contains(&0);
        let truncated =
            binary || self.total > INLINE_STREAM_BYTES as u64 || text.len() > INLINE_STREAM_BYTES;
        let mut report = json!({
            "bytes": self.total, "retained_bytes": self.bytes.len(), "truncated": truncated,
            "storage_truncated": self.total > self.bytes.len() as u64, "invalid_utf8_replaced": replaced_invalid_utf8
        });
        if truncated {
            let mut encoded = String::new();
            let bytes = if binary {
                // Wrap on complete base64 quanta so fs_read can paginate binary results.
                for chunk in self.bytes.chunks(57) {
                    STANDARD.encode_string(chunk, &mut encoded);
                    encoded.push('\n');
                }
                encoded.as_bytes()
            } else {
                text.as_bytes()
            };
            match result_spill::save(project, owner, "txt", bytes) {
                Ok(path) => {
                    report["path"] = json!(path);
                    report["encoding"] = json!(if binary { "base64" } else { "utf-8" });
                    report["hint"] = json!(if binary {
                        "Read this workspace-relative path with fs_read and decode its base64 text."
                    } else {
                        "Read this workspace-relative path with fs_read or fs_search. Use jq when it contains JSON or JSON Lines."
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "could not store exec output");
                    report["spill_error"] =
                        json!("Output storage was unavailable; only a preview is returned.");
                }
            }
            report["head"] = json!(result_spill::head(&text, INLINE_STREAM_BYTES / 2));
            report["tail"] = json!(
                &text
                    [text.ceil_char_boundary(text.len().saturating_sub(INLINE_STREAM_BYTES / 2))..]
            );
        } else {
            report["text"] = json!(text);
        }
        report
    }
}

struct Output {
    status: &'static str,
    exit: Option<ExitStatus>,
    stdout: Stream,
    stderr: Stream,
}

async fn execute(
    cmd: Command,
    timeout: Duration,
    cancelled: impl Future<Output = ()>,
    lease: Option<Lease>,
    attempt: Option<&Weak<crate::job_process::Attempt>>,
) -> Result<Output> {
    let approval_ended = crate::full_approval::wait_for_end(lease);
    tokio::pin!(cancelled, approval_ended);
    tokio::select! {
        biased;
        _ = &mut cancelled => return Err(crate::cancellation::Cancelled.into()),
        _ = &mut approval_ended => bail!("{FULL_REQUIRED}"),
        _ = ready(()) => {}
    }
    let (mut child, group) = {
        let attempt = attempt.map(|attempt| attempt.upgrade().ok_or(crate::cancellation::Cancelled)).transpose()?;
        Group::spawn(cmd, attempt.as_deref())?
    };
    let stdout = child.stdout.take().context("Missing Bash stdout")?;
    let stderr = child.stderr.take().context("Missing Bash stderr")?;
    let mut out = Stream::new();
    let mut err = Stream::new();
    let (status, mut completed) = {
        let streams = async { tokio::try_join!(out.drain(stdout), err.drain(stderr)) };
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(streams, deadline);
        let mut completed = None;
        let mut drained = false;
        let status = {
            let wait = child.wait();
            tokio::pin!(wait);
            loop {
                if completed.is_some() && drained {
                    break "exited";
                }
                tokio::select! {
                    biased;
                    _ = &mut cancelled => break "cancelled",
                    _ = &mut approval_ended => break "approval_ended",
                    _ = &mut deadline => break "timed_out",
                    exit = &mut wait, if completed.is_none() => {
                        completed = Some(exit?);
                    }
                    result = &mut streams, if !drained => {
                        drained = true;
                        if let Err(error) = result {
                            if error.kind() == ErrorKind::FileTooLarge {
                                break "output_limit";
                            }
                            return Err(error.into());
                        }
                    }
                }
            }
        };
        if status != "exited" {
            group.kill();
            if !drained {
                // A descendant that started a separate session may still hold a pipe.
                let _ = tokio::time::timeout(Duration::from_millis(250), &mut streams).await;
            }
        }
        (status, completed)
    };
    if completed.is_none() {
        completed = Some(child.wait().await?);
    }
    Ok(Output {
        status,
        exit: completed,
        stdout: out,
        stderr: err,
    })
}

pub(super) struct Caller {
    pub(super) owner: ApprovalOwner,
    pub(super) turn: String,
    pub(super) cancel: Arc<Cancellation>,
    pub(super) worker: Option<Worker>,
}

impl Caller {
    async fn cancelled(&self) {
        let worker_cancelled = async {
            let Some(worker) = &self.worker else {
                return pending().await;
            };
            tokio::select! {
                _ = worker.job_cancel.cancelled() => {}
                _ = worker.attempt_cancel.cancelled() => {}
            }
        };
        tokio::select! {
            _ = self.cancel.cancelled() => {}
            _ = worker_cancelled => {}
        }
    }
}

pub(super) async fn call(
    app: &Arc<Workspace>,
    folder: &crate::work_destination::FolderContext,
    session: &str,
    request: &Value,
    args: &Value,
    caller: Caller,
    lease: Option<Lease>,
) -> Result<Value> {
    let args: Args = parse_args(args)?;
    ensure!(
        !args.command.trim().is_empty()
            && args.command.len() <= MAX_COMMAND_BYTES
            && !args.command.contains('\0'),
        "exec command must contain 1–16384 bytes of Bash source and no NUL"
    );
    let timeout = args.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    ensure!(
        (1..=MAX_TIMEOUT_MS).contains(&timeout),
        "exec timeout_ms must be between 1 and {MAX_TIMEOUT_MS}"
    );
    let _work = app.admit_work("Shell command")?;
    caller.cancel.check()?;
    let project = folder.root.canonicalize()?;
    let root = caller
        .worker
        .as_ref()
        .map_or(project.as_path(), |worker| worker.cwd.as_path());
    let (absolute_cwd, cwd) = directory(root, args.cwd.as_deref())?;
    let scratch;
    let scratch_path = match &caller.worker {
        Some(worker) => worker.scratch.as_path(),
        None => {
            std::fs::create_dir_all(&app.state_dir)?;
            scratch = tempfile::Builder::new()
                .prefix("exec-")
                .tempdir_in(&app.state_dir)?;
            scratch.path()
        }
    };
    let scope = json!({"cwd": absolute_cwd, "timeout_ms": timeout});
    let identity = json!({
        "turn": caller.turn, "request": request,
        "fingerprint": crate::full_approval::fingerprint(&json!([args.command, &scope]))
    });
    let mut registration = crate::full_approval::registration(
        caller.owner.clone(),
        NAME,
        ApprovalRisk::High,
        identity,
        scope,
    );
    registration.thread_auto = caller.worker.is_none();
    ensure!(lease.as_ref().is_none_or(|(_, changes)| !changes.has_changed().unwrap_or(true)), "{FULL_REQUIRED}");
    if let Some(reason) = app.hub.guarded_for_mode(NAME, &json!({"command": args.command, "cwd": absolute_cwd}), true) {
        let mut summary = format!("exec ({}): {}", reason.describe(), args.command);
        if reason.may_push() {
            summary.push_str(&crate::privacy_findings::push_note(&folder.root, &app.state_dir).await);
        }
        caller.cancel.check()?;
        ensure!(trusted_session(app, session), "{TRUST_REQUIRED}");
        let snapshot = Snapshot::new(args.command, absolute_cwd, &cwd, timeout, &caller.owner)?;
        return snapshot.defer(app, session, summary, args.description).await;
    }
    ensure!(crate::full_approval::authorize(&app.hub, registration)?, "{FULL_REQUIRED}");
    let start = Instant::now();
    let output = execute(
        command(&args.command, cwd, scratch_path),
        Duration::from_millis(timeout),
        caller.cancelled(),
        lease,
        caller.worker.as_ref().map(|worker| &worker.processes),
    )
    .await?;
    report(output, &project, session, start.elapsed()).await
}

async fn report(output: Output, project: &Path, session: &str, duration: Duration) -> Result<Value> {
    let owner = result_spill::Owner::thread(session);
    let project = project.to_owned();
    let duration_ms = duration.as_millis() as u64;
    tokio::task::spawn_blocking(move || {
        let status = match (output.status, output.exit) {
            ("exited", Some(exit)) if exit.signal().is_some() => "signalled",
            (status, _) => status,
        };
        Ok(json!({
            "status": status,
            "exit_code": output.exit.and_then(|exit| exit.code()),
            "signal": output.exit.and_then(|exit| exit.signal()),
            "duration_ms": duration_ms,
            "stdout": output.stdout.report(&project, &owner),
            "stderr": output.stderr.report(&project, &owner),
        }))
    })
    .await?
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    command: String,
    cwd: PathBuf,
    device: u64,
    inode: u64,
    timeout_ms: u64,
    requester: ApprovalOwner,
}

impl Snapshot {
    fn new(command: String, cwd: PathBuf, directory: &File, timeout_ms: u64, requester: &ApprovalOwner) -> Result<Self> {
        let metadata = directory.metadata()?;
        Ok(Self { command, cwd, device: metadata.dev(), inode: metadata.ino(), timeout_ms, requester: requester.clone() })
    }

    fn action(&self) -> crate::hub::approval_store::Action {
        let scope = json!({"cwd": self.cwd, "timeout_ms": self.timeout_ms, "requester": self.requester});
        crate::hub::approval_store::Action {
            tool: NAME.into(),
            args: json!({"fingerprint": crate::full_approval::fingerprint(&json!(self.command))}),
            scope,
        }
    }

    async fn defer(
        self, app: &Arc<Workspace>, session: &str, reason: String, description: Option<String>,
    ) -> Result<Value> {
        use crate::deferred_approvals::{Registered, Request, owner, register};
        let action = self.action();
        let mut registration = crate::full_approval::registration(
            owner(session), NAME, ApprovalRisk::High, action.args, action.scope,
        );
        crate::full_approval::require_person(&mut registration);
        registration.reason = reason;
        registration.display_args = json!({"command": self.command});
        if let Some(description) = description.as_deref().and_then(fuzukue_proto::approval_requester_description) {
            registration.display_args["requester_description"] = json!(description);
        }
        registration.expires_at = fuzukue_proto::APPROVAL_NO_EXPIRY;
        let request = Request {
            registration, payload: serde_json::to_value(&self)?, reviewed: &["device", "inode"],
        };
        let (id, status) = match register(app, session, request).await? {
            Registered::Pending { id, .. } => (id, "pending"),
            Registered::Decided { id, .. } => (id, "decided"),
        };
        Ok(json!({"status": status, "approval_id": id,
            "message": "Continue independent work. The approval result will arrive in this thread."}))
    }
}

pub(crate) fn snapshot_action(payload: &Value) -> Result<crate::hub::approval_store::Action> {
    Ok(serde_json::from_value::<Snapshot>(payload.clone())?.action())
}

pub(crate) async fn execute_snapshot(
    app: &Workspace, mutation: &crate::mutations::Mutation<'_>, payload: &Value,
    claim: impl FnOnce() -> Result<()>,
) -> Result<crate::deferred_approvals::Execution> {
    use crate::deferred_approvals::Execution;

    let snapshot: Snapshot = serde_json::from_value(payload.clone())?;
    ensure!(snapshot.requester.thread == mutation.session(), "The command belongs to another thread");
    let cwd = super::workspace_read::open_exec_directory(&snapshot.cwd)?;
    let metadata = cwd.metadata()?;
    ensure!(metadata.is_dir() && metadata.dev() == snapshot.device && metadata.ino() == snapshot.inode,
        "The command's working directory has changed");
    let scratch = tempfile::Builder::new().prefix("exec-").tempdir_in(&app.state_dir)?;
    let start = Instant::now();
    let run = mutation.run_from_write(async {
        claim()?;
        mutation.begin_write();
        execute(command(&snapshot.command, cwd, scratch.path()),
            Duration::from_millis(snapshot.timeout_ms), pending(), None, None).await
    }).await;
    match run {
        Ok(output) => Ok(Execution::Completed(report(output, &app.front.default_folder().root, mutation.session(), start.elapsed()).await?)),
        Err(error) if mutation.wrote() => Ok(Execution::NeedsReview(json!({"message": format!("{error:#}")}))),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exec_timeout_and_cancellation_kill_the_process_group() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for (name, cancelled) in [("timeout", false), ("cancel", true), ("exited", false)] {
            let cancel = Cancellation::default();
            let code = if name == "exited" {
                format!("(sleep 1; printf leaked > {name}) & printf ready")
            } else {
                format!("(sleep 1; printf leaked > {name}) & printf ready; wait")
            };
            let cmd = command(&code, File::open(temp.path())?, temp.path());
            let delay = if cancelled {
                Duration::from_secs(5)
            } else {
                Duration::from_millis(200)
            };
            let run = execute(cmd, delay, cancel.cancelled(), None, None);
            let stop = async {
                if cancelled {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    cancel.cancel();
                }
            };
            let (result, ()) = tokio::join!(run, stop);
            let output = result?;
            assert_eq!(
                output.status,
                match name {
                    "timeout" => "timed_out",
                    "cancel" => "cancelled",
                    _ => "exited",
                }
            );
            assert_eq!(output.stdout.bytes, b"ready");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(std::fs::read_dir(temp.path())?.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn exec_spills_output_and_retains_the_exit_code() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = temp.path().canonicalize()?;
        let code = "if read -r line; then exit 99; fi; printf 'start%02000dend' 1; printf diagnostic >&2; exit 17";
        let result = execute(
            command(code, File::open(&project)?, &project),
            Duration::from_secs(5),
            pending(),
            None,
            None,
        )
        .await?;
        assert_eq!(result.exit.and_then(|exit| exit.code()), Some(17));
        let owner = result_spill::Owner::thread("owner");
        let stdout = result.stdout.report(&project, &owner);
        assert_eq!(stdout["truncated"], true);
        assert_eq!(stdout["storage_truncated"], false);
        assert!(stdout["head"].as_str().unwrap().starts_with("start"));
        assert!(stdout["tail"].as_str().unwrap().ends_with("1end"));
        let saved = std::fs::read(project.join(stdout["path"].as_str().unwrap()))?;
        assert_eq!(saved.len(), 2008);
        assert_eq!(result.stderr.report(&project, &owner)["text"], "diagnostic");
        Ok(())
    }

    #[tokio::test]
    async fn exec_stops_at_the_capture_limit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let result = execute(
            command("yes", File::open(temp.path())?, temp.path()),
            Duration::from_secs(5),
            pending(),
            None,
            None,
        )
        .await?;
        assert_eq!(result.status, "output_limit");
        assert_eq!(result.stdout.bytes.len(), MAX_STREAM_BYTES);
        assert!(result.stdout.total > MAX_STREAM_BYTES as u64);
        Ok(())
    }

    #[test]
    fn exec_spill_preserves_binary_output() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = temp.path().canonicalize()?;
        let owner = result_spill::Owner::thread("owner");
        let bytes = [b'a', 0, 0xff].repeat(20);
        let result = Stream {
            total: bytes.len() as u64,
            bytes: bytes.clone(),
        }
        .report(&project, &owner);
        assert_eq!(result["encoding"], "base64");
        let saved = std::fs::read_to_string(project.join(result["path"].as_str().unwrap()))?;
        assert_eq!(saved.lines().count(), 2);
        assert_eq!(STANDARD.decode(saved.lines().collect::<String>())?, bytes);
        Ok(())
    }
}
