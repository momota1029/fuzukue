use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::fs::symlink;

const LOCK: &str = r#"
version = 4

[[package]]
name = "registry-fixture"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "git-fixture"
version = "1.0.0"
source = "git+https://example.invalid/git-fixture?rev=0123456789012345678901234567890123456789#0123456789012345678901234567890123456789"
"#;

fn configure_root(cache: &Path, work: &Path, scratch: &Path) -> io::Result<Option<PathBuf>> {
    configure(cache, work, scratch, &["cargo".into(), "test".into()])
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    cache: PathBuf,
    vendor: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let cache = crate::build_cache::worker_root(&root.join("state"), &root.join("repo"));
        let vendor = cache
            .join("offline-cargo")
            .join(format!("{:x}", Sha256::digest(LOCK)))
            .join("vendor");
        Self { _temp: temp, root, cache, vendor }
    }

    fn work(&self, name: &str) -> PathBuf {
        let work = self.root.join(name);
        fs::create_dir(&work).unwrap();
        fs::write(work.join("Cargo.lock"), LOCK).unwrap();
        work
    }

    fn workspaces(&self) -> (PathBuf, PathBuf) {
        let work = self.work("work");
        fs::write(
            work.join("Cargo.toml"),
            "[workspace]\nmembers = ['member']\nexclude = ['client', 'standalone']\n",
        ).unwrap();
        for package in ["member", "client/member", "standalone"] {
            fs::create_dir_all(work.join(package)).unwrap();
            fs::write(
                work.join(package).join("Cargo.toml"),
                "[package]\nname = 'sample'\nversion = '0.1.0'\n",
            ).unwrap();
        }
        fs::write(work.join("client/Cargo.toml"), "[workspace]\nmembers = ['member']\n").unwrap();
        let client_lock = LOCK.replace("git-fixture", "client-fixture");
        let vendor = self.cache.join("offline-cargo")
            .join(format!("{:x}", Sha256::digest(&client_lock)))
            .join("vendor");
        for dir in ["client", "standalone", "member"] {
            // The stale member lock must not override its workspace.
            fs::write(work.join(dir).join("Cargo.lock"), &client_lock).unwrap();
        }
        fs::create_dir_all(&self.vendor).unwrap();
        fs::create_dir_all(&vendor).unwrap();
        (work, vendor)
    }

    fn config(&self, work: &Path, args: &[&str]) -> io::Result<Option<String>> {
        let scratch = tempfile::tempdir_in(&self.root)?;
        let argv = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let home = configure(&self.cache, work, scratch.path(), &argv);
        if !matches!(home, Ok(Some(_))) {
            assert!(!scratch.path().join(".cargo").exists());
        }
        home?.map(|home| fs::read_to_string(home.join("config.toml"))).transpose()
    }
}

#[test]
fn offline_cargo_selects_one_workspace_for_direct_and_env_commands() {
    let fixture = Fixture::new();
    let (work, client_vendor) = fixture.workspaces();
    let check = |args: &[&str], vendor: &Path, source: &str, other: &str| {
        let config = fixture.config(&work, args).unwrap().unwrap();
        let table: Table = config.parse().unwrap();
        assert_eq!(table["source"]["vendored-sources"]["directory"].as_str(), vendor.to_str());
        assert!(config.contains(source));
        assert!(!config.contains(other));
    };
    for args in [
        &["cargo", "test"][..],
        &["cargo", "build", "--manifest-path=Cargo.toml"],
        &["cargo", "test", "--manifest-path", "./member/Cargo.toml"],
        &["cargo", "test", "--", "--manifest-path=client/Cargo.toml"],
        &["/bin/sh", "-c", "cargo test"],
    ] {
        check(args, &fixture.vendor, "git-fixture", "client-fixture");
    }
    for args in [
        &["cargo", "test", "--locked", "--manifest-path", "client/Cargo.toml"][..],
        &["cargo", "build", "--manifest-path=client/member/Cargo.toml"],
        &["cargo", "test", "--manifest-path=standalone/Cargo.toml"],
        &[
            "/usr/bin/env", "PATH=/tools/bin:/usr/bin", "RUSTC=/tools/bin/rustc",
            "/tools/bin/cargo", "test", "--offline", "--manifest-path=./client/Cargo.toml",
            "--", "--manifest-path=Cargo.toml",
        ],
        &["/usr/bin/env", "PATH=/tools/bin", "cargo", "build", "--manifest-path", "client/Cargo.toml"],
    ] {
        check(args, &client_vendor, "client-fixture", "git-fixture");
    }
}

