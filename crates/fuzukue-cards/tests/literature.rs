use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const NOTES: &[u8] = b"private notes\r\n";
const FILE: &str = "references/fixture/notes.txt";
const LEDGER: &str = "references/ledger.toml";
const PLAN: &str = r#"
schema = 1
[libraries]
main = "."
[[items]]
library = "main"
item = "survey"
criteria = "対照群あり"
consumers = ["method:one", "writing:two"]
"#;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn library(root: &Path, name: &str, notes: &[u8], terms: &str) {
    fs::create_dir_all(root.join("references/fixture")).unwrap();
    fs::write(root.join(FILE), notes).unwrap();
    let ledger = format!(
        r#"[[entries]]
key = "survey"
title = "Private working title"
kind = "paper"
reason = "internal/project"
status = "acquired"
[entries.acquired]
file = "{FILE}"
sha256 = "{}"
date = "2026-11-20"
source = "https://example.org/{name}"
{terms}
"#,
        digest(notes)
    );
    fs::write(root.join(LEDGER), ledger).unwrap();
}

fn decision(library: &str, outcome: &str) -> String {
    format!(
        r#"
[[decisions]]
library = "{library}"
item = "survey"
decision = "{outcome}"
evidence_sha256 = "{}"
criteria_sha256 = "{}"
"#,
        digest(NOTES),
        digest("対照群あり".as_bytes())
    )
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .arg("--root")
        .arg(root)
        .arg("literature")
        .args(args)
        .output()
        .unwrap()
}

fn report(root: &Path, args: &[&str]) -> Value {
    let output = run(root, args);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn cannot_cite(root: &Path, library: &str) {
    let output = run(root, &["cite", "plan.toml", library, "survey"]);
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{output:?}"
    );
}

#[test]
fn documented_lab_selection_matches_the_acquired_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lab");
    let plan = "references/selection.toml";
    let review = report(&root, &["check", plan, "--review-only"]);
    assert_eq!(review["items"], json!([]));
    assert_eq!(
        report(&root, &["cite", plan, "lab", "concentration-notes"]),
        json!({"source":"https://example.org/concentration","license":"CC0-1.0"})
    );
}

#[test]
fn identical_evidence_in_two_libraries_keeps_separate_decisions_and_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(
        root,
        "a",
        NOTES,
        "license = 'CC0-1.0'\nterms_url = 'https://example.org/terms'",
    );
    library(&root.join("other"), "b", NOTES, "");
    let plan = PLAN.replace("[libraries]", "[libraries]\nother = 'other'")
        + "[[items]]\nlibrary = 'other'\nitem = 'survey'\ncriteria = '対照群あり'\n"
        + &decision("other", "exclude")
        + &decision("main", "include");
    fs::write(root.join("plan.toml"), &plan).unwrap();
    let ledger = fs::read(root.join(LEDGER)).unwrap();
    let check = report(root, &["check", "plan.toml"]);
    let rows = check["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["library"], "main");
    assert_eq!(rows[0]["item"], "survey");
    assert_eq!(rows[0]["consumers"], json!(["method:one", "writing:two"]));
    assert_eq!(rows[0]["decision"], "include");
    assert_eq!(rows[0]["reasons"], json!([]));
    assert_eq!(rows[0]["evidence_sha256"], digest(NOTES));
    assert_eq!(rows[0]["criteria_sha256"], digest("対照群あり".as_bytes()));
    assert_eq!(rows[1]["library"], "other");
    assert_eq!(rows[1]["decision"], "exclude");
    cannot_cite(root, "other");
    assert_eq!(
        report(root, &["cite", "plan.toml", "main", "survey"]),
        json!({"source":"https://example.org/a","license":"CC0-1.0","terms_url":"https://example.org/terms"})
    );
    assert_eq!(fs::read_to_string(root.join("plan.toml")).unwrap(), plan);
    assert_eq!(fs::read(root.join(LEDGER)).unwrap(), ledger);
    assert_eq!(fs::read(root.join(FILE)).unwrap(), NOTES);
    fs::write(root.join("plan.toml"), plan.replace("exclude", "include")).unwrap();
    assert_eq!(
        report(root, &["cite", "plan.toml", "other", "survey"]),
        json!({"source":"https://example.org/b"})
    );
}

#[test]
fn changes_and_missing_inputs_require_review_before_citation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, "a", NOTES, "");
    let plan = format!("{PLAN}{}", decision("main", "include"));
    let review = |text: &str, reason: &str| {
        fs::write(root.join("plan.toml"), text).unwrap();
        let check = report(root, &["check", "plan.toml"]);
        let row = &check["items"][0];
        assert_eq!(row.get("decision"), Some(&Value::Null));
        assert_eq!(row["reasons"], json!([reason]));
        cannot_cite(root, "main");
    };
    review(PLAN, "no_decision");
    review(
        plan.split_once("evidence_sha256").unwrap().0,
        "missing_basis",
    );
    review(
        &plan.replace("対照群あり", "対照群なし"),
        "criteria_changed",
    );
    fs::remove_file(root.join(FILE)).unwrap();
    review(&plan, "evidence_unavailable");
    fs::write(root.join(FILE), b"private notes\n").unwrap();
    review(&plan, "ledger_mismatch");
    library(root, "a", b"private notes\n", "");
    review(&plan, "evidence_changed");
}

