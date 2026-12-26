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

#[derive(Clone, Copy, serde::Serialize)]
struct Metadata {
    source: Option<&'static str>,
    license: Option<&'static str>,
    terms_url: Option<&'static str>,
}

const ORIGINAL: Metadata = Metadata {
    source: Some("https://example.org/a"),
    license: None,
    terms_url: None,
};
const OTHER: Metadata = Metadata {
    source: Some("https://example.org/b"),
    ..ORIGINAL
};
const LICENSED: Metadata = Metadata {
    license: Some("CC0-1.0"),
    terms_url: Some("https://example.org/terms"),
    ..ORIGINAL
};

impl Metadata {
    fn source_hash(self) -> String {
        digest(&serde_json::to_vec(&("source-v1", self.source)).unwrap())
    }

    fn terms_hash(self) -> String {
        digest(&serde_json::to_vec(&("terms-v1", self.license, self.terms_url)).unwrap())
    }
}

fn library(root: &Path, notes: &[u8], metadata: Metadata) {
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
{}
"#,
        digest(notes),
        toml::to_string(&metadata).unwrap()
    );
    fs::write(root.join(LEDGER), ledger).unwrap();
}

fn decision(library: &str, outcome: &str, metadata: Metadata) -> String {
    format!(
        r#"
[[decisions]]
library = "{library}"
item = "survey"
decision = "{outcome}"
evidence_sha256 = "{}"
criteria_sha256 = "{}"
source_sha256 = "{}"
terms_sha256 = "{}"
"#,
        digest(NOTES),
        digest("対照群あり".as_bytes()),
        metadata.source_hash(),
        metadata.terms_hash()
    )
}

fn paired_plan(main: Metadata, other_outcome: &str) -> String {
    PLAN.replace("[libraries]", "[libraries]\nother = 'other'")
        + "[[items]]\nlibrary = 'other'\nitem = 'survey'\ncriteria = '対照群あり'\n"
        + &decision("other", other_outcome, OTHER)
        + &decision("main", "include", main)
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

fn needs_review(root: &Path, plan: &str, reason: &str) -> Value {
    fs::write(root.join("plan.toml"), plan).unwrap();
    let check = report(root, &["check", "plan.toml", "--review-only"]);
    let row = &check["items"][0];
    assert_eq!(row.get("decision"), Some(&Value::Null));
    assert_eq!(row["reasons"], json!([reason]));
    cannot_cite(root, "main");
    row.clone()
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
    library(root, NOTES, LICENSED);
    library(&root.join("other"), NOTES, OTHER);
    let plan = paired_plan(LICENSED, "exclude");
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
    assert_eq!(rows[0]["source_sha256"], LICENSED.source_hash());
    assert_eq!(rows[0]["terms_sha256"], LICENSED.terms_hash());
    assert_eq!(rows[1]["library"], "other");
    assert_eq!(rows[1]["decision"], "exclude");
    assert_eq!(rows[1]["source_sha256"], OTHER.source_hash());
    assert_eq!(rows[1]["terms_sha256"], OTHER.terms_hash());
    let text = check.to_string();
    for private in [
        "Private working title",
        "internal/project",
        "対照群あり",
        "example.org",
        "CC0-1.0",
        FILE,
    ] {
        assert!(!text.contains(private));
    }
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
    library(root, NOTES, ORIGINAL);
    let plan = format!("{PLAN}{}", decision("main", "include", ORIGINAL));
    needs_review(root, PLAN, "no_decision");
    // A schema 1 decision saved before source and terms were tracked still loads.
    for field in ["evidence_sha256", "source_sha256", "terms_sha256"] {
        needs_review(root, plan.split_once(field).unwrap().0, "missing_basis");
    }
    needs_review(
        root,
        &plan.replace("対照群あり", "対照群なし"),
        "criteria_changed",
    );
    fs::remove_file(root.join(FILE)).unwrap();
    needs_review(root, &plan, "evidence_unavailable");
    fs::write(root.join(FILE), b"private notes\n").unwrap();
    needs_review(root, &plan, "ledger_mismatch");
    library(root, b"private notes\n", ORIGINAL);
    needs_review(root, &plan, "evidence_changed");
}

#[test]
fn source_and_terms_changes_require_review_with_identical_file_and_criteria() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let review = |before: Metadata, now: Metadata, reason: &str| {
        library(root, NOTES, now);
        let plan = format!("{PLAN}{}", decision("main", "include", before));
        let row = needs_review(root, &plan, reason);
        assert_eq!(row["source_sha256"], now.source_hash());
        assert_eq!(row["terms_sha256"], now.terms_hash());
    };
    review(ORIGINAL, OTHER, "source_changed");
    let no_source = Metadata {
        source: None,
        ..ORIGINAL
    };
    review(ORIGINAL, no_source, "source_changed");
    review(no_source, ORIGINAL, "source_changed");
    for changed in [
        Metadata {
            license: Some("CC-BY-4.0"),
            ..LICENSED
        },
        Metadata {
            terms_url: Some("https://example.org/revised"),
            ..LICENSED
        },
        Metadata {
            license: None,
            ..LICENSED
        },
        Metadata {
            terms_url: None,
            ..LICENSED
        },
    ] {
        review(LICENSED, changed, "terms_changed");
        review(changed, LICENSED, "terms_changed");
    }
}