#[test]
fn offline_cargo_missing_nested_seed_or_lock_never_uses_outer_seed() {
    let fixture = Fixture::new();
    let (work, vendor) = fixture.workspaces();
    let args = &["cargo", "test", "--manifest-path=client/member/Cargo.toml"];
    fs::remove_dir(&vendor).unwrap();
    assert!(fixture.config(&work, args).unwrap().is_none());
    fs::create_dir(&vendor).unwrap();
    fs::remove_dir(&fixture.vendor).unwrap();
    assert!(fixture.config(&work, &["cargo", "test"]).unwrap().is_none());
    fs::remove_file(work.join("Cargo.lock")).unwrap();
    assert!(fixture.config(&work, args).unwrap().unwrap().contains("client-fixture"));
    fs::create_dir(&fixture.vendor).unwrap();
    fs::write(work.join("Cargo.lock"), LOCK).unwrap();
    fs::remove_file(work.join("client/Cargo.lock")).unwrap();
    assert!(fixture.config(&work, args).unwrap().is_none());
}

#[test]
fn offline_cargo_rejects_ambiguous_or_unsafe_manifest_arguments() {
    let fixture = Fixture::new();
    let (work, _) = fixture.workspaces();
    for args in [
        &["cargo", "test", "--manifest-path"][..],
        &["cargo", "test", "--manifest-path="],
        &["cargo", "test", "--manifest-path", "Cargo.toml", "--manifest-path=client/Cargo.toml"],
        &["cargo", "build", "--manifest-path", "/client/Cargo.toml"],
        &["cargo", "build", "--manifest-path=member/../client/Cargo.toml"],
        &["cargo", "test", "--manifest-path=client/Cargo.lock"],
        &["cargo", "test", "--manifest-path=missing/Cargo.toml"],
        &["cargo", "-Cclient", "test"],
        &["cargo", "test", "--lockfile-path=client/Cargo.lock"],
        &["/usr/bin/env", "-i", "cargo", "test", "--manifest-path=client/Cargo.toml"],
        &["/usr/bin/env", "CARGO_HOME=/elsewhere", "cargo", "test"],
    ] {
        assert!(fixture.config(&work, args).is_err(), "{args:?}");
    }
    let args = &["cargo", "build", "--manifest-path=member/Cargo.toml"];
    for content in ["[invalid", "[package]\nworkspace = '../../outside'"] {
        fs::write(work.join("member/Cargo.toml"), content).unwrap();
        assert!(fixture.config(&work, args).is_err());
    }
}

#[test]
fn offline_cargo_rejects_links_along_manifest_lock_and_bundle_paths() {
    let fixture = Fixture::new();
    let (work, vendor) = fixture.workspaces();
    let args = &["cargo", "test", "--manifest-path=client/member/Cargo.toml"];
    for path in [
        work.join("client/member/Cargo.toml"),
        work.join("client/member"),
        work.join("client/Cargo.toml"),
        work.join("client/Cargo.lock"),
        vendor.parent().unwrap().to_owned(),
    ] {
        let saved = fixture.root.join("saved");
        fs::rename(&path, &saved).unwrap();
        symlink(&saved, &path).unwrap();
        assert!(fixture.config(&work, args).is_err(), "{path:?}");
        fs::remove_file(&path).unwrap();
        fs::rename(saved, path).unwrap();
    }
    fs::remove_file(work.join("Cargo.toml")).unwrap();
    symlink("client/Cargo.toml", work.join("Cargo.toml")).unwrap();
    assert!(fixture.config(&work, &["cargo", "test"]).is_err());
}

