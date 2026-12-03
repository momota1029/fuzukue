use crate::*;
use std::fs;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::thread;

const START: Duration = Duration::from_secs(10);
const EXCLUDED: &[&str] = &[
    "ignored.txt",
    ".env",
    ".git",
    ".git-credentials",
    ".codex/auth.json",
    "private.txt",
];

struct Input {
    version: SnapshotId,
    pair: [String; 2],
    allowed: String,
    excluded: Vec<String>,
}

struct ReadInput(mpsc::Sender<Input>);

impl Runner for ReadInput {
    fn name(&self) -> &'static str {
        "inspect-fixed-input"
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
        let root = context.working_tree;
        self.0
            .send(Input {
                version: context.input.id.clone(),
                pair: ["a.txt", "b.txt"].map(|path| fs::read_to_string(root.join(path)).unwrap()),
                allowed: fs::read_to_string(root.join("allowed.txt")).unwrap(),
                excluded: EXCLUDED
                    .iter()
                    .filter(|path| root.join(path).exists())
                    .map(|path| (*path).to_owned())
                    .collect(),
            })
            .unwrap();
        RunOutcome::Exit(0)
    }
}

fn save_pair(root: &Path, value: &str) {
    for path in ["a.txt", "b.txt"] {
        fs::write(root.join(path), value).unwrap();
    }
}

fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
}

fn setup(dir: &Path) -> (ToryoCore, WorkspaceId, mpsc::Receiver<Input>) {
    let root = dir.join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(
        root.join(".gitignore"),
        "allowed.txt
ignored.txt
.env
",
    )
    .unwrap();
    fs::create_dir(root.join(".codex")).unwrap();
    for path in EXCLUDED.iter().copied().filter(|path| *path != ".git") {
        fs::write(root.join(path), "synthetic secret fixture").unwrap();
    }
    fs::write(root.join("allowed.txt"), "allowed ignored input").unwrap();
    save_pair(&root, "before");
    git(&root, &["add", "a.txt", "b.txt"]);
    git(&root, &["add", "-f", ".env"]);

    let (sender, inputs) = mpsc::channel();
    let core = ToryoCore::with_components(
        dir.join("management"),
        Arc::new(CopyBackend),
        Arc::new(ReadInput(sender)),
        Retention::default(),
    )
    .unwrap();
    let ws = core
        .register_workspace(
            &"owner".into(),
            &"register".into(),
            &root,
            RunSettings {
                allowed_ignored_inputs: vec!["allowed.txt".into(), ".env".into()],
                excluded_inputs: vec!["private.txt".into()],
                ..RunSettings::default()
            },
        )
        .unwrap()
        .accepted
        .id;
    core.open_workspace(&"owner".into(), &"open".into(), &ws)
        .unwrap();
    (core, ws, inputs)
}

fn with_external_saves<T>(root: &Path, max_saves: usize, read: impl FnOnce() -> T) -> (T, usize) {
    thread::scope(|scope| {
        let (save, requests) = mpsc::channel();
        let (done, ack) = mpsc::channel();
        let writer = scope.spawn(move || {
            let mut count = 0;
            for () in requests {
                count += 1;
                save_pair(root, &format!("external save {count}"));
                done.send(()).unwrap();
            }
            count
        });
        let mut remaining = max_saves;
        git::AFTER_CAPTURE_FILE.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move |path| {
                if path == Path::new("a.txt") && remaining > 0 {
                    remaining -= 1;
                    save.send(()).unwrap();
                    ack.recv_timeout(START).unwrap();
                }
            }));
        });
        struct ResetHook;
        impl Drop for ResetHook {
            fn drop(&mut self) {
                git::AFTER_CAPTURE_FILE.take();
            }
        }
        let reset = ResetHook;
        let captured = read();
        drop(reset);
        (captured, writer.join().unwrap())
    })
}

fn submit(core: &ToryoCore, ws: &WorkspaceId, v: &Version) -> Result<Receipt<Job>, Error> {
    core.submit_command(
        &"owner".into(),
        &"run".into(),
        ws,
        &v.id,
        Command {
            argv: vec!["test-command".into()],
            cwd: Default::default(),
            mode: Mode::ReadOnly,
            placement: Placement::Auto,
            timeout: 10_000,
        },
    )
}

#[test]
fn concurrent_save_retries_and_pins_only_a_stable_filtered_input() {
    let dir = tempfile::tempdir().unwrap();
    let (core, ws, inputs) = setup(dir.path());
    let (observed, writes) = with_external_saves(&dir.path().join("repo"), 1, || {
        core.observe_workspace(&"owner".into(), &ws)
    });
    assert_eq!(writes, 1);
    let version = observed.unwrap();
    let accepted = submit(&core, &ws, &version).unwrap().accepted;
    assert_eq!(accepted.input, version);
    let input = inputs.recv_timeout(START).unwrap();
    assert_eq!(input.version, version.id);
    assert_eq!(input.pair, ["external save 1", "external save 1"]);
    assert_eq!(input.allowed, "allowed ignored input");
    assert!(input.excluded.is_empty(), "{:?}", input.excluded);
    assert_eq!(
        core.get_job_result(&"other".into(), &accepted.id),
        Err(Error::Forbidden)
    );
}

#[test]
fn persistently_changing_input_is_unavailable_without_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let (core, ws, inputs) = setup(dir.path());
    let owner = "owner".into();
    let root = dir.path().join("repo");
    let version = core.observe_workspace(&owner, &ws).unwrap();
    let (observed, observation_writes) =
        with_external_saves(&root, usize::MAX, || core.observe_workspace(&owner, &ws));
    assert_eq!(observed, Err(Error::Unavailable));
    assert!(observation_writes > 1);
    let (submitted, submission_writes) =
        with_external_saves(&root, usize::MAX, || submit(&core, &ws, &version));
    assert_eq!(submitted, Err(Error::Unavailable));
    assert_eq!(submission_writes, observation_writes);
    assert_eq!(
        core.get_request(&owner, &"run".into()),
        Err(Error::NotFound)
    );
    assert!(inputs.try_recv().is_err());
}
