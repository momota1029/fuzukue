use sha2::{Digest, Sha256};
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use toryo_core::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "lifecycle/codex_jobs.rs"]
mod codex_jobs;
#[cfg(unix)]
#[path = "lifecycle/claude_jobs.rs"]
mod claude_jobs;
mod common;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "lifecycle/local_calls.rs"]
mod local_calls;
use common::{assert_log_references, job_dir};

const WAIT: Duration = Duration::from_secs(10);

fn git(root: &Path, args: &[&str]) {
    let output = process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repo(root: &Path) {
    fs::create_dir(root).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Toryo Test"]);
    git(root, &["config", "user.email", "test@example.test"]);
    fs::write(root.join("source.txt"), "original").unwrap();
    git(root, &["add", "source.txt"]);
    git(root, &["commit", "-qm", "initial"]);
}

fn owner() -> ActorId {
    "owner".into()
}

fn command(mode: Mode, placement: Placement) -> Command {
    Command {
        argv: vec!["controlled".into()],
        cwd: PathBuf::new(),
        mode,
        placement,
        timeout: 20_000,
    }
}

struct Started {
    job: JobId,
    interruption: Option<String>,
    input: String,
    version: SnapshotId,
    skills: SkillSnapshot,
    mcp: McpSnapshot,
    stop: StopToken,
    finish: mpsc::Sender<RunOutcome>,
}

struct Controlled(mpsc::Sender<Started>);

impl Runner for Controlled {
    fn name(&self) -> &'static str {
        "test-runner"
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            filesystem_isolation: true,
            read_only_enforcement: true,
            credential_isolation: true,
            network_isolation: true,
            process_tree_isolation: true,
            ..IsolationCapabilities::default()
        }
    }

    fn controls_with_network(&self, _: Mode) -> Option<Vec<ControlReport>> {
        Some(vec![])
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        let input = fs::read_to_string(context.working_tree.join("source.txt")).unwrap();
        fs::write(context.stdout, &input).unwrap();
        fs::write(context.stderr, b"runner stderr").unwrap();
        if context.command.mode == Mode::Writable {
            fs::write(context.working_tree.join("saved.txt"), &context.job.0).unwrap();
        }
        let (finish, result) = mpsc::channel();
        self.0
            .send(Started {
                job: context.job.clone(),
                interruption: context.interruption.map(|(note, _)| note.to_owned()),
                input,
                version: context.input.id.clone(),
                skills: context.skills.clone(),
                mcp: context.mcp.clone(),
                stop: context.stop.clone(),
                finish,
            })
            .unwrap();
        result
            .recv()
            .unwrap_or(RunOutcome::Unknown { started: true })
    }
}

fn core(path: &Path) -> (ToryoCore, mpsc::Receiver<Started>) {
    with_backend(path, Arc::new(CopyBackend), Retention::default())
}

fn with_backend(
    path: &Path,
    backend: Arc<dyn WorkspaceBackend>,
    retention: Retention,
) -> (ToryoCore, mpsc::Receiver<Started>) {
    // Reopening a store races with background tasks and with child processes
    // that were forked by concurrent tests while the old core's lock fd was
    // open. Wait for the lock instead of failing the reopen.
    if path.join("core.lock").exists() {
        wait_for_store_release(path).unlock().unwrap();
    }
    let (send, receive) = mpsc::channel();
    let core =
        ToryoCore::with_components(path, backend, Arc::new(Controlled(send)), retention).unwrap();
    (core, receive)
}

fn register(core: &ToryoCore, path: &Path, request: &str, slots: u32) -> WorkspaceId {
    core.register_workspace(
        &owner(),
        &request.into(),
        path,
        RunSettings {
            slots: NonZeroU32::new(slots).unwrap(),
            ..RunSettings::default()
        },
    )
    .unwrap()
    .accepted
    .id
}

fn open(core: &ToryoCore, workspace: &WorkspaceId, request: &str) {
    let request = request.into();
    core.open_workspace(&owner(), &request, workspace).unwrap();
    assert_eq!(
        core.get_request(&owner(), &request).unwrap().state,
        RequestState::Completed
    );
    assert_eq!(
        core.get_workspace(&owner(), workspace).unwrap().state,
        WorkspaceState::Open
    );
}

fn submit(
    core: &ToryoCore,
    workspace: &WorkspaceId,
    version: &Version,
    request: &str,
    mode: Mode,
    placement: Placement,
) -> JobId {
    let receipt = core
        .submit_command(
            &owner(),
            &request.into(),
            workspace,
            &version.id,
            command(mode, placement),
        )
        .unwrap();
    assert_eq!(receipt.accepted.state, JobState::Queued);
    receipt.accepted.id
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "condition did not become true");
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
async fn wait_for_core_release(management: &Path) {
    // The dispatcher and connection tasks can still hold the core after shutdown.
    // Keep the runtime free to finish dropping them before reopening the store.
    let store = management.to_owned();
    tokio::task::spawn_blocking(move || wait_for_store_release(&store).unlock())
        .await
        .unwrap()
        .unwrap();
}

fn wait_for_store_release(management: &Path) -> fs::File {
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(management.join("core.lock"))
        .unwrap();
    until(|| match lock.try_lock() {
        Ok(()) => Some(()),
        Err(fs::TryLockError::WouldBlock) => None,
        Err(error) => panic!("could not lock the store at {}: {error}", management.display()),
    });
    lock
}

fn result(core: &ToryoCore, job: &JobId) -> JobResult {
    until(|| match core.get_job_result(&owner(), job) {
        Ok(result) => Some(result),
        Err(Error::Pending) => None,
        Err(error) => panic!("{error}"),
    })
}

#[test]
fn observe_commit_pins_an_older_tree_with_a_dirty_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let head = process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(head.status.success());
    let selected = CommitId(String::from_utf8(head.stdout).unwrap().trim().to_owned());
    fs::write(root.join("source.txt"), "new main").unwrap();
    git(&root, &["commit", "-qam", "advance"]);
    git(&root, &["replace", &selected.0, "HEAD"]);
    fs::write(root.join("source.txt"), "uncommitted edits").unwrap();

    let (core, received) = core(&dir.path().join("management"));
    let workspace = core.open_directory(&owner(), &root, false, None).unwrap();
    let snapshot = core.observe_commit(&owner(), &workspace.id, &selected).unwrap();
    assert_eq!(snapshot.base_commit, Some(selected));
    let job = submit(&core, &workspace.id, &snapshot, "build-older-tree", Mode::Writable, Placement::Auto);
    let started = received.recv_timeout(WAIT).unwrap();
    assert_eq!(started.input, "original");
    started.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &job).end, JobEnd::Exit(0));
    assert_eq!(fs::read_to_string(root.join("source.txt")).unwrap(), "uncommitted edits");
}

#[test]
fn directory_owner_can_review_resume_and_revoke_a_pinned_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("new repository");
    repo(&root);
    let (core, _received) = core(&dir.path().join("management"));
    let open = || core.open_directory(&owner(), &root, true, None);
    let Err(Error::WorkspaceApprovalRequired(id)) = open() else {
        panic!("expected a reviewable network opt-in");
    };
    assert_eq!(open(), Err(Error::WorkspaceApprovalRequired(id.clone())));
    assert_eq!(core.get_workspace(&owner(), &id).unwrap().state, WorkspaceState::Closed);
    let review = core.workspace_execution(&owner(), &id, Mode::Writable).unwrap();
    assert!(review.approval_required && !review.approved);
    assert!(review.policy.unavailable.is_none());
    assert_eq!(core.approve_weak_isolation(&"other".into(), &"approve".into(), &id, &review.policy),
        Err(Error::Forbidden));
    let mut stale = review.policy.clone();
    stale.revision += 1;
    assert_eq!(core.approve_weak_isolation(&owner(), &"stale".into(), &id, &stale),
        Err(Error::SandboxUnavailable));
    core.approve_weak_isolation(&owner(), &"approve".into(), &id, &review.policy).unwrap();
    let opened = open().unwrap();
    assert_eq!(opened.id, id);
    assert_eq!(opened.state, WorkspaceState::Open);
    assert!(!core.workspace_execution(&owner(), &id, Mode::ReadOnly).unwrap().approved);
    assert_eq!(core.revoke_execution_approvals(&owner(), &id), Err(Error::WorkspaceBusy));
    core.close_workspace(&owner(), &"close".into(), &id).unwrap();
    core.revoke_execution_approvals(&owner(), &id).unwrap();
    core.approve_weak_isolation(&owner(), &"approve".into(), &id, &review.policy).unwrap();
    assert_eq!(open(), Err(Error::WorkspaceApprovalRequired(id)));
}

#[test]
fn environment_directory_jobs_use_isolated_copies() {
    let dir = tempfile::tempdir().unwrap();
    let (core, received) = core(&dir.path().join("management"));
    for (index, name) in ["plain folder", "unregistered repository"].into_iter().enumerate() {
        let path = dir.path().join(name);
        if index == 0 {
            fs::create_dir(&path).unwrap();
            fs::write(path.join("source.txt"), "original").unwrap();
        } else {
            repo(&path);
        }
        let workspace = core.open_directory(&owner(), &path, false, None).unwrap();
        assert_eq!(workspace.root, path.canonicalize().unwrap());
        assert_eq!(workspace.id, core.open_directory(&owner(), &path, false, None).unwrap().id);
        let snapshot = core.observe_workspace(&owner(), &workspace.id).unwrap();
        let job = submit(&core, &workspace.id, &snapshot, name, Mode::Writable, Placement::Auto);
        let started = received.recv_timeout(WAIT).unwrap();
        assert_eq!(started.input, "original");
        assert_eq!(started.job, job);
        started.finish.send(RunOutcome::Exit(0)).unwrap();
        assert_eq!(result(&core, &job).end, JobEnd::Exit(0));
        assert_eq!(fs::read_to_string(path.join("source.txt")).unwrap(), "original");
        assert!(!path.join("saved.txt").exists());
    }
}

#[test]
fn dev_idle_probe_waits_for_queued_and_running_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (core, received) = core(&dir.path().join("management"));
    let ws = register(&core, &root, "register", 1);
    open(&core, &ws, "open");
    let probe = dir.path().join("toryo-server.probe");
    let clear = probe.with_extension("clear");
    let poll = |nonce: u32| {
        let value = format!("poll:{nonce:032x}");
        fs::write(&probe, &value).unwrap();
        core.report_dev_idle(&probe);
        fs::read_to_string(&clear).ok().as_ref() == Some(&value)
    };
    assert!(poll(1));
    let snapshot = core.observe_workspace(&owner(), &ws).unwrap();
    let first = submit(&core, &ws, &snapshot, "first", Mode::ReadOnly, Placement::Auto);
    let running = received.recv_timeout(WAIT).unwrap();
    let second = submit(&core, &ws, &snapshot, "second", Mode::ReadOnly, Placement::Auto);
    assert_eq!(core.get_job(&owner(), &second).unwrap().state, JobState::Queued);
    assert!(!poll(2));
    assert_eq!(fs::read_to_string(probe.with_extension("busy")).unwrap(),
        format!("poll:{:032x}\n{}", 2, first.0));
    running.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &first).end, JobEnd::Exit(0));
    let running = received.recv_timeout(WAIT).unwrap();
    assert_eq!(running.job, second);
    assert!(!poll(3));
    assert_eq!(fs::read_to_string(probe.with_extension("busy")).unwrap(),
        format!("poll:{:032x}\n{}", 3, second.0));
    running.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &second).end, JobEnd::Exit(0));
    until(|| poll(4).then_some(()));
}