#[test]
fn offline_cargo_concurrent_jobs_get_private_config_for_the_same_sources() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.vendor).unwrap();
    let saved = fixture.vendor.join("package.txt");
    fs::write(&saved, "synthetic dependency").unwrap();
    // These canaries are siblings, never inputs to the private home.
    fs::write(fixture.cache.join("credentials.toml"), "synthetic token").unwrap();
    fs::write(fixture.cache.join("config.toml"), "synthetic setting").unwrap();

    let barrier = std::sync::Barrier::new(2);
    let prepare = |name| {
        let work = fixture.work(name);
        let scratch = work.join("scratch");
        fs::create_dir(&scratch).unwrap();
        barrier.wait();
        let home = configure_root(&fixture.cache, &work, &scratch).unwrap().unwrap();
        assert_eq!(home, scratch.join(".cargo"));
        assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
        let config: Table = fs::read_to_string(home.join("config.toml")).unwrap().parse().unwrap();
        let sources = &config["source"];
        assert_eq!(config.len(), 1);
        assert_eq!(sources["crates-io"]["replace-with"].as_str(), Some("vendored-sources"));
        assert_eq!(sources["vendored-sources"]["directory"].as_str(), fixture.vendor.to_str());
        let git = &sources["git+https://example.invalid/git-fixture?rev=0123456789012345678901234567890123456789"];
        assert_eq!(git["git"].as_str(), Some("https://example.invalid/git-fixture"));
        assert_eq!(git["rev"].as_str(), Some("0123456789012345678901234567890123456789"));
        assert_eq!(git["replace-with"].as_str(), Some("vendored-sources"));
        fs::write(home.join("local"), name).unwrap();
        home
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| prepare("first"));
        let second = prepare("second");
        (first.join().unwrap(), second)
    });
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(first.join("local")).unwrap(), "first");
    assert_eq!(fs::read_to_string(second.join("local")).unwrap(), "second");
    assert_eq!(fs::read_to_string(saved).unwrap(), "synthetic dependency");
}

#[test]
fn offline_cargo_missing_bundle_or_lock_uses_the_existing_launch_fallback() {
    let fixture = Fixture::new();
    let work = fixture.work("work");
    let scratch = fixture.root.join("scratch");
    fs::create_dir(&scratch).unwrap();
    assert!(configure_root(&fixture.cache, &work, &scratch).unwrap().is_none());
    fs::create_dir_all(fixture.vendor.parent().unwrap()).unwrap();
    assert!(configure_root(&fixture.cache, &work, &scratch).unwrap().is_none());
    fs::create_dir(&fixture.vendor).unwrap();
    fs::write(work.join("Cargo.lock"), format!("{LOCK}\n# modified")).unwrap();
    assert!(configure_root(&fixture.cache, &work, &scratch).unwrap().is_none());
    fs::remove_file(work.join("Cargo.lock")).unwrap();
    assert!(configure_root(&fixture.cache, &work, &scratch).unwrap().is_none());
    assert!(!scratch.join(".cargo").exists());
}

