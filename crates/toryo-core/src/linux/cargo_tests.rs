use super::rust;
use crate::build_copies::{build_env, BuildCopies, BuildCopy, LATEX};
use crate::StopToken;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use std::fs::{self, File};
use std::mem::MaybeUninit;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;

fn checked_output(command: &mut Command) -> String {
    let result = command.output().unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(
        result.status.success(),
        "{command:?}: {}\n{stdout}",
        String::from_utf8_lossy(&result.stderr),
    );
    stdout
}

fn artifacts(
    copy: &BuildCopy<'_>,
    root: &Path,
    directory: &str,
    args: &[&str],
) -> Vec<serde_json::Value> {
    let work = root.join("work");
    copy.record_source(&work).unwrap();
    let wrapper = root.join(rust::workspace_wrapper(&copy.path.join("output"), &work).unwrap());
    if !wrapper.exists() {
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        symlink("/usr/bin/env", &wrapper).unwrap();
    }
    checked_output(
        Command::new(env!("CARGO"))
            .args(["test", "--frozen", "--message-format=json"])
            .args(args)
            .env("CARGO_HOME", root.join("cargo-home"))
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .env(rust::WORKSPACE_WRAPPER, wrapper)
            .envs(build_env(&root.join("target"), &work.join(LATEX)))
            .current_dir(work.join(directory)),
    )
    .lines()
    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
    .filter(|message| message["reason"] == "compiler-artifact")
    .collect()
}

// Model two copies made before the first Cargo invocation gets the build lock.
// Renaming each to the same path stands in for the sandbox's /workspace mount.
#[test]
fn configured_cargo_embeds_the_catalog_from_each_source_copy() {
    let temp = tempfile::tempdir().unwrap();
    let copies = BuildCopies::open(temp.path()).unwrap();
    let copy = copies
        .acquire(&StopToken::default(), &temp.path().join("wait.log"))
        .unwrap()
        .unwrap();
    let root = &copy.path;
    let work = root.join("work");
    for (name, key) in [("first", "alpha"), ("second", "bravo")] {
        let source = root.join(name);
        let package = source.join("crates/probe");
        fs::create_dir_all(package.join("src")).unwrap();
        fs::create_dir_all(source.join("locales/en")).unwrap();
        let info = "name = \"catalog-probe\"\nversion = \"0.0.0\"\n";
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\n{info}edition = \"2021\"\n"),
        )
        .unwrap();
        fs::write(
            package.join("Cargo.lock"),
            format!("version = 3\n\n[[package]]\n{info}"),
        )
        .unwrap();
        fs::write(
            package.join("build.rs"),
            include_str!("../../../fuzukue-i18n/build.rs"),
        )
        .unwrap();
        fs::write(
            package.join("src/lib.rs"),
            r#"
            include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));
            #[test]
            fn embedded_matches_usage() {
                let usage = std::fs::read_to_string("../../usage.rs").unwrap();
                assert_eq!(RESOURCES[0].1[0], format!("{usage} = Text\n"));
            }
            "#,
        )
        .unwrap();
        fs::write(source.join("usage.rs"), key).unwrap();
        fs::write(
            source.join("locales/en/example.ftl"),
            format!("{key} = Text\n"),
        )
        .unwrap();
        for path in ["locales/en/example.ftl", "locales/en", "locales"] {
            File::open(source.join(path))
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH)
                .unwrap();
        }
    }

    let run = |name: &str| {
        let source = root.join(name);
        fs::rename(&source, &work).unwrap();
        let results = artifacts(&copy, root, "crates/probe", &["--lib"]);
        fs::rename(&work, &source).unwrap();
        results
            .iter()
            .find_map(|message| message["executable"].as_str().map(str::to_owned))
            .expect("test executable")
    };
    let first = run("first");
    assert_ne!(first, run("second"), "a pending test must not be replaced");
    assert_eq!(first, run("first"));
}

#[test]
fn rustdoc_keeps_its_workspace_rlib_while_another_copy_builds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("build-copies.toml"), "estimated_output_bytes = 1\n").unwrap();
    let copies = BuildCopies::open(root).unwrap();
    let acquire = || {
        copies
            .acquire(&StopToken::default(), &root.join("wait.log"))
            .unwrap()
            .unwrap()
    };
    let pending = acquire();
    let other = acquire();
    // Separate build leases, identical /workspace and /build/target paths.
    let work = root.join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(work.join("api/src")).unwrap();
    let api = "name = \"probe-api\"\nversion = \"0.0.0\"\n";
    let app = "name = \"probe-app\"\nversion = \"0.0.0\"\n";
    fs::write(
        work.join("api/Cargo.toml"),
        format!("[package]\n{api}edition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(
        work.join("Cargo.toml"),
        format!(
            "[workspace]\nmembers = [\"api\"]\n[package]\n{app}edition = \"2021\"\n\
             [dependencies]\nprobe-api = {{ path = \"api\" }}\n"
        ),
    )
    .unwrap();
    fs::write(
        work.join("Cargo.lock"),
        format!("version = 3\n[[package]]\n{api}[[package]]\n{app}dependencies = [\"probe-api\"]\n"),
    )
    .unwrap();

    let build = |copy: &BuildCopy<'_>, symbol: &str| {
        fs::write(work.join("api/src/lib.rs"), format!("pub struct {symbol};")).unwrap();
        let source = format!(
            "//! ```\n//! use probe_api::{symbol};\n//! ```\npub use probe_api::{symbol};\n"
        );
        fs::write(work.join("src/lib.rs"), &source).unwrap();
        let results = artifacts(copy, root, ".", &["--workspace", "--no-run"]);
        let rlib = results
            .iter()
            .filter(|message| message["target"]["name"] == "probe_api")
            .flat_map(|message| message["filenames"].as_array().unwrap())
            .filter_map(|name| name.as_str())
            .find(|path| path.ends_with(".rlib"))
            .expect("workspace dependency rlib");
        (source, rlib.to_owned())
    };

    // Cargo releases its build lock before running doctests. Use A's original
    // --extern path after B compiles, without giving Cargo a chance to repair A.
    let (source, first) = build(&pending, "First");
    // Even a brief unlink followed by recreation can break a pending doctest.
    // Record events across the rebuilds without racing them with a polling loop.
    let events = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).unwrap();
    let path = Path::new(&first);
    inotify::add_watch(
        &events,
        path.parent().unwrap(),
        WatchFlags::DELETE | WatchFlags::MOVED_FROM | WatchFlags::MOVED_TO | WatchFlags::MODIFY,
    )
    .unwrap();
    let (_, identical) = build(&other, "First");
    let (_, second) = build(&other, "Other");
    let mut buffer = [MaybeUninit::uninit(); 4096];
    let mut reader = inotify::Reader::new(events, &mut buffer);
    loop {
        let event = match reader.next() {
            Err(rustix::io::Errno::WOULDBLOCK) => break,
            entry => entry.unwrap(),
        };
        let name = event.file_name().unwrap().to_bytes();
        assert_ne!(
            name,
            path.file_name().unwrap().as_encoded_bytes(),
            "{first}: {:?}",
            event.events()
        );
    }
    assert_ne!(first, identical);
    fs::write(work.join("src/lib.rs"), source).unwrap();
    let stdout = checked_output(
        Command::new("rustdoc")
            .args(["--edition=2021", "--test", "src/lib.rs", "--extern"])
            .arg(format!("probe_api={first}"))
            .current_dir(work),
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
    assert_ne!(first, second);
}