#[test]
fn growing_workspace_starts_queued_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (core, received) = core(&dir.path().join("management"));
    let ws = register(&core, &root, "register", 1);
    open(&core, &ws, "open");
    let snapshot = core.observe_workspace(&owner(), &ws).unwrap();
    let first = submit(&core, &ws, &snapshot, "first", Mode::ReadOnly, Placement::Auto);
    let running = received.recv_timeout(WAIT).unwrap();
    assert_eq!(running.job, first);
    let second = submit(&core, &ws, &snapshot, "second", Mode::ReadOnly, Placement::Auto);
    assert_eq!(core.get_job(&owner(), &second).unwrap().state, JobState::Queued);

    core.set_workspace_slots(&owner(), &ws, NonZeroU32::new(2).unwrap()).unwrap();
    let started = received.recv_timeout(WAIT).unwrap();
    assert_eq!(started.job, second);
    assert_eq!(core.list_slots(&owner(), &ws).unwrap().len(), 2);
    running.finish.send(RunOutcome::Exit(0)).unwrap();
    started.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &first).end, JobEnd::Exit(0));
    assert_eq!(result(&core, &second).end, JobEnd::Exit(0));
}

#[test]
fn shrinking_workspace_retires_idle_slots_and_lets_active_jobs_finish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (core, received) = core(&dir.path().join("management"));
    let ws = register(&core, &root, "register", 3);
    open(&core, &ws, "open");
    let snapshot = core.observe_workspace(&owner(), &ws).unwrap();
    let first = submit(&core, &ws, &snapshot, "first", Mode::ReadOnly, Placement::Auto);
    let first_run = received.recv_timeout(WAIT).unwrap();
    let second = submit(&core, &ws, &snapshot, "second", Mode::ReadOnly, Placement::Auto);
    let second_run = received.recv_timeout(WAIT).unwrap();

    core.set_workspace_slots(&owner(), &ws, NonZeroU32::MIN).unwrap();
    let slots = core.list_slots(&owner(), &ws).unwrap();
    assert_eq!(slots.len(), 2);
    assert!(slots.iter().all(|slot| slot.state == SlotState::Leased));
    assert_eq!(first_run.stop.reason(), None);
    assert_eq!(second_run.stop.reason(), None);
    let third = submit(&core, &ws, &snapshot, "third", Mode::ReadOnly, Placement::Auto);

    first_run.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &first).end, JobEnd::Exit(0));
    assert_eq!(core.list_slots(&owner(), &ws).unwrap().len(), 1);
    assert_eq!(core.get_job(&owner(), &third).unwrap().state, JobState::Queued);
    second_run.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &second).end, JobEnd::Exit(0));
    let third_run = received.recv_timeout(WAIT).unwrap();
    assert_eq!(third_run.job, third);
    third_run.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&core, &third).end, JobEnd::Exit(0));
    assert_eq!(core.list_slots(&owner(), &ws).unwrap().len(), 1);
}

#[test]
fn legacy_workspace_slots_load_and_resized_slots_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let ws = {
        let (core, _) = core(&management);
        register(&core, &root, "register", 1)
    };

    // The legacy state stores the slot count and slot records without retirement metadata.
    let (old, _) = core(&management);
    assert_eq!(old.get_workspace(&owner(), &ws).unwrap().settings.slots, NonZeroU32::MIN);
    let original = old.list_slots(&owner(), &ws).unwrap();
    assert_eq!(original.len(), 1);
    let desired = NonZeroU32::new(3).unwrap();
    old.set_workspace_slots(&owner(), &ws, desired).unwrap();
    let resized = old.list_slots(&owner(), &ws).unwrap();
    assert_eq!(resized.len(), 3);
    assert_eq!(resized[0], original[0]);
    drop(old);

    // A scheduled dispatch can briefly hold the core after the resize returns.
    // Unlock explicitly because a concurrent fork can still hold a copy of the fd.
    wait_for_store_release(&management).unlock().unwrap();
    let (reopened, _) = core(&management);
    assert_eq!(reopened.get_workspace(&owner(), &ws).unwrap().settings.slots, desired);
    assert_eq!(reopened.list_slots(&owner(), &ws).unwrap(), resized);
}

#[test]
fn network_permissions_default_off_for_new_and_legacy_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (first, _) = core(&management);
    let ws = first
        .register_workspace(&owner(), &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted;
    assert!(!ws.settings.allow_network && !ws.settings.allow_local_connections);
    drop(first);

    let path = management.join("state.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let settings = state["workspaces"][&ws.id.0]["workspace"]["settings"]
        .as_object_mut()
        .unwrap();
    assert!(settings.remove("allow_network").is_some());
    assert!(settings.remove("allow_local_connections").is_some());
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

    let (reopened, _) = core(&management);
    let stored = reopened.get_workspace(&owner(), &ws.id).unwrap();
    assert_eq!(stored.settings, RunSettings::default());
    let policy = reopened
        .workspace_execution(&owner(), &ws.id, Mode::ReadOnly)
        .unwrap()
        .policy;
    drop(reopened);

    for (legacy, expected) in [
        (serde_json::json!(false), false),
        (serde_json::json!(true), true),
        (serde_json::json!("Denied"), false),
        (serde_json::json!("Full"), true),
    ] {
        state["workspaces"][&ws.id.0]["workspace"]["settings"]["network_access"] = legacy.clone();
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let (reopened, _) = core(&management);
        let settings = reopened.get_workspace(&owner(), &ws.id).unwrap().settings;
        assert_eq!(settings.allow_network, expected);
        assert!(!settings.allow_local_connections);
        assert!(
            !reopened
                .workspace_execution(&owner(), &ws.id, Mode::ReadOnly)
                .unwrap()
                .approved
        );

        let mut saved_policy = serde_json::to_value(&policy).unwrap();
        saved_policy
            .as_object_mut()
            .unwrap()
            .remove("allow_network");
        saved_policy["network_access"] = legacy;
        let restored: ExecutionPolicy = serde_json::from_value(saved_policy).unwrap();
        assert_eq!(restored.allow_network, expected);
        assert!(!restored.allow_local_connections);
    }
}

struct ReportingRunner {
    controlled: Controlled,
    reports: Vec<ControlReport>,
}

impl Runner for ReportingRunner {
    fn name(&self) -> &'static str {
        self.controlled.name()
    }

    fn isolation(&self) -> IsolationCapabilities {
        self.controlled.isolation()
    }

    fn controls(&self, _: Mode) -> Vec<ControlReport> {
        self.reports.clone()
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.controlled.run(context)
    }
}

#[test]
fn restart_rejects_queued_jobs_when_execution_policy_changes() {
    let seccomp = ControlReport {
        control: "system call filter".into(),
        status: ControlStatus::Applied,
        reason: "The filter denies restricted system calls.".into(),
    };
    let mut revised_reason = seccomp.clone();
    revised_reason.reason = "Restricted system calls are denied by the filter.".into();
    let mut renamed_control = seccomp.clone();
    renamed_control.control = "seccomp system call filter".into();

    for (case, before, after, changed) in [
        ("control added", vec![], vec![seccomp.clone()], true),
        (
            "reason only",
            vec![seccomp.clone()],
            vec![revised_reason],
            true,
        ),
        (
            "control name only",
            vec![seccomp.clone()],
            vec![renamed_control],
            true,
        ),
        ("identical", vec![seccomp.clone()], vec![seccomp], false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let management = dir.path().join("management");
        let root = dir.path().join("repo");
        repo(&root);
        let create_core = |reports| {
            let (send, receive) = mpsc::channel();
            let runner = ReportingRunner {
                controlled: Controlled(send),
                reports,
            };
            let core = ToryoCore::with_components(
                &management,
                Arc::new(CopyBackend),
                Arc::new(runner),
                Retention::default(),
            )
            .unwrap();
            (core, receive)
        };
        let (first, starts) = create_core(before);
        let workspace = register(&first, &root, "register", 1);
        open(&first, &workspace, "open");
        let version = first.observe_workspace(&owner(), &workspace).unwrap();
        let blocker = submit(
            &first,
            &workspace,
            &version,
            "blocker",
            Mode::Writable,
            Placement::Auto,
        );
        let running = starts.recv_timeout(WAIT).unwrap();
        assert_eq!(running.job, blocker, "{case}");
        let queued = submit(
            &first,
            &workspace,
            &version,
            "queued",
            Mode::Writable,
            Placement::Auto,
        );
        assert_eq!(
            first.get_job(&owner(), &queued).unwrap().state,
            JobState::Queued,
            "{case}"
        );

        let closing_core = first.clone();
        let closing_workspace = workspace.clone();
        let closer = thread::spawn(move || {
            closing_core.close_workspace(&owner(), &"close".into(), &closing_workspace)
        });
        until(|| (running.stop.reason() == Some(StopReason::Close)).then_some(()));
        running
            .finish
            .send(RunOutcome::Stopped { started: true })
            .unwrap();
        closer.join().unwrap().unwrap();
        assert_eq!(result(&first, &blocker).end, JobEnd::Interrupted, "{case}");
        assert!(starts.try_recv().is_err(), "{case}");
        drop(first);

        fs::write(root.join("source.txt"), "changed after acceptance").unwrap();
        let (restarted, starts) = create_core(after);
        let slots = restarted.list_slots(&owner(), &workspace).unwrap();
        assert_eq!(
            restarted.get_workspace(&owner(), &workspace).unwrap().state,
            WorkspaceState::Closed,
            "{case}"
        );
        assert_eq!(
            restarted.get_job(&owner(), &queued).unwrap().state,
            JobState::Queued,
            "{case}"
        );
        assert_eq!(
            restarted.get_job_result(&owner(), &queued),
            Err(Error::Pending),
            "{case}"
        );
        assert!(starts.try_recv().is_err(), "{case}");
        open(&restarted, &workspace, "reopen");

        if changed {
            let completed = result(&restarted, &queued);
            let job = restarted.get_job(&owner(), &queued).unwrap();
            assert_eq!(job.state, JobState::Failed, "{case}");
            assert!(job.slot.is_none(), "{case}");
            assert_eq!(
                restarted.list_slots(&owner(), &workspace).unwrap(),
                slots,
                "{case}"
            );
            assert_eq!(completed.end, JobEnd::ConditionsChanged, "{case}");
            assert_eq!(completed.output, SavedOutput::None, "{case}");
            assert!(completed.artifacts.is_empty(), "{case}");
            assert!(completed.execution.is_none(), "{case}");
        } else {
            let resumed = starts.recv_timeout(WAIT).unwrap();
            assert_eq!(resumed.job, queued, "{case}");
            assert_eq!(resumed.version, version.id, "{case}");
            assert_eq!(resumed.input, "original", "{case}");
            resumed.finish.send(RunOutcome::Exit(0)).unwrap();
            assert_eq!(result(&restarted, &queued).end, JobEnd::Exit(0), "{case}");
            assert_eq!(
                restarted.get_job(&owner(), &queued).unwrap().state,
                JobState::Succeeded,
                "{case}"
            );
        }
        assert!(
            matches!(starts.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "{case}"
        );
    }
}

#[test]
fn registration_replay_authorization_and_deletion_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let register_request = "register".into();
    let (first, _) = core(&management);
    let ws = first
        .register_workspace(&owner(), &register_request, &root, RunSettings::default())
        .unwrap();
    assert_eq!(ws.accepted.state, WorkspaceState::Closed);
    assert_eq!(
        ToryoCore::open(&management).err(),
        Some(Error::AlreadyInUse)
    );
    drop(first);

    let (core, _) = core(&management);
    assert_eq!(
        core.register_workspace(&owner(), &register_request, &root, RunSettings::default()),
        Ok(ws.clone())
    );
    let id = &ws.accepted.id;
    let other = "other".into();
    assert_eq!(core.get_workspace(&other, id), Err(Error::Forbidden));
    assert_eq!(
        core.get_request(&other, &register_request),
        Err(Error::NotFound)
    );
    let page = PageArgs {
        after: None,
        limit: NonZeroU32::MIN,
    };
    assert!(core
        .list_workspaces(&other, page.clone())
        .unwrap()
        .items
        .is_empty());
    assert_eq!(
        core.list_workspaces(&owner(), page.clone()).unwrap().items,
        vec![ws.accepted.clone()]
    );
    assert_eq!(
        core.open_workspace(&owner(), &register_request, id),
        Err(Error::RequestConflict)
    );

    assert_eq!(
        core.open_workspace(&other, &"forbidden-open".into(), id),
        Err(Error::Forbidden)
    );
    assert_eq!(
        core.register_workspace(&other, &"duplicate".into(), &root, RunSettings::default()),
        Err(Error::RootOverlap)
    );
    let other_root = dir.path().join("other");
    repo(&other_root);
    let other_receipt = core
        .register_workspace(
            &other,
            &register_request,
            &other_root,
            RunSettings::default(),
        )
        .unwrap();
    assert_ne!(other_receipt.accepted.id, *id);
    assert_eq!(
        core.get_request(&owner(), &register_request)
            .unwrap()
            .receipt
            .accepted,
        Accepted::Register(ws.accepted.clone())
    );

    let nested = root.join("nested");
    repo(&nested);
    assert_eq!(
        core.register_workspace(&other, &"nested".into(), &nested, RunSettings::default()),
        Err(Error::RootOverlap)
    );
    let linked = dir.path().join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );
    assert_eq!(
        core.register_workspace(&owner(), &"linked".into(), &linked, RunSettings::default()),
        Err(Error::RepositoryAlreadyRegistered)
    );
    #[cfg(unix)]
    {
        let link = dir.path().join("symlink");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(
            core.register_workspace(&owner(), &"symlink".into(), &link, RunSettings::default()),
            Err(Error::InvalidRoot)
        );
    }
    assert_eq!(
        core.register_workspace(
            &owner(),
            &"invalid".into(),
            dir.path(),
            RunSettings::default()
        ),
        Err(Error::InvalidRoot)
    );
    assert_eq!(
        core.delete_workspace(
            &owner(),
            &"delete".into(),
            id,
            DeleteConfirmation {
                confirm_unregister: false
            }
        ),
        Err(Error::InvalidInput)
    );
    fs::write(root.join("source.txt"), "user edit").unwrap();
    let confirmation = DeleteConfirmation {
        confirm_unregister: true,
    };
    let deleted = core
        .delete_workspace(&owner(), &"delete".into(), id, confirmation)
        .unwrap();
    assert_eq!(
        core.delete_workspace(&owner(), &"delete".into(), id, confirmation),
        Ok(deleted)
    );
    assert_eq!(core.get_workspace(&owner(), id), Err(Error::NotFound));
    assert!(core
        .list_workspaces(&owner(), page)
        .unwrap()
        .items
        .is_empty());
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "user edit"
    );
}

