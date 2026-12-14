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

#[test]
fn fingerprint_matches_captured_dirty_and_allowed_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), "ignored\nallowed\n").unwrap();
    fs::write(root.join("tracked"), "staged").unwrap();
    git(&root, &["add", "tracked"]);
    fs::write(root.join("tracked"), "unstaged change").unwrap();
    fs::write(root.join("untracked"), "untracked").unwrap();
    fs::write(root.join("ignored"), "ignored").unwrap();
    fs::write(root.join("allowed"), "allowed").unwrap();
    fs::create_dir(root.join("many")).unwrap();
    for index in 0..16 {
        fs::write(root.join("many").join(index.to_string()), index.to_string()).unwrap();
    }
    let settings = RunSettings {
        allowed_ignored_inputs: vec!["allowed".into()],
        ..RunSettings::default()
    };
    let output = dir.path().join("input");
    fs::create_dir(&output).unwrap();
    let first = git::fingerprint(&root, &settings).unwrap();
    let second = git::capture(&root, &settings, &output).unwrap();
    assert!(first == second);
    assert_eq!(
        fs::read(output.join("tracked")).unwrap(),
        b"unstaged change"
    );
    assert_eq!(fs::read(output.join("untracked")).unwrap(), b"untracked");
    assert_eq!(fs::read(output.join("allowed")).unwrap(), b"allowed");
    assert!(!output.join("ignored").exists());
    for index in 0..16 {
        assert_eq!(
            fs::read_to_string(output.join("many").join(index.to_string())).unwrap(),
            index.to_string()
        );
    }
    fs::write(output.join("tracked"), "job change").unwrap();
    assert_eq!(fs::read(root.join("tracked")).unwrap(), b"unstaged change");
    fs::write(root.join("tracked"), "another change").unwrap();
    assert!(first != git::fingerprint(&root, &settings).unwrap());
}

#[cfg(unix)]
#[test]
fn capture_preserves_link_text_and_excludes_escapes_without_dereferencing() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let input = temp.path().join("input");
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::create_dir(&input).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.md"), "local").unwrap();
    fs::write(temp.path().join("outside"), "private").unwrap();
    symlink("./a.md", root.join("link")).unwrap();
    symlink("../link", root.join("dir/nested")).unwrap();
    symlink("..", root.join("dir/up")).unwrap();
    symlink("../outside", root.join("escape")).unwrap();
    symlink("dir/up/../outside", root.join("indirect")).unwrap();
    symlink("escape", root.join("chain")).unwrap();
    symlink(root.join("a.md"), root.join("absolute")).unwrap();
    symlink("loop", root.join("loop")).unwrap();
    fs::write(root.join("pipe"), "formerly regular").unwrap();
    git(&root, &["add", "."]);
    fs::remove_file(root.join("pipe")).unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(root.join("pipe"))
        .status()
        .unwrap()
        .success());

    let settings = RunSettings::default();
    let captured = git::capture(&root, &settings, &input).unwrap();
    assert!(captured == git::fingerprint(&root, &settings).unwrap());
    for (name, text) in [
        ("link", "./a.md"),
        ("dir/nested", "../link"),
        ("dir/up", ".."),
    ] {
        assert_eq!(fs::read_link(input.join(name)).unwrap().as_os_str(), text);
        assert!(matches!(
            git::open_regular(&input, Path::new(name)),
            Err(Error::OutsideWorkspace)
        ));
    }
    for name in ["absolute", "chain", "escape", "indirect", "loop", "pipe"] {
        assert_eq!(
            fs::symlink_metadata(input.join(name)).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        let kind = if name == "pipe" {
            InputKind::Other
        } else {
            InputKind::Symlink
        };
        assert!(captured.excluded_inputs.contains(&ExcludedInput {
            path: name.into(),
            kind
        }));
    }
    assert_eq!(captured.excluded_inputs.len(), 6);
    fs::remove_file(root.join("link")).unwrap();
    symlink("a.md", root.join("link")).unwrap();
    assert_ne!(
        captured.fingerprint,
        git::fingerprint(&root, &settings).unwrap().fingerprint
    );
}

#[cfg(unix)]
#[test]
fn staged_gitlink_is_reported_and_checked_again_when_pinning() {
    let temp = tempfile::tempdir().unwrap();
    let (core, ws, _) = setup(temp.path());
    let root = temp.path().join("repo");
    let owner = "owner".into();
    git(
        &root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-qm",
            "base",
        ],
    );
    let commit = core
        .observe_workspace(&owner, &ws)
        .unwrap()
        .base_commit
        .unwrap();
    git(
        &root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},dep", commit.0),
        ],
    );
    fs::create_dir(root.join("dep")).unwrap();
    let version = core.observe_workspace(&owner, &ws).unwrap();
    assert_eq!(
        serde_json::to_value(&version).unwrap()["excluded_inputs"],
        serde_json::json!([{"path":"dep","kind":"gitlink"}])
    );
    let error = core
        .submit_command(
            &owner,
            &"inside".into(),
            &ws,
            &version.id,
            Command {
                argv: vec!["test".into()],
                cwd: "dep".into(),
                mode: Mode::ReadOnly,
                placement: Placement::Auto,
                timeout: 1000,
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("dep") && error.to_string().contains("gitlink"));
    git(&root, &["update-index", "--force-remove", "dep"]);
    assert_eq!(submit(&core, &ws, &version), Err(Error::StaleVersion));
}

#[cfg(unix)]
#[test]
fn tracked_children_do_not_traverse_a_replacement_symlink() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let output = temp.path().join("copy");
    fs::create_dir_all(root.join("sub/notes")).unwrap();
    fs::create_dir(&output).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("sub/notes/page"), "tracked").unwrap();
    git(&root, &["add", "."]);
    fs::rename(root.join("sub/notes"), temp.path().join("outside")).unwrap();
    fs::write(temp.path().join("outside/page"), "private").unwrap();
    symlink("../../outside", root.join("sub/notes")).unwrap();

    let capture = git::capture(&root, &RunSettings::default(), &output).unwrap();
    assert_eq!(
        capture.excluded_inputs,
        [ExcludedInput {
            path: "sub/notes".into(),
            kind: InputKind::Symlink,
        }]
    );
    assert!(fs::symlink_metadata(output.join("sub/notes")).is_err());
    assert!(matches!(
        git::open_regular(&root, Path::new("sub/notes/page")),
        Err(Error::OutsideWorkspace)
    ));
}