#[test]
fn review_only_lists_consumers_of_changed_items_and_all_detected_causes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, "a", b"new edition", "");
    library(&root.join("other"), "b", NOTES, "");
    let plan = PLAN
        .replace("[libraries]", "[libraries]\nother = 'other'")
        .replace("対照群あり", "対照群あり、追跡1年以上")
        + "[[items]]\nlibrary = 'other'\nitem = 'survey'\ncriteria = '対照群あり'\n"
        + &decision("other", "exclude")
        + &decision("main", "include");
    fs::write(root.join("plan.toml"), plan).unwrap();
    let check = report(root, &["check", "plan.toml", "--review-only"]);
    let rows = check["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["library"], "main");
    assert_eq!(rows[0]["consumers"], json!(["method:one", "writing:two"]));
    assert_eq!(
        rows[0]["reasons"],
        json!(["evidence_changed", "criteria_changed"])
    );
}

#[test]
fn unavailable_library_never_falls_back_to_the_same_key_in_another_library() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, "a", NOTES, "");
    let plan = PLAN.replace("[libraries]", "[libraries]\nother = 'other'")
        + "[[items]]\nlibrary = 'other'\nitem = 'survey'\ncriteria = '対照群あり'\n"
        + &decision("main", "include")
        + &decision("other", "include");
    fs::write(root.join("plan.toml"), plan).unwrap();
    let missing = || {
        let check = report(root, &["check", "plan.toml"]);
        assert_eq!(check["items"][0]["decision"], "include");
        assert_eq!(
            check["items"][1]["reasons"],
            json!(["evidence_unavailable"])
        );
        assert_eq!(check["items"][1]["evidence_sha256"], Value::Null);
        cannot_cite(root, "other");
    };
    missing();
    library(&root.join("other"), "b", NOTES, "");
    let ledger = root.join("other").join(LEDGER);
    let pending = fs::read_to_string(&ledger)
        .unwrap()
        .replace("status = \"acquired\"", "status = \"pending\"");
    fs::write(ledger, pending).unwrap();
    missing();
}

#[test]
fn malformed_or_ambiguous_inputs_fail_without_partial_reports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, "a", NOTES, "");
    let plan = format!("{PLAN}{}", decision("main", "include"));
    let ledger = fs::read_to_string(root.join(LEDGER)).unwrap();
    let invalid = |text: &str| {
        fs::write(root.join("plan.toml"), text).unwrap();
        let output = run(root, &["check", "plan.toml"]);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private note"));
        cannot_cite(root, "main");
    };
    invalid(&plan.replace("schema = 1", "schema = 2"));
    invalid(&plan.replace("対照群あり", " "));
    invalid(&plan.replace(&digest(NOTES), "broken"));
    invalid(&format!("{plan}{}", decision("main", "exclude")));
    invalid(&format!(
        "{plan}[[items]]\nlibrary='main'\nitem='survey'\ncriteria='other'"
    ));
    fs::write(root.join(LEDGER), format!("{ledger}\n{ledger}")).unwrap();
    invalid(&plan);
    fs::write(root.join(LEDGER), "title = 'private note").unwrap();
    invalid(&plan);
    assert_eq!(
        fs::read_to_string(root.join(LEDGER)).unwrap(),
        "title = 'private note"
    );
}

#[test]
fn local_or_transient_links_are_not_exported_as_citations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("plan.toml"),
        format!("{PLAN}{}", decision("main", "include")),
    )
    .unwrap();
    library(root, "a", NOTES, "");
    let ledger = fs::read_to_string(root.join(LEDGER)).unwrap();
    for source in [
        "",
        "file:///private.pdf",
        "https://example.org/download?temporary=1",
        "references/paper.pdf",
    ] {
        fs::write(
            root.join(LEDGER),
            ledger.replace("https://example.org/a", source),
        )
        .unwrap();
        cannot_cite(root, "main");
    }
    library(root, "a", NOTES, "terms_url = 'file:///terms'");
    cannot_cite(root, "main");
}

#[test]
fn cannot_verify_files_outside_the_library_even_with_matching_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    library(&root, "a", NOTES, "");
    fs::write(dir.path().join("private.txt"), NOTES).unwrap();
    let plan = format!("{PLAN}{}", decision("main", "include"));
    fs::write(root.join("plan.toml"), &plan).unwrap();
    let ledger = fs::read_to_string(root.join(LEDGER)).unwrap();
    fs::write(root.join(LEDGER), ledger.replace(FILE, "../private.txt")).unwrap();
    cannot_cite(&root, "main");
    #[cfg(unix)]
    {
        fs::write(root.join(LEDGER), ledger).unwrap();
        fs::remove_file(root.join(FILE)).unwrap();
        std::os::unix::fs::symlink(dir.path().join("private.txt"), root.join(FILE)).unwrap();
        cannot_cite(&root, "main");
    }
}
