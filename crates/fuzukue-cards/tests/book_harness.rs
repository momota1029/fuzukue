use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

use serde_json::Value;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

fn copy_layout(from: &str, to: &Path) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(from);
    for entry in WalkDir::new(&from) {
        let entry = entry.unwrap();
        let dest = to.join(entry.path().strip_prefix(&from).unwrap());
        if entry.file_type().is_dir() {
            fs::create_dir_all(dest).unwrap();
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn cli(root: &Path, args: &[&str]) -> Output {
    let start = Instant::now();
    let result = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .env("PATH", "")
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    eprintln!(
        "{} took {:.3} ms",
        args.join(" "),
        start.elapsed().as_secs_f64() * 1000.0
    );
    result
}

fn ok(root: &Path, args: &[&str]) -> Vec<u8> {
    let result = cli(root, args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn json(root: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&ok(root, args)).unwrap()
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    WalkDir::new(root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            (
                entry.path().strip_prefix(root).unwrap().to_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn template_layout_keeps_course_keys_order_and_markdown_parts() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("template"));
    let before = snapshot(root);
    let structure = json(root, &["book", "structure", "template"]);
    let section = &structure["sections"][0];
    assert_eq!(section["key"], "s1-第1章-章の題");
    assert_eq!(
        section["cards"],
        serde_json::json!(["ch1-intro", "ch1-def-example", "ch1-thm-example"])
    );
    assert!(structure["layout"]["sections"][0]["items"][1]["subsection"].is_string());
    let key = section["key"].as_str().unwrap();
    let excerpt = json(root, &["book", "excerpt", "template", "--section", key]);
    assert_eq!(&excerpt["section"], section);
    let card = &excerpt["cards"][2];
    assert_eq!(card["citation"], "books/original.pdf#15 Theorem 1.4");
    assert_eq!(card["manuscript_ranges"], serde_json::json!([]));
    assert_eq!(card["parts"][0]["first_line"], 11);
    assert_eq!(card["parts"][1]["part"], "proof");
    assert!(!card.to_string().contains("詰まったところ"));
    assert_eq!(before, snapshot(root));
}

#[test]
fn imported_excerpt_tracks_card_bytes_and_manuscript_drift() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("tests/fixtures/latex-book", &root.join("original"));
    ok(
        root,
        &["import-latex", "original/main.tex", "deck", "--no-verify"],
    );
    let layout = json(root, &["book", "structure", "deck"]);
    let sections = layout["layout"]["sections"].as_array().unwrap();
    assert!(sections.iter().any(|s| s["level"] == "chapter"));
    assert!(sections
        .iter()
        .flat_map(|s| s["items"].as_array().unwrap())
        .any(|item| item["proof"] == "thm-sample"));
    let before = snapshot(root);
    let args = ["book", "excerpt", "deck", "--card", "thm-sample"];
    let excerpt = json(root, &args);
    assert_eq!(excerpt["source_base"], "original");
    let card = &excerpt["cards"][0];
    for (index, name) in ["statement", "proof"].into_iter().enumerate() {
        let part = &card["parts"][index];
        let path = format!("deck/cards/thm-sample/{name}.tex");
        assert_eq!(part["path"], path);
        assert_eq!(part["text"], fs::read_to_string(root.join(path)).unwrap());
        assert_eq!(part["first_line"], 1);
        let text = part["text"].as_str().unwrap();
        assert_eq!(part["last_line"], text.split_inclusive('\n').count());
        assert_eq!(part["sha256"], format!("{:x}", Sha256::digest(text)));
    }
    let ranges = card["manuscript_ranges"].as_array().unwrap();
    assert!(!ranges.is_empty() && ranges.iter().all(|range| range["status"] == "matched"));
    assert!(ranges.iter().any(|range| range["origin"] == "proof"));
    assert_eq!(json(root, &["book", "sync", "deck"])["ok"], true);
    assert_eq!(before, snapshot(root));

    let statement = root.join("deck/cards/thm-sample/statement.tex");
    let local_edit = format!(
        "{}\n% Local comment\n",
        card["parts"][0]["text"].as_str().unwrap()
    );
    fs::write(statement, &local_edit).unwrap();
    let local = json(root, &args);
    assert_eq!(local["cards"][0]["parts"][0]["text"], local_edit);
    assert_ne!(
        local["cards"][0]["parts"][0]["sha256"],
        card["parts"][0]["sha256"]
    );
    assert_eq!(
        local["cards"][0]["manuscript_ranges"],
        card["manuscript_ranges"]
    );

    let path = root.join("original/chapters/sections/details.tex");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("1+1=2.", "2+2=4."),
    )
    .unwrap();
    let edited = snapshot(root);
    let drifted = json(root, &args);
    assert_eq!(drifted["cards"][0]["parts"], local["cards"][0]["parts"]);
    assert!(drifted["cards"][0]["manuscript_ranges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|range| range["origin"] == "statement" && range["status"] == "changed"));
    let sync = cli(root, &["book", "sync", "deck"]);
    assert_eq!(sync.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&sync.stdout).unwrap();
    assert!(report["stale_cards"]["thm-sample"].is_array());
    assert_eq!(edited, snapshot(root));
}

#[test]
fn folder_excerpt_writes_fresh_output_and_protects_edits() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("examples/lab/books/concentration-notes", &root.join("book"));
    let before = snapshot(root);
    let args = [
        "book",
        "excerpt",
        "book",
        "--card",
        "ch1-prop-median-vs-mean",
    ];
    let expected = ok(root, &args);
    let mut save = args.to_vec();
    save.extend(["--out", "excerpt.json"]);
    ok(root, &save);
    assert_eq!(fs::read(root.join("excerpt.json")).unwrap(), expected);
    fs::write(root.join("excerpt.json"), "Edited draft and comments").unwrap();
    assert!(!cli(root, &save).status.success());
    assert_eq!(
        fs::read_to_string(root.join("excerpt.json")).unwrap(),
        "Edited draft and comments"
    );
    fs::remove_file(root.join("excerpt.json")).unwrap();
    assert_eq!(before, snapshot(root));
    assert!(!cli(
        root,
        &[
            "book",
            "excerpt",
            "book",
            "--card",
            "unknown",
            "--out",
            "missing.json"
        ]
    )
    .status
    .success());
    assert!(!root.join("missing.json").exists());
}

#[test]
fn course_outline_uses_saved_order_and_preserves_the_ledger() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let lecture = root.join("lecture");
    fs::create_dir_all(lecture.join("cards")).unwrap();
    fs::write(
        lecture.join("deck.toml"),
        "kind = 'notes'\ntitle = 'Synthetic lecture'\n",
    )
    .unwrap();
    fs::write(
        lecture.join("course.toml"),
        r#"# Keep this ledger comment.
schema = 1
book = "book"
[[section]]
key = "start"
title = "Opening"
status = "written"
cards = ["lec-start.2", "lec-start"]
[[section]]
key = "next"
title = "In progress"
status = "writing"
"#,
    )
    .unwrap();
    for id in ["lec-start", "lec-start.2"] {
        fs::write(
            lecture.join(format!("cards/{id}.md")),
            format!("---\nid: {id}\nfrom: book#start\n---\nDraft.\n<!-- Keep this comment. -->\n"),
        )
        .unwrap();
    }
    fs::write(
        lecture.join("structure.yaml"),
        "# Hand-edited outline\nsections: []\n",
    )
    .unwrap();
    let before = snapshot(root);
    let bytes = ok(root, &["book", "course-structure", "lecture"]);
    let outline: serde_yaml::Value = serde_yaml::from_slice(&bytes).unwrap();
    let sections = outline["sections"].as_sequence().unwrap();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0]["key"].as_str(), Some("start"));
    assert_eq!(sections[0]["items"][0].as_str(), Some("lec-start.2"));
    assert_eq!(sections[0]["items"][1].as_str(), Some("lec-start"));
    assert!(!cli(
        root,
        &[
            "book",
            "course-structure",
            "lecture",
            "--out",
            "lecture/structure.yaml"
        ]
    )
    .status
    .success());
    assert_eq!(before, snapshot(root));
    fs::remove_file(lecture.join("cards/lec-start.2.md")).unwrap();
    assert!(!cli(
        root,
        &[
            "book",
            "course-structure",
            "lecture",
            "--out",
            "invalid.yaml"
        ]
    )
    .status
    .success());
    assert!(!root.join("invalid.yaml").exists());
}

#[cfg(unix)]
#[test]
fn excerpt_rejects_escaping_outputs_and_existing_symlinks() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let outside = tempfile::tempdir_in(".").unwrap();
    fs::write(outside.path().join("comments"), "Keep external comments").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
    std::os::unix::fs::symlink(root.join("book/structure.yaml"), root.join("existing")).unwrap();
    for path in [
        "escape/comments",
        "escape/new.json",
        "existing",
        "../new.json",
    ] {
        assert!(!cli(
            root,
            &[
                "book",
                "excerpt",
                "book",
                "--card",
                "ch1-intro",
                "--out",
                path
            ]
        )
        .status
        .success());
    }
    assert!(!outside.path().join("new.json").exists());
    assert_eq!(
        fs::read_to_string(outside.path().join("comments")).unwrap(),
        "Keep external comments"
    );
}