#[test]
fn shutdown_stops_active_jobs_and_preserves_acceptance_for_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (service, starts) = core(&management);
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let snapshot = service.observe_workspace(&owner(), &ws).unwrap().id;
    let cmd = command(Mode::ReadOnly, Placement::Auto);
    let running = service
        .submit_command(&owner(), &"running".into(), &ws, &snapshot, cmd.clone())
        .unwrap();
    let started = starts.recv_timeout(WAIT).unwrap();
    assert_eq!(started.job, running.accepted.id);
    let queued = service
        .submit_command(&owner(), &"queued".into(), &ws, &snapshot, cmd.clone())
        .unwrap();

    let shutting_down = service.clone();
    let shutdown = thread::spawn(move || shutting_down.shutdown());
    until(|| (started.stop.reason() == Some(StopReason::Close)).then_some(()));
    assert_eq!(
        service.submit_command(&owner(), &"late".into(), &ws, &snapshot, cmd.clone()),
        Err(Error::Unavailable)
    );
    started
        .finish
        .send(RunOutcome::Stopped { started: true })
        .unwrap();
    shutdown.join().unwrap().unwrap();
    assert_eq!(result(&service, &started.job).end, JobEnd::Interrupted);
    assert_eq!(
        service
            .get_job(&owner(), &queued.accepted.id)
            .unwrap()
            .state,
        JobState::Queued
    );
    assert!(starts.try_recv().is_err());
    drop(service);

    let (send, starts) = mpsc::channel();
    let runner = Arc::new(Controlled(send));
    let restarted = until(|| {
        match ToryoCore::with_components(
            &management,
            Arc::new(CopyBackend),
            runner.clone(),
            Retention::default(),
        ) {
            Err(Error::AlreadyInUse) => None,
            result => Some(result.unwrap()),
        }
    });
    assert_eq!(
        restarted
            .submit_command(&owner(), &"queued".into(), &ws, &snapshot, cmd)
            .unwrap(),
        queued
    );
    assert_eq!(result(&restarted, &started.job).end, JobEnd::Interrupted);
    assert!(starts.try_recv().is_err());
    open(&restarted, &ws, "reopen");
    let resumed = starts.recv_timeout(WAIT).unwrap();
    assert_eq!(resumed.job, queued.accepted.id);
    assert_eq!(resumed.version, snapshot);
    resumed.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&restarted, &resumed.job).end, JobEnd::Exit(0));
}

#[test]
fn closes_running_work_and_resumes_only_queued_fixed_input() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (service, events) = core(&management);
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");

    let v = service.observe_workspace(&owner(), &ws).unwrap();
    let slot = service
        .list_slots(&owner(), &ws)
        .unwrap()
        .remove(0)
        .reference;
    let running = submit(
        &service,
        &ws,
        &v,
        "running",
        Mode::Writable,
        Placement::Slot(slot.clone()),
    );
    let first = events.recv_timeout(WAIT).unwrap();
    assert_eq!(first.job, running);
    assert_eq!(
        service.get_job_result(&owner(), &running),
        Err(Error::Pending)
    );
    assert_eq!(first.version, v.id);
    assert_eq!(
        service.submit_command(
            &owner(),
            &"busy".into(),
            &ws,
            &v.id,
            command(Mode::ReadOnly, Placement::Slot(slot.clone()))
        ),
        Err(Error::SlotBusy)
    );
    let queued = submit(&service, &ws, &v, "queued", Mode::Writable, Placement::Auto);
    let cancel_queued = submit(
        &service,
        &ws,
        &v,
        "cancel-queued",
        Mode::ReadOnly,
        Placement::Auto,
    );
    assert_eq!(
        service
            .cancel_job(&owner(), &"cancel-waiting".into(), &cancel_queued)
            .unwrap()
            .accepted
            .state,
        JobState::Cancelled
    );
    assert_eq!(result(&service, &cancel_queued).output, SavedOutput::None);
    let lost = submit(
        &service,
        &ws,
        &v,
        "lost-input",
        Mode::ReadOnly,
        Placement::Auto,
    );
    let later = submit(&service, &ws, &v, "later", Mode::ReadOnly, Placement::Auto);
    fs::write(root.join("source.txt"), "changed after acceptance").unwrap();
    assert_eq!(
        service.submit_command(
            &owner(),
            &"stale".into(),
            &ws,
            &v.id,
            command(Mode::ReadOnly, Placement::Auto)
        ),
        Err(Error::StaleVersion)
    );

    let closing_core = service.clone();
    let closing_ws = ws.clone();
    let closer =
        thread::spawn(move || closing_core.close_workspace(&owner(), &"close".into(), &closing_ws));
    until(|| (first.stop.reason() == Some(StopReason::Close)).then_some(()));
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Closing
    );
    assert_eq!(
        service.open_workspace(&owner(), &"reverse".into(), &ws),
        Err(Error::WorkspaceBusy)
    );
    assert_eq!(
        service
            .close_workspace(&owner(), &"also-close".into(), &ws)
            .unwrap()
            .accepted
            .state,
        WorkspaceState::Closing
    );
    assert_eq!(
        service.submit_command(
            &owner(),
            &"closing".into(),
            &ws,
            &v.id,
            command(Mode::ReadOnly, Placement::Auto)
        ),
        Err(Error::WorkspaceClosed)
    );
    first
        .finish
        .send(RunOutcome::Stopped { started: true })
        .unwrap();
    closer.join().unwrap().unwrap();
    assert_eq!(
        service
            .get_request(&owner(), &"also-close".into())
            .unwrap()
            .state,
        RequestState::Completed
    );
    assert_eq!(
        service.get_job(&owner(), &queued).unwrap().state,
        JobState::Queued
    );
    assert_eq!(result(&service, &running).end, JobEnd::Interrupted);
    #[cfg(target_os = "linux")]
    {
        assert_eq!(result(&service, &running).output, SavedOutput::None);
        assert!(job_dir(&management, &running).join("interrupted/saved.txt").is_file());
    }
    #[cfg(not(target_os = "linux"))]
    assert!(matches!(
        result(&service, &running).output,
        SavedOutput::Snapshot { complete: false, .. }
    ));
    assert_eq!(
        service.delete_workspace(
            &owner(),
            &"delete-queued".into(),
            &ws,
            DeleteConfirmation {
                confirm_unregister: true
            }
        ),
        Err(Error::RetainedData)
    );
    fs::remove_dir_all(job_dir(&management, &lost).join("input")).unwrap();
    drop(service);

    let (service, events) = until(|| {
        let (send, receive) = mpsc::channel();
        match ToryoCore::with_components(
            &management,
            Arc::new(CopyBackend),
            Arc::new(Controlled(send)),
            Retention::default(),
        ) {
            Ok(service) => Some((service, receive)),
            Err(Error::AlreadyInUse) => None,
            Err(error) => panic!("{error}"),
        }
    });
    open(&service, &ws, "reopen");
    let next = events.recv_timeout(WAIT).unwrap();
    assert_eq!(next.job, queued);
    assert_eq!(result(&service, &lost).end, JobEnd::ConditionsChanged);
    assert_eq!(
        service.get_job(&owner(), &later).unwrap().state,
        JobState::Queued
    );
    assert_eq!(next.input, "original");
    assert_eq!(next.version, v.id);
    let updated = service.observe_workspace(&owner(), &ws).unwrap();
    assert_eq!(
        service.submit_command(
            &owner(),
            &"old-slot".into(),
            &ws,
            &updated.id,
            command(Mode::ReadOnly, Placement::Slot(slot))
        ),
        Err(Error::StaleSlot)
    );
    next.finish.send(RunOutcome::Exit(0)).unwrap();
    let last = events.recv_timeout(WAIT).unwrap();
    assert_eq!(last.job, later);
    assert_eq!(last.version, v.id);
    last.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&service, &later).end, JobEnd::Exit(0));
    let output = result(&service, &queued);
    assert!(matches!(
        output.output,
        SavedOutput::Snapshot { complete: true, .. }
    ));
    let interrupted_file = if cfg!(target_os = "linux") {
        "interrupted/saved.txt"
    } else {
        "output/saved.txt"
    };
    for (job, path) in [(&running, interrupted_file), (&queued, "output/saved.txt")] {
        assert_eq!(
            fs::read(job_dir(&management, job).join(path)).unwrap(),
            job.0.as_bytes()
        );
        assert_log_references(&result(&service, job));
    }
    assert_eq!(
        service.get_job_result(&"other".into(), &queued),
        Err(Error::Forbidden)
    );
    assert!(!root.join("saved.txt").exists());
    service
        .close_workspace(&owner(), &"close-again".into(), &ws)
        .unwrap();
    let confirmation = DeleteConfirmation {
        confirm_unregister: true,
    };
    service
        .delete_workspace(&owner(), &"delete".into(), &ws, confirmation)
        .unwrap();
    assert_eq!(result(&service, &queued), output);
    assert_eq!(
        service
            .get_request(&owner(), &"queued".into())
            .unwrap()
            .receipt
            .accepted,
        Accepted::Submit(Job {
            id: queued,
            ws,
            actor: owner(),
            input: v,
            placement: Placement::Auto,
            slot: None,
            state: JobState::Queued,
        })
    );
}

