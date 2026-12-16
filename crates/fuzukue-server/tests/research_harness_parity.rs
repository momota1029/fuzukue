#![cfg(unix)]
//! Differential fixtures captured from the bundled Python CLIs at 62dc075.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Fixtures {
    suites: BTreeMap<String, BTreeMap<String, Option<String>>>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    suite: String,
    argv: Vec<String>,
    expected: Expected,
    cwd: Option<String>,
    stderr_mode: Option<String>,
    yaml_file: Option<String>,
    #[serde(default)]
    dirs: Vec<String>,
    #[serde(default)]
    overrides: BTreeMap<String, Option<String>>,
    #[serde(default)]
    remove: Vec<String>,
    error_hint: Option<String>,
}

#[derive(Deserialize)]
struct Expected {
    status: i32,
    stdout: String,
    stderr: String,
    #[serde(default)]
    sha256: BTreeMap<String, String>,
    yaml: Option<Value>,
}

#[test]
fn native_research_harness_matches_python_fixtures() {
    let fixtures: Fixtures = serde_json::from_str(include_str!("fixtures/research-harness-parity.json")).unwrap();
    for case in fixtures.cases {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut files = fixtures.suites[&case.suite].clone();
        files.extend(case.overrides);
        for name in &case.remove {
            files.remove(name);
        }
        for (name, contents) in &files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, fixture_bytes(contents)).unwrap();
        }
        let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .arg("research-harness")
            .args(&case.argv)
            .current_dir(root.join(case.cwd.as_deref().unwrap_or(".")))
            .env("PATH", "")
            .output()
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        let stdout = normalized(&root, output.stdout);
        let stderr = normalized(&root, output.stderr);
        assert_eq!(output.status.code(), Some(case.expected.status), "{}\nstdout: {stdout}\nstderr: {stderr}", case.name);
        assert_eq!(stdout, case.expected.stdout, "{} stdout", case.name);

        match case.stderr_mode.as_deref() {
            Some("usage") => assert!(stderr.starts_with("Usage: fuzukue-server research-harness "), "{}: {stderr}", case.name),
            Some("exception") => {
                let hint = case.error_hint.as_deref().expect("native diagnostic assertion");
                assert!(stderr.contains(hint), "{}: {stderr}", case.name);
            }
            Some("writing-prefix") => assert_eq!(
                stderr, case.expected.stderr.replace("cards.py init", "fuzukue-server research-harness writing init")
            ),
            None => assert_eq!(stderr, case.expected.stderr, "{} stderr", case.name),
            mode => panic!("{}: unexpected stderr mode {mode:?}", case.name),
        }

        for (name, hash) in &case.expected.sha256 {
            let bytes = fs::read(root.join(name)).unwrap_or_else(|error| panic!("{} missing {name}: {error}", case.name));
            assert_eq!(format!("{:x}", Sha256::digest(&bytes)), *hash, "{}: {name}", case.name);
        }
        for name in &case.dirs {
            assert!(root.join(name).is_dir(), "{} missing {name}", case.name);
        }
        if let Some(name) = case.yaml_file {
            let bytes = fs::read(root.join(&name)).unwrap();
            let yaml: Value = serde_yaml::from_slice(&bytes).unwrap();
            assert_eq!(Some(yaml), case.expected.yaml, "{}: {name}", case.name);
        }

        if case.expected.status != 0 || case.name == "method-new-reuse" {
            for (name, contents) in &files {
                assert_eq!(fs::read(root.join(name)).unwrap(), fixture_bytes(contents), "{} modified {name}", case.name);
            }
        }
    }
}

fn fixture_bytes(text: &Option<String>) -> &[u8] {
    text.as_deref().map(str::as_bytes).unwrap_or(b"\xff")
}

fn normalized(root: &Path, bytes: Vec<u8>) -> String {
    let text = String::from_utf8(bytes).unwrap().replace(&*root.to_string_lossy(), "<ROOT>");
    if cfg!(windows) {
        text.replace("\\\\?\\", "").replace('\\', "/")
    } else {
        text
    }
}

#[test]
fn comment_layer_copy_never_overwrites_existing_notes_or_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "<body>Original manuscript</body>\n";
    let notes = "<body>Reviewer notes <!-- unresolved --></body>\n";
    fs::write(root.join("page.html"), source).unwrap();
    fs::write(root.join("notes.html"), notes).unwrap();
    for dest in ["notes.html", "page.html"] {
        let result = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .args(["research-harness", "comment-layer", "page.html", "--out", dest])
            .env("PATH", "")
            .current_dir(root)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(root.join("notes.html")).unwrap(), notes);
        assert_eq!(fs::read_to_string(root.join("page.html")).unwrap(), source);
    }
}