#[test]
fn title_and_acquisition_date_do_not_invalidate_selection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, NOTES, LICENSED);
    let plan = format!("{PLAN}{}", decision("main", "include", LICENSED));
    fs::write(root.join("plan.toml"), plan).unwrap();
    let before = report(root, &["check", "plan.toml"]);
    assert_eq!(before["items"][0]["decision"], "include");
    let edited = fs::read_to_string(root.join(LEDGER))
        .unwrap()
        .replace("Private working title", "Another title")
        .replace("2026-11-20", "2026-11-21");
    fs::write(root.join(LEDGER), edited).unwrap();
    assert_eq!(report(root, &["check", "plan.toml"]), before);
}

#[test]
fn review_only_lists_consumers_of_changed_items_and_all_detected_causes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, b"new edition", ORIGINAL);
    library(&root.join("other"), NOTES, OTHER);
    let plan =
        paired_plan(ORIGINAL, "exclude").replacen("対照群あり", "対照群あり、追跡1年以上", 1);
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
    library(root, NOTES, ORIGINAL);
    let plan = paired_plan(ORIGINAL, "include");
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
    library(&root.join("other"), NOTES, OTHER);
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
    library(root, NOTES, ORIGINAL);
    let plan = format!("{PLAN}{}", decision("main", "include", ORIGINAL));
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
    for hash in [digest(NOTES), ORIGINAL.source_hash(), ORIGINAL.terms_hash()] {
        invalid(&plan.replace(&hash, "broken"));
    }
    invalid(&format!("{plan}{}", decision("main", "exclude", ORIGINAL)));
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
    let invalid_link = |metadata| {
        library(root, NOTES, metadata);
        let plan = format!("{PLAN}{}", decision("main", "include", metadata));
        fs::write(root.join("plan.toml"), plan).unwrap();
        // The decision matches. A stale hash must not mask a URL validation bug.
        assert_eq!(
            report(root, &["check", "plan.toml"])["items"][0]["decision"],
            "include"
        );
        cannot_cite(root, "main");
    };
    for source in [
        "",
        "file:///private.pdf",
        "https://example.org/download?temporary=1",
        "https://@example.org/paper",
        "https://example.org/paper#temporary",
        "references/paper.pdf",
    ] {
        invalid_link(Metadata {
            source: Some(source),
            ..ORIGINAL
        });
    }
    invalid_link(Metadata {
        source: None,
        ..ORIGINAL
    });
    invalid_link(Metadata {
        terms_url: Some("file:///terms"),
        ..ORIGINAL
    });
}

#[test]
fn cannot_verify_files_outside_the_library_even_with_matching_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    library(&root, NOTES, ORIGINAL);
    fs::write(dir.path().join("private.txt"), NOTES).unwrap();
    let plan = format!("{PLAN}{}", decision("main", "include", ORIGINAL));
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

#[test]
fn decision_prints_a_reusable_record_only_for_the_reviewed_edition() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    library(root, NOTES, LICENSED);
    let plan = root.join("plan.toml");
    fs::write(&plan, PLAN).unwrap();
    let check = report(root, &["check", "plan.toml"]);
    let id = check["items"][0]["review_id"].as_str().unwrap();
    let decide = |choice: &str| {
        run(
            root,
            &["decision", "plan.toml", "main", "survey", choice, id],
        )
    };
    for choice in ["include", "exclude"] {
        let out = decide(choice);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read_to_string(&plan).unwrap(), PLAN);
        let entry = String::from_utf8(out.stdout).unwrap();
        assert!(!entry.contains("https:") && !entry.contains("CC0") && !entry.contains("対照群"));
        fs::write(&plan, format!("{PLAN}{entry}")).unwrap();
        let current = report(root, &["check", "plan.toml"]);
        assert_eq!(current["items"][0]["decision"], choice);
        fs::write(&plan, PLAN).unwrap();
    }

    let reject = || {
        let out = decide("include");
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    };
    fs::write(&plan, PLAN.replace("対照群あり", "対照群なし")).unwrap();
    reject();
    fs::write(&plan, PLAN).unwrap();
    library(root, NOTES, ORIGINAL);
    reject();
    library(root, b"different", LICENSED);
    reject();
    fs::remove_file(root.join(FILE)).unwrap();
    reject();
    assert_eq!(
        report(root, &["check", "plan.toml"])["items"][0]["review_id"],
        Value::Null
    );
}