#[test]
fn parallel_outputs_and_running_cancellation_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let management = dir.path().join("management");
    let (service, events) = core(&management);
    let ws = register(&service, &root, "register", 2);
    open(&service, &ws, "open");
    let v = service.observe_workspace(&owner(), &ws).unwrap();
    let first = submit(&service, &ws, &v, "one", Mode::Writable, Placement::Auto);
    let second = submit(&service, &ws, &v, "two", Mode::Writable, Placement::Auto);
    let a = events.recv_timeout(WAIT).unwrap();
    let b = events.recv_timeout(WAIT).unwrap();
    let (a, b) = if a.job == first { (a, b) } else { (b, a) };
    assert_eq!(a.job, first);
    assert_eq!(b.job, second);
    let cancel = service
        .cancel_job(&owner(), &"cancel".into(), &first)
        .unwrap();
    assert_eq!(cancel.accepted.state, JobState::Cancelling);
    assert_eq!(a.stop.reason(), Some(StopReason::Cancel));
    assert_eq!(b.stop.reason(), None);

    b.finish.send(RunOutcome::Exit(3)).unwrap();
    a.finish
        .send(RunOutcome::Stopped { started: true })
        .unwrap();
    assert_eq!(result(&service, &second).end, JobEnd::Exit(3));
    let cancelled = result(&service, &first);
    assert_eq!(cancelled.end, JobEnd::Cancelled);
    assert!(matches!(
        cancelled.output,
        SavedOutput::Snapshot {
            complete: false,
            ..
        }
    ));
    assert_eq!(
        service.cancel_job(&owner(), &"cancel".into(), &first),
        Ok(cancel)
    );
    assert_eq!(
        service
            .cancel_job(&owner(), &"cancel-finished".into(), &second)
            .unwrap()
            .accepted
            .state,
        JobState::Failed
    );
    for job in [&first, &second] {
        assert_eq!(
            fs::read(job_dir(&management, job).join("output/saved.txt")).unwrap(),
            job.0.as_bytes()
        );
        assert_log_references(&result(&service, job));
    }
}

#[test]
fn job_result_reports_launch_containment_and_termination_separately() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (service, events) = core(&dir.path().join("management"));
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let version = service.observe_workspace(&owner(), &ws).unwrap();

    let job = submit(
        &service,
        &ws,
        &version,
        "unknown",
        Mode::ReadOnly,
        Placement::Auto,
    );
    events
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(RunOutcome::Unknown { started: true })
        .unwrap();
    let recorded = result(&service, &job);
    assert_eq!(recorded.end, JobEnd::Unknown);
    let execution = recorded.execution.unwrap();
    let containment = execution
        .controls
        .iter()
        .find(|report| report.control == "process tree containment")
        .unwrap();
    assert_eq!(containment.status, ControlStatus::Applied);
    assert_eq!(
        containment.reason,
        "The command started inside the runner's process containment boundary."
    );
    assert!(execution.controls.iter().any(|report| {
        report.control == "process tree termination" && report.status == ControlStatus::Unverified
    }));
}

#[test]
fn constrained_shared_build_is_exclusive_across_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    repo(&first);
    repo(&second);
    let management = dir.path().join("management");
    fs::create_dir(&management).unwrap();
    fs::write(management.join("build-copies.toml"), "estimated_output_bytes = 9223372036854775807\n").unwrap();
    let (service, events) = core(&management);
    let a = register(&service, &first, "register-a", 2);
    let b = register(&service, &second, "register-b", 2);
    open(&service, &a, "open-a");
    open(&service, &b, "open-b");
    let av = service.observe_workspace(&owner(), &a).unwrap();
    let bv = service.observe_workspace(&owner(), &b).unwrap();
    let running = submit(
        &service,
        &a,
        &av,
        "a",
        Mode::ReadOnly,
        Placement::SharedBuild,
    );
    let pending = submit(
        &service,
        &b,
        &bv,
        "b",
        Mode::ReadOnly,
        Placement::SharedBuild,
    );
    let later = submit(
        &service,
        &a,
        &av,
        "c",
        Mode::ReadOnly,
        Placement::SharedBuild,
    );
    let automatic = submit(&service, &b, &bv, "auto", Mode::ReadOnly, Placement::Auto);
    let wait_log = job_dir(&management, &pending).join("build-wait.log");
    let message = until(|| fs::read_to_string(&wait_log).ok().filter(|text| !text.is_empty()));
    assert!(message.contains("0 output directories, execution limit: 1"), "{message}");
    assert_eq!(
        service.get_job(&owner(), &pending).unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        service.get_job(&owner(), &later).unwrap().state,
        JobState::Queued
    );
    let one = events.recv_timeout(WAIT).unwrap();
    let two = events.recv_timeout(WAIT).unwrap();
    let (shared, auto) = if one.job == running {
        (one, two)
    } else {
        (two, one)
    };
    assert_eq!(auto.job, automatic);
    auto.finish.send(RunOutcome::Exit(0)).unwrap();
    shared.finish.send(RunOutcome::Exit(0)).unwrap();
    let next = events.recv_timeout(WAIT).unwrap();
    assert_eq!(next.job, pending);
    next.finish.send(RunOutcome::TimedOut).unwrap();
    let last = events.recv_timeout(WAIT).unwrap();
    assert_eq!(last.job, later);
    last.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&service, &pending).end, JobEnd::TimedOut);
    assert_eq!(result(&service, &later).end, JobEnd::Exit(0));
}

enum RestartBackend {
    FailCleanup,
    LeaveWork,
    RemoveWork,
}

impl WorkspaceBackend for RestartBackend {
    fn separate_working_tree(&self) -> bool {
        true
    }

    fn recover(&self, workspace: &Workspace) -> Result<(), BackendError> {
        CopyBackend.recover(workspace)
    }

    fn recover_job(&self, context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        match self {
            Self::FailCleanup => Err(BackendError::RecoveryRequired),
            Self::LeaveWork => Ok(()),
            Self::RemoveWork => CopyBackend
                .discard(context.working_tree)
                .map_err(|_| BackendError::RecoveryRequired),
        }
    }

    fn materialize(&self, input: &Path, work: &Path, mode: Mode) -> std::io::Result<()> {
        CopyBackend.materialize(input, work, mode)
    }

    fn save(&self, work: &Path, output: &Path) -> std::io::Result<()> {
        CopyBackend.save(work, output)
    }

    fn discard(&self, work: &Path) -> std::io::Result<()> {
        CopyBackend.discard(work)
    }
}

struct RecoveringRunner(Controlled);

impl Runner for RecoveringRunner {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn isolation(&self) -> IsolationCapabilities {
        self.0.isolation()
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.0.run(context)
    }

    fn recover_job(&self, context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        assert_eq!(context.job.state, JobState::Unknown);
        assert_eq!(context.workspace.id, context.job.ws);
        // The fixture runs on core threads and never creates a child process.
        Ok(())
    }
}

fn recovering_core(
    path: &Path,
    backend: impl WorkspaceBackend,
) -> (ToryoCore, mpsc::Receiver<Started>) {
    // A pending dispatch can keep the previous core alive between recovery attempts.
    wait_for_store_release(path).unlock().unwrap();
    let (send, receive) = mpsc::channel();
    let core = ToryoCore::with_components(
        path,
        Arc::new(backend),
        Arc::new(RecoveringRunner(Controlled(send))),
        Retention::default(),
    )
    .unwrap();
    (core, receive)
}

#[test]
fn crash_fixture() {
    let Some(root) = std::env::var_os("TORYO_TEST_CRASH_FIXTURE") else {
        return;
    };
    let root = PathBuf::from(root);
    let use_copy = std::env::var_os("TORYO_TEST_CRASH_COPY").is_some();
    let backend: Arc<dyn WorkspaceBackend> = if use_copy {
        Arc::new(CopyBackend)
    } else {
        Arc::new(RestartBackend::RemoveWork)
    };
    let management = root.join("management");
    fs::create_dir_all(&management).unwrap();
    fs::write(management.join("build-copies.toml"), "max_parallel_builds = 1\n").unwrap();
    let (service, events) = with_backend(&management, backend, Retention::default());
    let ws = register(&service, &root.join("repo"), "register", 1);
    open(&service, &ws, "open");
    let version = service.observe_workspace(&owner(), &ws).unwrap();
    let saved = submit(
        &service,
        &ws,
        &version,
        "saved",
        Mode::Writable,
        Placement::Auto,
    );
    events
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(RunOutcome::Exit(0))
        .unwrap();
    assert_eq!(result(&service, &saved).end, JobEnd::Exit(0));
    let unknown = submit(
        &service,
        &ws,
        &version,
        "unknown",
        Mode::Writable,
        Placement::SharedBuild,
    );
    let crash = events.recv_timeout(WAIT).unwrap();
    assert_eq!(crash.job, unknown);
    submit(
        &service,
        &ws,
        &version,
        "queued",
        Mode::Writable,
        Placement::SharedBuild,
    );
    submit(
        &service,
        &ws,
        &version,
        "legacy",
        Mode::Writable,
        Placement::SharedBuild,
    );
    process::exit(61);
}