#[test]
fn offline_cargo_rejects_cache_links_and_keeps_projects_separate() {
    let fixture = Fixture::new();
    let work = fixture.work("work");
    let scratch = fixture.root.join("scratch");
    fs::create_dir_all(&fixture.vendor).unwrap();
    fs::create_dir(&scratch).unwrap();
    let other = crate::build_cache::worker_root(
        &fixture.root.join("state"), &fixture.root.join("other-repo"),
    );
    assert!(configure_root(&other, &work, &scratch).unwrap().is_none());
    fs::create_dir(&other).unwrap();
    symlink(fixture.cache.join("offline-cargo"), other.join("offline-cargo")).unwrap();
    assert_eq!(configure_root(&other, &work, &scratch).unwrap_err().kind(), io::ErrorKind::InvalidData);

    fs::remove_dir(&fixture.vendor).unwrap();
    symlink(&scratch, &fixture.vendor).unwrap();
    assert_eq!(configure_root(&fixture.cache, &work, &scratch).unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert!(!scratch.join(".cargo").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn offline_cargo_macos_configured_jobs_cannot_write_shared_sources_or_peer_output() {
    use crate::{
        Command, MacosSeatbeltRunner, Mode, Placement, RunContext, RunOutcome, Runner, Source,
        Time, Version,
    };

    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.vendor).unwrap();
    let shared_file = fixture.vendor.join("package.txt");
    fs::write(&shared_file, "dependency").unwrap();
    let runner = MacosSeatbeltRunner::default();
    assert_eq!(runner.unavailable(), None);
    let first = fixture.work("first");
    let second = fixture.work("second");
    let first_output = fixture.root.join("first-output");
    let second_output = fixture.root.join("second-output");
    fs::create_dir(&first_output).unwrap();
    fs::create_dir(&second_output).unwrap();
    let run = |work: &Path, output: &Path, peer: &Path| {
        let scratch = output.with_extension("scratch");
        let command = Command {
            argv: vec![
                "/bin/sh".into(),
                "-eu".into(),
                "-c".into(),
                r#"
                    test "$CARGO_HOME" = "$HOME/.cargo"
                    test "$CARGO_NET_OFFLINE" = true
                    test -f "$CARGO_HOME/config.toml"
                    test ! -e "$CARGO_HOME/credentials.toml"
                    test "$CARGO_TARGET_DIR" = "$1/target"
                    test "$CARGO_BUILD_BUILD_DIR" = "$CARGO_TARGET_DIR"
                    test "$(cat "$2")" = dependency
                    if (printf tampered > "$2") 2>/dev/null; then exit 1; fi
                    mkdir "$CARGO_TARGET_DIR"
                    touch "$CARGO_TARGET_DIR/ready"
                    until test -f "$3/target/ready"; do sleep 0.02; done
                    if (touch "$3/target/peer-write") 2>/dev/null; then exit 1; fi
                    touch "$CARGO_HOME/private"
                "#.into(),
                "offline-cargo-fixture".into(),
                output.to_str().unwrap().into(),
                shared_file.to_str().unwrap().into(),
                peer.to_str().unwrap().into(),
            ],
            cwd: ".".into(),
            timeout: 5_000,
            mode: Mode::Writable,
            placement: Placement::SharedBuild,
        };
        let stdout = output.join("stdout");
        let stderr = output.join("stderr");
        let outcome = runner.run_configured_test(
            RunContext {
                job: &"fixture".into(),
                input: &Version {
                    id: "snapshot".into(),
                    ws: "workspace".into(),
                    source: Source::Registered,
                    document_limits: None,
                    base_commit: None,
                    excluded_inputs: Vec::new(),
                    expires_at: Time(0),
                },
                command: &command,
                skills: &Default::default(),
                mcp: &Default::default(),
                allow_network: false,
                allow_local_connections: false,
                working_tree: work,
                cwd: work,
                scratch: &scratch,
                interruption: None,
                stdout: &stdout,
                stderr: &stderr,
                stop: &Default::default(),
            },
            output,
            &fixture.cache.join("target"),
        );
        assert_eq!(outcome, RunOutcome::Exit(0), "{:?}", fs::read_to_string(stderr));
        assert!(!scratch.exists());
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| run(&first, &first_output, &second_output));
        run(&second, &second_output, &first_output);
        first.join().unwrap();
    });
    assert_eq!(fs::read_to_string(shared_file).unwrap(), "dependency");
}