#[test]
fn restart_preserves_receipts_and_results_and_quarantines_uncertain_work() {
    let dir = tempfile::tempdir().unwrap();
    repo(&dir.path().join("repo"));
    let status = process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_fixture", "--nocapture"])
        .env("TORYO_TEST_CRASH_FIXTURE", dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(61));
    let management = dir.path().join("management");
    let (service, events) = with_backend(
        &management,
        Arc::new(RestartBackend::RemoveWork),
        Retention::default(),
    );
    let accepted = |request| {
        service
            .get_request(&owner(), &RequestId::from(request))
            .unwrap()
            .receipt
            .accepted
    };
    let job = |request| match accepted(request) {
        Accepted::Submit(job) => job,
        _ => panic!("expected job"),
    };
    let saved = job("saved");
    let unknown = job("unknown");
    let queued = job("queued");
    let legacy = job("legacy");
    let completed = result(&service, &saved.id);
    assert_eq!(completed.end, JobEnd::Exit(0));
    assert_log_references(&completed);
    assert_eq!(
        fs::read(job_dir(&dir.path().join("management"), &saved.id).join("output/saved.txt"))
            .unwrap(),
        saved.id.0.as_bytes()
    );
    assert_eq!(result(&service, &unknown.id).end, JobEnd::Unknown);
    assert_eq!(
        result(&service, &unknown.id).output,
        SavedOutput::Unavailable
    );
    assert_eq!(
        service.get_job(&owner(), &queued.id).unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        service.get_workspace(&owner(), &queued.ws).unwrap().state,
        WorkspaceState::RecoveryRequired
    );
    assert_eq!(
        service.list_slots(&owner(), &queued.ws).unwrap()[0].state,
        SlotState::Quarantined
    );
    assert_eq!(
        service.open_workspace(&owner(), &"reopen".into(), &queued.ws),
        Err(Error::RecoveryRequired)
    );
    assert_eq!(
        service
            .submit_command(
                &owner(),
                &"unknown".into(),
                &unknown.ws,
                &unknown.input.id,
                command(Mode::Writable, Placement::SharedBuild)
            )
            .unwrap()
            .accepted
            .id,
        unknown.id
    );
    assert!(events.try_recv().is_err());
    let unresolved = result(&service, &unknown.id);
    assert_eq!(unresolved.worker_reports.outcome.as_ref().unwrap().outcome, WorkerOutcomeKind::Unreported);
    let work = job_dir(&management, &unknown.id).join("work");
    let quarantined = service.list_slots(&owner(), &queued.ws).unwrap()[0].clone();
    drop(service);

    // Represent a queued pin captured before repository-local Git config was excluded.
    let lock = wait_for_store_release(&management);
    let legacy_input = job_dir(&management, &legacy.id).join("input/.gitconfig");
    fs::write(&legacy_input, "synthetic-legacy-credential").unwrap();
    let state_path = management.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["jobs"][&legacy.id.0]
        .as_object_mut()
        .unwrap()
        .remove("input_policy");
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    lock.unlock().unwrap();

    for backend in [RestartBackend::FailCleanup, RestartBackend::LeaveWork] {
        let (service, events) = recovering_core(&management, backend);
        assert_eq!(
            service.get_workspace(&owner(), &queued.ws).unwrap().state,
            WorkspaceState::RecoveryRequired
        );
        assert_eq!(
            service.list_slots(&owner(), &queued.ws).unwrap(),
            std::slice::from_ref(&quarantined)
        );
        assert!(work.is_dir());
        assert!(events.try_recv().is_err());
    }

    fs::write(
        dir.path().join("repo/source.txt"),
        "changed after acceptance",
    )
    .unwrap();
    let (service, events) = recovering_core(&management, RestartBackend::RemoveWork);
    assert_eq!(
        service.get_workspace(&owner(), &queued.ws).unwrap().state,
        WorkspaceState::Closed
    );
    let slots = service.list_slots(&owner(), &queued.ws).unwrap();
    assert_eq!(slots[0].state, SlotState::Idle);
    assert_eq!(
        slots[0].reference.generation,
        quarantined.reference.generation + 1
    );
    assert!(!work.exists());
    assert_eq!(result(&service, &saved.id), completed);
    assert_eq!(result(&service, &unknown.id), unresolved);
    assert!(events.try_recv().is_err());

    open(&service, &queued.ws, "reopen");
    let resumed = events.recv_timeout(WAIT).unwrap();
    assert_eq!(resumed.job, queued.id);
    assert_eq!(resumed.version, queued.input.id);
    assert_eq!(resumed.input, "original");
    resumed.finish.send(RunOutcome::Exit(0)).unwrap();
    let resumed = result(&service, &queued.id);
    assert_eq!(resumed.end, JobEnd::Exit(0));
    let incompatible = result(&service, &legacy.id);
    assert_eq!(incompatible.end, JobEnd::ConditionsChanged);
    assert!(incompatible.artifacts.is_empty());
    assert_eq!(incompatible.output, SavedOutput::None);
    assert_eq!(
        fs::read_to_string(&legacy_input).unwrap(),
        "synthetic-legacy-credential"
    );
    assert!(events.try_recv().is_err());
    service
        .close_workspace(&owner(), &"close".into(), &queued.ws)
        .unwrap();
    drop(service);

    let (service, events) = recovering_core(&management, RestartBackend::FailCleanup);
    open(&service, &queued.ws, "open-again");
    assert_eq!(result(&service, &saved.id), completed);
    assert_eq!(result(&service, &unknown.id), unresolved);
    assert_eq!(result(&service, &queued.id), resumed);
    assert!(events.try_recv().is_err());
}

#[cfg(not(target_os = "linux"))]
#[test]
fn copy_recovery_removes_unknown_job_work_before_recycling_slot() {
    let dir = tempfile::tempdir().unwrap();
    repo(&dir.path().join("repo"));
    let status = process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_fixture", "--nocapture"])
        .env("TORYO_TEST_CRASH_FIXTURE", dir.path())
        .env("TORYO_TEST_CRASH_COPY", "1")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(61));

    let management = dir.path().join("management");
    let (service, _) = core(&management);
    let Accepted::Submit(Job { id: job, ws, .. }) = service
        .get_request(&owner(), &"unknown".into())
        .unwrap()
        .receipt
        .accepted
    else {
        panic!("expected job");
    };
    let unknown = result(&service, &job);
    assert_eq!(unknown.end, JobEnd::Unknown);
    let slots = service.list_slots(&owner(), &ws).unwrap();
    assert_eq!(slots[0].state, SlotState::Quarantined);
    let generation = slots[0].reference.generation;
    let directory = job_dir(&management, &job);
    let work = directory.join("work");
    assert!(work.join("saved.txt").is_file());
    drop(service);

    let (service, events) = recovering_core(&management, CopyBackend);
    assert_eq!(
        fs::symlink_metadata(&work).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    let slots = service.list_slots(&owner(), &ws).unwrap();
    assert_eq!(slots[0].state, SlotState::Idle);
    assert_eq!(slots[0].reference.generation, generation + 1);
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Closed
    );
    assert_eq!(result(&service, &job), unknown);
    assert!(directory.join("input/source.txt").is_file());
    assert!(events.try_recv().is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn interrupted_copy_recovery_gates_same_or_unknown_boot_and_recovers_after_new_boot() {
    for boot in ["same", "unknown", "new"] {
        let dir = tempfile::tempdir().unwrap();
        repo(&dir.path().join("repo"));
        let status = process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_fixture"])
            .env("TORYO_TEST_CRASH_FIXTURE", dir.path())
            .env("TORYO_TEST_CRASH_COPY", "1")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(61));
        let management = dir.path().join("management");
        let state_path = management.join("state.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        let job = state["requests"][&owner().0]["unknown"]["record"]["receipt"]["accepted"]["Submit"]["id"]
            .as_str().unwrap().to_owned();
        if boot != "same" {
            state["jobs"][&job]["boot_id"] = if boot == "new" {
                serde_json::json!("simulated previous boot")
            } else {
                serde_json::Value::Null
            };
            fs::write(state_path, serde_json::to_vec(&state).unwrap()).unwrap();
        }

        let job = JobId::from(job.as_str());
        let (service, starts) = core(&management);
        let ws = service.get_job(&owner(), &job).unwrap().ws;
        let directory = job_dir(&management, &job);
        let copy = directory.join("interrupted");
        assert_eq!(result(&service, &job).end, JobEnd::Interrupted);
        assert!(starts.try_recv().is_err());
        if boot == "new" {
            assert_eq!(service.get_workspace(&owner(), &ws).unwrap().state, WorkspaceState::Closed);
            assert!(copy.is_dir());
        } else {
            assert_eq!(service.get_workspace(&owner(), &ws).unwrap().state, WorkspaceState::RecoveryRequired);
            assert!(directory.join("work/saved.txt").is_file());
            assert!(!copy.exists());
            assert_eq!(
                service.open_workspace(&"other".into(), &"open".into(), &ws),
                Err(Error::Forbidden)
            );
        }

        open(&service, &ws, "owner-reopen");
        assert!(!directory.join("work").exists());
        assert_eq!(fs::read_to_string(copy.join("saved.txt")).unwrap(), job.0);
        let resumed = starts.recv_timeout(WAIT).unwrap();
        assert_eq!(resumed.input, "original");
        let note = resumed.interruption.unwrap();
        for expected in [job.0.as_str(), copy.to_str().unwrap(), "stdout", "stderr",
            "Logs may be incomplete", "external effects", "investigate"] {
            assert!(note.contains(expected), "{expected:?} missing from {note:?}");
        }
        resumed.finish.send(RunOutcome::Exit(0)).unwrap();
        assert_eq!(result(&service, &resumed.job).end, JobEnd::Exit(0));
        let following = starts.recv_timeout(WAIT).unwrap();
        assert!(following.interruption.is_none());
        following.finish.send(RunOutcome::Exit(0)).unwrap();
        assert_eq!(result(&service, &following.job).end, JobEnd::Exit(0));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn interrupted_copy_retention_keeps_changes_and_preserves_uncomparable_work() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (service, starts) = core(&management);
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let snapshot = service.observe_workspace(&owner(), &ws).unwrap();

    let interrupt = |request: &str, mode, blocked: Option<&str>| {
        let job = submit(&service, &ws, &snapshot, request, mode, Placement::Auto);
        let running = starts.recv_timeout(WAIT).unwrap();
        assert_eq!(running.job, job);
        let directory = job_dir(&management, &job);
        match blocked {
            Some("input") => fs::remove_dir_all(directory.join("input")).unwrap(),
            Some("retention") => fs::write(directory.join("interrupted"), "blocked").unwrap(),
            _ => {}
        }
        thread::scope(|scope| {
            let closer = scope.spawn(|| {
                service.close_workspace(&owner(), &format!("close-{request}").as_str().into(), &ws)
            });
            until(|| (running.stop.reason() == Some(StopReason::Close)).then_some(()));
            running.finish.send(RunOutcome::Stopped { started: true }).unwrap();
            closer.join().unwrap().unwrap();
        });
        assert_eq!(result(&service, &job).end, JobEnd::Interrupted);
        open(&service, &ws, &format!("reopen-{request}"));
        (job, directory)
    };

    let (first_job, first) = interrupt("changed", Mode::Writable, None);
    assert!(first.join("interrupted/saved.txt").is_file());
    let (unchanged_job, unchanged) = interrupt("unchanged", Mode::ReadOnly, None);
    assert!(!unchanged.join("work").exists());
    assert!(!unchanged.join("interrupted").exists());
    assert!(first.join("interrupted/saved.txt").is_file());

    let next = submit(&service, &ws, &snapshot, "inspect", Mode::ReadOnly, Placement::Auto);
    let inspection = starts.recv_timeout(WAIT).unwrap();
    let note = inspection.interruption.unwrap();
    assert!(note.contains(&unchanged_job.0));
    assert!(note.contains(&first_job.0));
    assert!(note.contains(first.join("interrupted").to_str().unwrap()));
    assert!(!job_dir(&management, &next).join("work/saved.txt").exists());
    inspection.finish.send(RunOutcome::Exit(0)).unwrap();
    assert_eq!(result(&service, &next).end, JobEnd::Exit(0));

    let (_, failed) = interrupt("uncomparable", Mode::Writable, Some("input"));
    let (_, blocked) = interrupt("blocked", Mode::Writable, Some("retention"));
    assert!(first.join("interrupted/saved.txt").is_file());
    let (_, latest) = interrupt("latest", Mode::Writable, None);
    assert!(latest.join("interrupted/saved.txt").is_file());
    assert!(first.join("interrupted/saved.txt").is_file());
    assert!(failed.join("work/saved.txt").is_file());
    assert!(blocked.join("work/saved.txt").is_file());
}

struct BlockingOpen {
    entered: mpsc::Sender<()>,
    release: std::sync::Mutex<mpsc::Receiver<Result<(), BackendError>>>,
}

impl WorkspaceBackend for BlockingOpen {
    fn separate_working_tree(&self) -> bool {
        true
    }

    fn open(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv_timeout(WAIT).unwrap()
    }

    fn materialize(&self, input: &Path, work: &Path, mode: Mode) -> std::io::Result<()> {
        CopyBackend.materialize(input, work, mode)
    }

    fn save(&self, work: &Path, output: &Path) -> std::io::Result<()> {
        CopyBackend.save(work, output)
    }

    fn discard(&self, work: &Path) -> std::io::Result<()> {
        CopyBackend.discard(work)
    }
}

#[test]
fn open_exposes_intermediate_state_and_records_backend_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (entered, ready) = mpsc::channel();
    let (release, barrier) = mpsc::channel();
    let backend = BlockingOpen {
        entered,
        release: std::sync::Mutex::new(barrier),
    };
    let (events, _) = mpsc::channel();
    let service = ToryoCore::with_components(
        dir.path().join("management"),
        Arc::new(backend),
        Arc::new(Controlled(events)),
        Retention::default(),
    )
    .unwrap();
    let ws = register(&service, &root, "register", 1);
    let opener = service.clone();
    let opening = ws.clone();
    let task = thread::spawn(move || opener.open_workspace(&owner(), &"open".into(), &opening));
    ready.recv_timeout(WAIT).unwrap();
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Opening
    );
    assert_eq!(
        service.get_request(&owner(), &"open".into()).unwrap().state,
        RequestState::Pending
    );
    assert_eq!(
        service.close_workspace(&owner(), &"opposite".into(), &ws),
        Err(Error::WorkspaceBusy)
    );
    assert_eq!(
        service
            .open_workspace(&owner(), &"also-open".into(), &ws)
            .unwrap()
            .accepted
            .state,
        WorkspaceState::Opening
    );
    release.send(Err(BackendError::Clean)).unwrap();
    task.join().unwrap().unwrap();
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Closed
    );
    for request in ["open", "also-open"] {
        assert_eq!(
            service
                .get_request(&owner(), &request.into())
                .unwrap()
                .state,
            RequestState::Failed(Error::SandboxUnavailable)
        );
    }

    let opener = service.clone();
    let opening = ws.clone();
    let task =
        thread::spawn(move || opener.open_workspace(&owner(), &"recoverable".into(), &opening));
    ready.recv_timeout(WAIT).unwrap();
    release.send(Err(BackendError::RecoveryRequired)).unwrap();
    task.join().unwrap().unwrap();
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::RecoveryRequired
    );
    assert_eq!(
        service.delete_workspace(
            &owner(),
            &"delete".into(),
            &ws,
            DeleteConfirmation {
                confirm_unregister: true
            }
        ),
        Err(Error::RetainedData)
    );
}

#[test]
fn opening_rechecks_registration_identity_and_expired_ids_stay_reserved() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (event, _) = mpsc::channel();
    let service = ToryoCore::with_components(
        &management,
        Arc::new(CopyBackend),
        Arc::new(Controlled(event)),
        Retention {
            requests: Duration::ZERO,
            ..Retention::default()
        },
    )
    .unwrap();
    let ws = register(&service, &root, "register", 1);
    assert_eq!(
        service.get_request(&owner(), &"register".into()),
        Err(Error::RequestExpired)
    );
    fs::rename(&root, dir.path().join("original")).unwrap();
    repo(&root);
    assert_eq!(
        service.open_workspace(&owner(), &"open".into(), &ws),
        Err(Error::InvalidRoot)
    );
    drop(service);

    let (service, _) = core(&management);
    assert_eq!(
        service.register_workspace(&owner(), &"register".into(), &root, RunSettings::default()),
        Err(Error::RequestExpired)
    );
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Closed
    );
}

#[test]
fn restart_uses_only_the_backend_that_opened_a_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (events, _) = mpsc::channel();
    let (entered, ready) = mpsc::channel();
    let (release, barrier) = mpsc::channel();
    let backend = BlockingOpen {
        entered,
        release: std::sync::Mutex::new(barrier),
    };
    let service = ToryoCore::with_components(
        &management,
        Arc::new(backend),
        Arc::new(Controlled(events)),
        Retention::default(),
    )
    .unwrap();
    let ws = register(&service, &root, "register", 1);
    release.send(Ok(())).unwrap();
    open(&service, &ws, "open");
    ready.recv_timeout(WAIT).unwrap();
    drop(service);

    let (service, _) = core(&management);
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::RecoveryRequired
    );
}

// Model a backend with separate lower, merged and private paths. Saving leaves the
// merged tree in place until discard, as it would for a mounted working tree.
struct StagingBackend {
    cleaning: mpsc::Sender<PathBuf>,
    resume: std::sync::Mutex<mpsc::Receiver<()>>,
}

impl WorkspaceBackend for StagingBackend {
    fn separate_working_tree(&self) -> bool {
        true
    }

    fn recover(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        Ok(())
    }

    fn materialize(&self, input: &Path, work: &Path, mode: Mode) -> std::io::Result<()> {
        fs::create_dir(work.with_file_name("upper"))?;
        CopyBackend.materialize(input, work, mode)
    }

    fn save(&self, work: &Path, output: &Path) -> std::io::Result<()> {
        CopyBackend.materialize(work, output, Mode::Writable)
    }

    fn discard(&self, work: &Path) -> std::io::Result<()> {
        self.cleaning.send(work.to_owned()).unwrap();
        self.resume.lock().unwrap().recv_timeout(WAIT).unwrap();
        CopyBackend.discard(work)?;
        CopyBackend.discard(&work.with_file_name("upper"))
    }
}

fn staging_backend() -> (
    Arc<StagingBackend>,
    mpsc::Receiver<PathBuf>,
    mpsc::Sender<()>,
) {
    let (cleaning, work) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let backend = StagingBackend {
        cleaning,
        resume: std::sync::Mutex::new(gate),
    };
    (Arc::new(backend), work, resume)
}

#[test]
fn publishes_both_log_references_only_after_storage_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (backend, cleaning, resume) = staging_backend();
    let (service, events) = with_backend(
        &dir.path().join("management"),
        backend,
        Retention::default(),
    );
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let v = service.observe_workspace(&owner(), &ws).unwrap();
    for (request, mode) in [("read", Mode::ReadOnly), ("write", Mode::Writable)] {
        let job = submit(&service, &ws, &v, request, mode, Placement::Auto);
        let started = events.recv_timeout(WAIT).unwrap();
        assert_eq!(started.version, v.id);
        let running = service.get_job(&owner(), &job).unwrap();
        assert_eq!(running.state, JobState::Running);
        assert_eq!(
            service.list_slots(&owner(), &ws).unwrap()[0].state,
            SlotState::Leased
        );

        started.finish.send(RunOutcome::Exit(0)).unwrap();
        let work = cleaning.recv_timeout(WAIT).unwrap();
        let directory = work.parent().unwrap();
        assert_eq!(
            service.list_slots(&owner(), &ws).unwrap()[0].state,
            SlotState::Cleaning
        );
        assert!(directory.join("stdout").is_file());
        assert!(directory.join("stderr").is_file());
        assert!(!directory.join("completion.json").exists());
        assert_eq!(service.get_job_result(&owner(), &job), Err(Error::Pending));
        assert_eq!(directory.join("output").exists(), mode == Mode::Writable);

        resume.send(()).unwrap();
        let completed = result(&service, &job);
        assert_eq!(completed.end, JobEnd::Exit(0));
        assert_log_references(&completed);
        assert!(directory.join("completion.json").is_file());
        assert!(!work.exists());
        assert!(!directory.join("upper").exists());
        assert_eq!(
            fs::read(directory.join("input/source.txt")).unwrap(),
            b"original"
        );
        match mode {
            Mode::ReadOnly => assert_eq!(completed.output, SavedOutput::None),
            Mode::Writable => {
                assert!(matches!(
                    completed.output,
                    SavedOutput::Snapshot { complete: true, .. }
                ));
                assert_eq!(
                    fs::read(directory.join("output/saved.txt")).unwrap(),
                    job.0.as_bytes()
                );
            }
        }
        let idle = &service.list_slots(&owner(), &ws).unwrap()[0];
        assert_eq!(idle.state, SlotState::Idle);
        assert_eq!(
            idle.reference.generation,
            running.slot.unwrap().generation + 1
        );
    }
    assert!(!root.join("saved.txt").exists());
}

#[test]
fn restart_recovers_sealed_output_when_the_job_state_commit_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let management = dir.path().join("management");
    repo(&root);
    let (backend, cleaning, resume) = staging_backend();
    let (service, events) = with_backend(&management, backend.clone(), Retention::default());
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let v = service.observe_workspace(&owner(), &ws).unwrap();
    let job = submit(&service, &ws, &v, "run", Mode::Writable, Placement::Auto);
    let started = events.recv_timeout(WAIT).unwrap();
    started.finish.send(RunOutcome::Exit(0)).unwrap();
    let work = cleaning.recv_timeout(WAIT).unwrap();

    let state = management.join("state.json");
    let backup = management.join("state-before-publication.json");
    fs::rename(&state, &backup).unwrap();
    fs::create_dir(&state).unwrap();
    resume.send(()).unwrap();
    until(|| {
        let result = service.get_job_result(&owner(), &job);
        if result == Err(Error::Pending) {
            return None;
        }
        assert_eq!(result, Err(Error::Unavailable));
        Some(())
    });
    assert!(work.with_file_name("completion.json").is_file());
    drop(service);

    fs::remove_dir(&state).unwrap();
    fs::rename(&backup, &state).unwrap();
    let (send, events) = mpsc::channel();
    let service = until(|| {
        match ToryoCore::with_components(
            &management,
            backend.clone(),
            Arc::new(Controlled(send.clone())),
            Retention::default(),
        ) {
            Ok(service) => Some(service),
            Err(Error::AlreadyInUse) => None,
            Err(error) => panic!("{error}"),
        }
    });
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::Closed
    );
    assert_eq!(
        service.get_job(&owner(), &job).unwrap().state,
        JobState::Succeeded
    );
    let recovered = result(&service, &job);
    assert_eq!(recovered.end, JobEnd::Exit(0));
    assert_log_references(&recovered);
    assert!(matches!(
        recovered.output,
        SavedOutput::Snapshot { complete: true, .. }
    ));
    assert_eq!(
        fs::read(work.with_file_name("output").join("saved.txt")).unwrap(),
        job.0.as_bytes()
    );

    open(&service, &ws, "reopen");
    let replay = service
        .submit_command(
            &owner(),
            &"run".into(),
            &ws,
            &v.id,
            command(Mode::Writable, Placement::Auto),
        )
        .unwrap();
    assert_eq!(replay.accepted.id, job);
    assert_eq!(replay.accepted.state, JobState::Queued);
    assert_eq!(result(&service, &job), recovered);
    assert!(events.try_recv().is_err());
}

const OPTION_A_EXCLUDED: &[&str] = &[
    ".gitconfig",
    ".git-credentials",
    ".codex/auth.json",
    "nested/.ssh/id_ed25519",
    ".env",
    "private.txt",
    "local/private/settings",
    "untracked-secret.txt",
    "ignored-by-default.txt",
    "ignored/.npmrc",
    "ignored/measurements.txt",
];

const OPTION_A_INCLUDED: &[&str] = &[
    "source.txt",
    ".codex/project.md",
    "local/private-notes/settings",
    "ignored/notes.txt",
    "ordinary-untracked.txt",
];

struct OptionARunner {
    paths: mpsc::Sender<Vec<(&'static str, bool)>>,
    artifact: Vec<u8>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Runner for OptionARunner {
    fn name(&self) -> &'static str {
        "option-a-fixture"
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            filesystem_isolation: true,
            read_only_enforcement: true,
            credential_isolation: true,
            network_isolation: true,
            process_tree_isolation: true,
            ..IsolationCapabilities::default()
        }
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        let paths = OPTION_A_EXCLUDED
            .iter()
            .chain(OPTION_A_INCLUDED)
            .map(|&path| (path, context.working_tree.join(path).try_exists().unwrap()))
            .collect();
        self.paths.send(paths).unwrap();
        fs::write(context.working_tree.join("ordinary.bin"), &self.artifact).unwrap();
        fs::write(context.stdout, &self.stdout).unwrap();
        fs::write(context.stderr, &self.stderr).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(context.stdout, context.working_tree.join("log-link")).unwrap();
        RunOutcome::Exit(0)
    }
}

#[test]
fn option_a_excludes_inputs_and_authorizes_durable_output_and_log_reads() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    fs::write(
        root.join(".gitignore"),
        ".env\n/local/private/\n/ignored-by-default.txt\n/ignored/\n",
    )
    .unwrap();
    for path in OPTION_A_EXCLUDED
        .iter()
        .chain(OPTION_A_INCLUDED)
        .filter(|&&path| path != "source.txt")
    {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"synthetic fixture input").unwrap();
    }
    git(
        &root,
        &[
            "add",
            "-f",
            "--",
            ".gitconfig",
            ".git-credentials",
            ".codex/auth.json",
            "nested/.ssh/id_ed25519",
            "private.txt",
        ],
    );

    let marker = tempfile::Builder::new()
        .prefix("ghp_")
        .rand_bytes(36)
        .tempfile_in(dir.path())
        .unwrap();
    let marker = marker.path().file_name().unwrap().as_encoded_bytes();
    let payload = |label: &[u8]| [label, marker, b"\0\xff\r\n"].concat();
    let artifact = payload(b"artifact=");
    let stdout = payload(b"stdout=");
    let stderr = payload(b"stderr=");
    let (send, paths) = mpsc::channel();
    let service = ToryoCore::with_components(
        &management,
        Arc::new(CopyBackend),
        Arc::new(OptionARunner {
            paths: send,
            artifact: artifact.clone(),
            stdout: stdout.clone(),
            stderr: stderr.clone(),
        }),
        Retention::default(),
    )
    .unwrap();
    let ws = service
        .register_workspace(
            &owner(),
            &"register".into(),
            &root,
            RunSettings {
                allowed_ignored_inputs: vec![
                    ".env".into(),
                    "local/private".into(),
                    "ignored".into(),
                ],
                excluded_inputs: vec![
                    "private.txt".into(),
                    "local/private".into(),
                    "untracked-secret.txt".into(),
                    "ignored/measurements.txt".into(),
                ],
                ..RunSettings::default()
            },
        )
        .unwrap()
        .accepted
        .id;
    open(&service, &ws, "open");
    let version = service.observe_workspace(&owner(), &ws).unwrap();
    for path in OPTION_A_EXCLUDED {
        fs::write(root.join(path), b"changed excluded fixture input").unwrap();
    }
    let job = submit(
        &service,
        &ws,
        &version,
        "run",
        Mode::Writable,
        Placement::Auto,
    );
    for (path, exists) in paths.recv_timeout(WAIT).unwrap() {
        assert_eq!(exists, OPTION_A_INCLUDED.contains(&path), "{path}");
    }
    let saved = result(&service, &job);
    assert_eq!(saved.end, JobEnd::Exit(0));
    let SavedOutput::Snapshot {
        version,
        complete: true,
    } = &saved.output
    else {
        panic!("expected a committed output snapshot");
    };
    assert_log_references(&saved);
    assert!(!root.join("ordinary.bin").try_exists().unwrap());
    drop(service);

    let reopened = until(|| match ToryoCore::open(&management) {
        Ok(service) => Some(service),
        Err(Error::AlreadyInUse) => None,
        Err(error) => panic!("{error}"),
    });
    let other = ActorId::from("other");
    assert_eq!(reopened.get_job_result(&owner(), &job), Ok(saved.clone()));
    assert_eq!(
        reopened.get_job_result(&other, &job).err(),
        Some(Error::Forbidden)
    );

    let path = Path::new("ordinary.bin");
    let bytes = reopened
        .read_saved_file(&owner(), &version.id, path)
        .unwrap();
    assert!(bytes == artifact, "committed output bytes differ");
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let session = CommandSession::new(reopened.clone(), owner());
    let read = |offset| session.read_saved_file(version.id.clone(), path.into(), offset, 64);
    let length = artifact.len() as u64;
    assert!(runtime.block_on(read(3)).is_ok_and(|bytes| bytes == artifact[3..]));
    assert!(runtime.block_on(read(length)).is_ok_and(|bytes| bytes.is_empty()));
    assert_eq!(runtime.block_on(read(length + 1)), Err(Error::InvalidRange));
    for path in OPTION_A_EXCLUDED {
        assert_eq!(
            reopened
                .read_saved_file(&owner(), &version.id, Path::new(path))
                .err(),
            Some(Error::NotFound),
            "{path} reached the saved output"
        );
    }
    let allowed = reopened
        .read_saved_file(&owner(), &version.id, Path::new("ignored/notes.txt"))
        .unwrap();
    assert!(allowed == b"synthetic fixture input");
    assert_eq!(
        reopened.read_saved_file(&other, &version.id, path).err(),
        Some(Error::Forbidden)
    );
    assert_eq!(
        reopened
            .read_saved_file(&owner(), &version.id, Path::new("../stdout"))
            .err(),
        Some(Error::OutsideWorkspace)
    );

    #[cfg(unix)]
    assert_eq!(
        reopened
            .read_saved_file(&owner(), &version.id, Path::new("log-link"))
            .err(),
        Some(Error::OutsideWorkspace)
    );
    #[cfg(windows)]
    assert_eq!(
        reopened
            .read_saved_file(&owner(), &version.id, Path::new("ordinary.bin::$DATA"))
            .err(),
        Some(Error::OutsideWorkspace)
    );

    for (reference, expected) in saved.artifacts.iter().zip([stdout, stderr]) {
        assert_eq!(reference.size, expected.len() as u64);
        let expected_hash: [u8; 32] = Sha256::digest(&expected).into();
        assert_eq!(reference.sha256, expected_hash);
        let log = reopened
            .get_artifact(&owner(), &reference.id, None)
            .unwrap();
        assert_eq!(&log.reference, reference);
        assert_eq!(
            log.range,
            ByteRange {
                start: 0,
                end: reference.size
            }
        );
        assert!(log.bytes == expected, "{:?} bytes differ", reference.kind);
        assert_eq!(
            reopened.get_artifact(&other, &reference.id, None).err(),
            Some(Error::Forbidden)
        );

        let marker_range = ByteRange {
            start: b"stdout=".len() as u64,
            end: (b"stdout=".len() + marker.len()) as u64,
        };
        let log = reopened
            .get_artifact(&owner(), &reference.id, Some(marker_range))
            .unwrap();
        assert_eq!(&log.reference, reference);
        assert_eq!(log.range, marker_range);
        assert!(
            log.bytes == marker,
            "{:?} range bytes differ",
            reference.kind
        );
        for range in [
            ByteRange { start: 0, end: 0 },
            ByteRange {
                start: reference.size,
                end: reference.size,
            },
        ] {
            let empty = reopened
                .get_artifact(&owner(), &reference.id, Some(range))
                .unwrap();
            assert!(empty.bytes.is_empty());
            assert_eq!(empty.range, range);
            assert_eq!(empty.reference, *reference);
        }
        let reversed = ByteRange { start: 1, end: 0 };
        assert_eq!(
            reopened
                .get_artifact(&owner(), &reference.id, Some(reversed))
                .err(),
            Some(Error::InvalidRange)
        );
        let outside = ByteRange {
            start: 0,
            end: reference.size + 1,
        };
        assert_eq!(
            reopened
                .get_artifact(&owner(), &reference.id, Some(outside))
                .err(),
            Some(Error::InvalidRange)
        );
        assert_eq!(
            reopened
                .get_artifact(&other, &reference.id, Some(outside))
                .err(),
            Some(Error::Forbidden)
        );
    }
}

#[test]
fn missing_invalid_and_empty_stderr_have_distinct_results() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (service, events) = core(&management);
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let version = service.observe_workspace(&owner(), &ws).unwrap();
    let mut results = Vec::new();
    for mode in [Mode::ReadOnly, Mode::Writable] {
        for fixture in ["missing", "invalid", "empty"] {
            let request = format!("{mode:?}-{fixture}");
            let job = submit(&service, &ws, &version, &request, mode, Placement::Auto);
            let started = events.recv_timeout(WAIT).unwrap();
            assert_eq!(started.job, job);
            let directory = job_dir(&management, &job);
            let stderr = directory.join("stderr");
            fs::remove_file(&stderr).unwrap();
            match fixture {
                "missing" => {}
                "invalid" => fs::create_dir(&stderr).unwrap(),
                "empty" => fs::write(&stderr, []).unwrap(),
                _ => unreachable!(),
            }
            started.finish.send(RunOutcome::Exit(0)).unwrap();
            let completed = result(&service, &job);
            assert_eq!(completed.artifacts[0].kind, ArtifactKind::Stdout);
            assert_eq!(completed.artifacts[0].size, b"original".len() as u64);
            assert_eq!(completed.artifacts[0].expires_at, completed.expires_at);
            if fixture == "empty" {
                assert_eq!(completed.end, JobEnd::Exit(0));
                assert_log_references(&completed);
                assert_eq!(completed.artifacts[1].size, 0);
            } else {
                assert_eq!(completed.end, JobEnd::SaveFailed);
                assert_eq!(completed.artifacts.len(), 1);
            }
            if mode == Mode::Writable {
                assert!(matches!(
                    completed.output,
                    SavedOutput::Snapshot { complete, .. } if complete == (fixture == "empty")
                ));
            } else {
                assert_eq!(completed.output, SavedOutput::None);
            }
            results.push((job, completed));
        }
    }
    service
        .close_workspace(&owner(), &"close".into(), &ws)
        .unwrap();
    drop(service);

    let (service, _) = core(&management);
    for (job, completed) in results {
        assert_eq!(result(&service, &job), completed);
    }
}

#[test]
fn start_and_output_storage_failures_report_distinct_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let management = dir.path().join("management");
    repo(&root);
    let (service, events) = core(&management);
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let v = service.observe_workspace(&owner(), &ws).unwrap();

    let start = submit(&service, &ws, &v, "start", Mode::Writable, Placement::Auto);
    let fixture = events.recv_timeout(WAIT).unwrap();
    fixture.finish.send(RunOutcome::StartFailed).unwrap();
    let failed = result(&service, &start);
    assert_eq!(failed.end, JobEnd::StartFailed);
    assert_eq!(failed.output, SavedOutput::None);
    assert!(failed.artifacts.is_empty());
    assert_eq!(
        service.get_job(&owner(), &start).unwrap().state,
        JobState::Failed
    );

    let save = submit(&service, &ws, &v, "save", Mode::Writable, Placement::Auto);
    let fixture = events.recv_timeout(WAIT).unwrap();
    let output = job_dir(&management, &save).join("output");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("blocked"), b"fixture").unwrap();
    fixture.finish.send(RunOutcome::Exit(0)).unwrap();
    let failed = result(&service, &save);
    assert_eq!(failed.end, JobEnd::SaveFailed);
    assert_eq!(failed.output, SavedOutput::Unavailable);
    assert_log_references(&failed);
    assert_eq!(
        service.get_job(&owner(), &save).unwrap().state,
        JobState::Failed
    );
    assert_eq!(
        service.list_slots(&owner(), &ws).unwrap()[0].state,
        SlotState::Quarantined
    );
    assert_eq!(
        service.get_workspace(&owner(), &ws).unwrap().state,
        WorkspaceState::RecoveryRequired
    );
}

#[test]
fn expired_inputs_and_results_have_distinct_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    repo(&root);
    let (service, events) = with_backend(
        &dir.path().join("versions"),
        Arc::new(CopyBackend),
        Retention {
            versions: Duration::ZERO,
            ..Retention::default()
        },
    );
    let ws = register(&service, &root, "register", 1);
    open(&service, &ws, "open");
    let v = service.observe_workspace(&owner(), &ws).unwrap();
    assert_eq!(
        service.submit_command(
            &owner(),
            &"expired".into(),
            &ws,
            &v.id,
            command(Mode::ReadOnly, Placement::Auto)
        ),
        Err(Error::VersionExpired)
    );
    assert_eq!(
        service.get_request(&owner(), &"expired".into()),
        Err(Error::NotFound)
    );
    assert!(events.try_recv().is_err());
    drop(service);

    let (service, events) = with_backend(
        &dir.path().join("results"),
        Arc::new(CopyBackend),
        Retention {
            results: Duration::ZERO,
            ..Retention::default()
        },
    );
    let ws = register(&service, &root, "register", 1);
    let v = service.observe_workspace(&owner(), &ws).unwrap();
    assert_eq!(
        service.submit_command(
            &owner(),
            &"run".into(),
            &ws,
            &v.id,
            command(Mode::ReadOnly, Placement::Auto)
        ),
        Err(Error::WorkspaceClosed)
    );
    open(&service, &ws, "open");
    let job = submit(&service, &ws, &v, "run", Mode::ReadOnly, Placement::Auto);
    events
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(RunOutcome::Exit(0))
        .unwrap();
    until(|| {
        service
            .get_job(&owner(), &job)
            .unwrap()
            .state
            .is_terminal()
            .then_some(())
    });
    assert_eq!(
        service.get_job_result(&owner(), &job),
        Err(Error::ResultExpired)
    );
}

#[test]
fn pinned_skill_snapshots_follow_each_job_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (core, started) = core(&management);
    let ws = register(&core, &root, "register-skills", 1);
    open(&core, &ws, "open-skills");
    let version = core.observe_workspace(&owner(), &ws).unwrap();
    let make_snapshot = |content: &str| {
        SkillSnapshot::new(vec![PinnedSkill {
            extension_id: "publisher.extension".into(),
            distribution_version: "1".into(),
            distribution_digest: "distribution-digest".into(),
            element_id: "guide".into(),
            content: content.into(),
            content_sha256: PinnedSkill::hash_content(content),
        }])
        .unwrap()
    };
    let first = make_snapshot("first version");
    let second = make_snapshot("second version");
    let mut jobs = Vec::new();
    for (index, snapshot) in [first.clone(), second.clone()].into_iter().enumerate() {
        let request: RequestId = format!("skill-job-{index}").as_str().into();
        let cmd = command(Mode::ReadOnly, Placement::Auto);
        let job = core
            .submit_command_with_skills(
                &owner(),
                &request,
                &ws,
                &version.id,
                cmd.clone(),
                snapshot.clone(),
            )
            .unwrap()
            .accepted
            .id;
        let run = started.recv_timeout(WAIT).unwrap();
        assert_eq!(run.skills, snapshot);
        assert_eq!(core.get_job_skills(&owner(), &job).unwrap(), snapshot);
        assert_eq!(
            core.submit_command_with_skills(
                &owner(),
                &request,
                &ws,
                &version.id,
                cmd,
                make_snapshot("different")
            )
            .unwrap_err(),
            Error::RequestConflict
        );
        run.finish.send(RunOutcome::Exit(0)).unwrap();
        result(&core, &job);
        jobs.push(job);
    }
    drop(core);
    let (reopened, _) = self::core(&management);
    assert_eq!(reopened.get_job_skills(&owner(), &jobs[0]).unwrap(), first);
    assert_eq!(reopened.get_job_skills(&owner(), &jobs[1]).unwrap(), second);
    assert!(reopened.get_job_skills(&"other".into(), &jobs[0]).is_err());
    drop(reopened);

    let path = management.join("state.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["jobs"][&jobs[0].0]["skills"]["skills"][0]["content"] = "tampered".into();
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let (send, _) = mpsc::channel();
    assert!(ToryoCore::with_components(
        &management,
        Arc::new(CopyBackend),
        Arc::new(Controlled(send)),
        Retention::default()
    )
    .is_err());
}

#[test]
fn skill_snapshot_rejects_mismatched_hashes_and_duplicate_elements() {
    let skill = PinnedSkill {
        extension_id: "extension".into(),
        distribution_version: "1".into(),
        distribution_digest: "digest".into(),
        element_id: "element".into(),
        content: "body".into(),
        content_sha256: PinnedSkill::hash_content("body"),
    };
    assert!(SkillSnapshot::new(vec![skill.clone(), skill.clone()]).is_err());
    let mut bad = skill;
    bad.content.push('!');
    assert!(SkillSnapshot::new(vec![bad]).is_err());
}

#[test]
fn mcp_configuration_is_pinned_to_job_and_request() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (core, started) = core(&management);
    let ws = register(&core, &root, "register-mcp", 1);
    open(&core, &ws, "open-mcp");
    let version = core.observe_workspace(&owner(), &ws).unwrap();
    let server = McpServer {
        name: "example".into(),
        command: "/example/server".into(),
        args: vec!["--stdio".into()],
        env: Default::default(),
    };
    let config = McpSnapshot::new(vec![server.clone()]).unwrap();
    let request = "mcp-job".into();
    let cmd = command(Mode::ReadOnly, Placement::Auto);
    let submit = |mcp| {
        core.submit_command_with_configuration(
            &owner(),
            &request,
            &ws,
            &version.id,
            cmd.clone(),
            SkillSnapshot::default(),
            mcp,
        )
    };
    let job = submit(config.clone()).unwrap().accepted.id;
    let run = started.recv_timeout(WAIT).unwrap();
    assert_eq!(run.mcp, config);
    assert_eq!(submit(config.clone()).unwrap().accepted.id, job);
    assert_eq!(
        submit(McpSnapshot::default()).unwrap_err(),
        Error::RequestConflict
    );
    assert_eq!(core.get_job_mcp(&owner(), &job).unwrap(), config);
    assert!(core.get_job_mcp(&"other".into(), &job).is_err());
    run.finish.send(RunOutcome::Exit(0)).unwrap();
    result(&core, &job);
    core.shutdown().unwrap();
    drop(core);
    // A pending dispatch wake may still own the core after shutdown returns.
    let lock = wait_for_store_release(&management);
    lock.unlock().unwrap();
    let (reopened, _) = self::core(&management);
    assert_eq!(reopened.get_job_mcp(&owner(), &job).unwrap(), config);
    assert!(McpSnapshot::new(vec![server.clone(), server]).is_err());
    assert!(serde_json::from_str::<McpSnapshot>(
        r#"{"servers":[{"name":"x","command":"","args":[],"env":{}}]}"#
    )
    .is_err());
}

#[test]
fn saved_jobs_restore_legacy_defaults_and_pinned_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let management = dir.path().join("management");
    let root = dir.path().join("repo");
    repo(&root);
    let (core, started) = core(&management);
    let ws = register(&core, &root, "register-saved-jobs", 1);
    open(&core, &ws, "open-saved-jobs");
    let version = core.observe_workspace(&owner(), &ws).unwrap();
    let cmd = command(Mode::ReadOnly, Placement::Auto);

    let legacy_request = "legacy-job".into();
    let legacy = core
        .submit_command(&owner(), &legacy_request, &ws, &version.id, cmd.clone())
        .unwrap()
        .accepted
        .id;
    let run = started.recv_timeout(WAIT).unwrap();
    run.finish.send(RunOutcome::Exit(0)).unwrap();
    result(&core, &legacy);

    let content = "Pinned skill content";
    let skills = SkillSnapshot::new(vec![PinnedSkill {
        extension_id: "publisher.extension".into(),
        distribution_version: "1".into(),
        distribution_digest: "digest".into(),
        element_id: "guide".into(),
        content: content.into(),
        content_sha256: PinnedSkill::hash_content(content),
    }])
    .unwrap();
    let mcp = McpSnapshot::new(vec![McpServer {
        name: "example".into(),
        command: "/example/server".into(),
        args: vec!["--stdio".into()],
        env: [("EXAMPLE_MODE".into(), "test".into())].into(),
    }])
    .unwrap();
    let modern_request = "configured-job".into();
    let configured = core
        .submit_command_with_configuration(
            &owner(),
            &modern_request,
            &ws,
            &version.id,
            cmd.clone(),
            skills.clone(),
            mcp.clone(),
        )
        .unwrap()
        .accepted
        .id;
    let run = started.recv_timeout(WAIT).unwrap();
    run.finish.send(RunOutcome::Exit(0)).unwrap();
    result(&core, &configured);
    core.shutdown().unwrap();
    drop(core);

    // Wait for the dispatcher to release the store before rewriting the fixture.
    let lock = wait_for_store_release(&management);

    // Use the pre-configuration state format for the legacy job only.
    let path = management.join("state.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let legacy_entry = state["jobs"][&legacy.0].as_object_mut().unwrap();
    legacy_entry.remove("skills").unwrap();
    legacy_entry.remove("mcp").unwrap();
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    lock.unlock().unwrap();

    let (reopened, _) = self::core(&management);
    assert_eq!(
        reopened.get_job_skills(&owner(), &legacy).unwrap(),
        SkillSnapshot::default()
    );
    assert_eq!(
        reopened.get_job_mcp(&owner(), &legacy).unwrap(),
        McpSnapshot::default()
    );
    assert_eq!(
        reopened.get_job_skills(&owner(), &configured).unwrap(),
        skills
    );
    assert_eq!(reopened.get_job_mcp(&owner(), &configured).unwrap(), mcp);
    assert_eq!(
        reopened
            .submit_command(&owner(), &legacy_request, &ws, &version.id, cmd)
            .unwrap()
            .accepted
            .id,
        legacy
    );
}
