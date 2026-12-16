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

#[test]
fn read_only_pool_route_keeps_proof_links_and_omits_review_sections() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let book = root.join("legacy");
    fs::create_dir_all(book.join("pool/analysis")).unwrap();
    fs::create_dir_all(book.join("route/intro")).unwrap();
    fs::write(book.join("route/intro/route.yaml"), "sections:\n- key: limits\n  title: Limits\n  items: [{card: bound, proof: later}, {subsection: Proofs}, proof-bound, {proof_of: bound}]\n").unwrap();
    fs::write(book.join("pool/analysis/bound.md"), "---\r\nid: bound\r\nkind: theorem\r\nsources: [{id: sample, page: 5}]\r\n---\r\n## 本文\r\n\r\nA bound.\r\n## メモ\r\n<!-- unresolved review -->\r\n").unwrap();
    fs::write(book.join("pool/analysis/proof-bound.md"), "---\nid: proof-bound\nkind: proof\nproves: bound\n---\n## 証明\nBy induction.\n## Review\nreview notes\n").unwrap();
    let before = snapshot(root);
    let structure = json(root, &["book", "structure", "legacy", "--route", "intro"]);
    assert_eq!(
        structure["sections"][0]["cards"],
        serde_json::json!(["bound", "proof-bound"])
    );
    assert_eq!(
        structure["layout"]["sections"][0]["items"][0]["proof"],
        "later"
    );
    let result = json(
        root,
        &[
            "book",
            "excerpt",
            "legacy",
            "--route",
            "intro",
            "--section",
            "limits",
        ],
    );
    let cards = &result["cards"];
    assert_eq!(result["route"], "intro");
    assert_eq!(cards[0]["sources"][0]["page"], 5);
    assert_eq!(cards[0]["parts"][0]["first_line"], 8);
    assert_eq!(cards[0]["parts"][0]["text"], "A bound.");
    assert_eq!(cards[1]["proves"], "bound");
    assert_eq!(cards[1]["parts"][0]["part"], "proof");
    assert_eq!(cards[1]["parts"][0]["text"], "By induction.");
    assert!(!result.to_string().contains("review"));
    for route in ["../intro", "other", ""] {
        assert!(
            !cli(root, &["book", "structure", "legacy", "--route", route])
                .status
                .success()
        );
    }
    assert_eq!(snapshot(root), before);
}

#[test]
fn old_outline_uses_card_ids_and_protects_existing_structure_output() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let path = "book/structure.yaml";
    fs::write(root.join(path), "sections:\n- key: delayed\n  title: Later proofs\n  items: [{proof_of: ch1-thm-example}, {card: ch1-def-example, proof: omit}]\n").unwrap();
    let data = json(root, &["book", "excerpt", "book", "--section", "delayed"]);
    assert_eq!(data["cards"][0]["id"], "ch1-thm-example");
    assert_eq!(data["cards"][1]["id"], "ch1-def-example");
    let outline = ok(root, &["book", "structure", "book"]);
    ok(
        root,
        &["book", "structure", "book", "--out", "outline.json"],
    );
    assert_eq!(fs::read(root.join("outline.json")).unwrap(), outline);
    let before = snapshot(root);
    assert!(!cli(root, &["book", "structure", "book", "--out", path])
        .status
        .success());
    assert_eq!(snapshot(root), before);
}

#[test]
fn included_routes_expand_once_and_resolve_aliases_without_changing_ownership() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let book = root.join("legacy");
    for (route, includes, items) in [
        ("base", "[]", "[old, theorem]"),
        ("left", "[base]", "[bridge]"),
        ("right", "[base]", "[{proof_of: old}]"),
        ("main", "[left, right]", "[{card: old, proof: later}]"),
    ] {
        let folder = book.join("route").join(route);
        fs::create_dir_all(folder.join("cards")).unwrap();
        fs::write(folder.join("route.yaml"), format!(
            "# Preserve outline comments\nincludes: {includes}\nsections:\n- key: start\n  title: {route}\n  items: {items}\n"
        )).unwrap();
    }
    fs::create_dir_all(book.join("pool")).unwrap();
    fs::write(book.join("pool/theorem.md"), "---\nid: theorem\nkind: theorem\naliases: [old]\nowner_route: base  # keep\n---\n## 本文\nStatement.\n## Review\nNot part of an excerpt.\n").unwrap();
    fs::write(
        book.join("route/left/cards/bridge.md"),
        "---\nid: bridge\nkind: bridge\n---\n## 本文\nBridge.\n",
    )
    .unwrap();
    fs::create_dir_all(book.join("route/wrapper")).unwrap();
    fs::write(book.join("route/wrapper/route.yaml"), "includes: [main]\n").unwrap();
    let original = snapshot(root);
    let layout = json(root, &["book", "structure", "legacy", "--route", "main"]);
    assert_eq!(
        layout["route_order"],
        serde_json::json!(["base", "left", "right", "main"])
    );
    let wrapper = json(root, &["book", "structure", "legacy", "--route", "wrapper"]);
    assert_eq!(wrapper["sections"], layout["sections"]);
    assert_eq!(layout["layout"]["sections"][0]["items"][0]["card"], "old");
    assert_eq!(
        layout["sections"][0]["cards"],
        serde_json::json!(["theorem"])
    );
    assert_eq!(
        layout["sections"][2]["cards"],
        serde_json::json!(["theorem"])
    );
    assert_eq!(layout["sections"][3]["key"], "start-4");
    let excerpt = [
        "book", "excerpt", "legacy", "--route", "main", "--card", "old",
    ];
    let card = &json(root, &excerpt)["cards"][0];
    assert_eq!(card["id"], "theorem");
    assert_eq!(card["aliases"], serde_json::json!(["old"]));
    assert_eq!(card["owner_route"], "base");
    assert_eq!(card["parts"][0]["text"], "Statement.");
    let section = json(
        root,
        &[
            "book",
            "excerpt",
            "legacy",
            "--route",
            "main",
            "--section",
            "start-2",
        ],
    );
    assert_eq!(
        section["cards"][0]["parts"][0]["path"],
        "legacy/route/left/cards/bridge.md"
    );
    for args in [
        &[
            "book",
            "structure",
            "legacy",
            "--route",
            "main",
            "--out",
            "legacy/route/main/route.yaml",
        ][..],
        &[
            "book", "excerpt", "legacy", "--route", "main", "--card", "old", "--owner", "main",
        ],
        &["book", "sync", "legacy", "--route", "main"],
    ] {
        assert!(!cli(root, args).status.success());
    }
    assert_eq!(snapshot(root), original);
}

#[test]
fn ambiguous_aliases_invalid_includes_and_cycles_fail_before_export() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let book = root.join("legacy");
    fs::create_dir_all(book.join("route/main")).unwrap();
    fs::create_dir_all(book.join("pool")).unwrap();
    fs::write(
        book.join("pool/a.md"),
        "---\nid: a\naliases: [old]\n---\nOriginal\n",
    )
    .unwrap();
    for (includes, alias) in [
        ("[main]", "other"),
        ("[missing]", "other"),
        ("[../outside]", "other"),
        ("oops", "other"),
        ("[]", "old"),
        ("[]", "a"),
    ] {
        fs::write(
            book.join("route/main/route.yaml"),
            format!("includes: {includes}\nsections: []\n"),
        )
        .unwrap();
        fs::write(
            book.join("pool/b.md"),
            format!("---\nid: b\naliases: [{alias}]\n---\nOther\n"),
        )
        .unwrap();
        let before = snapshot(root);
        let result = cli(
            root,
            &[
                "book",
                "excerpt",
                "legacy",
                "--route",
                "main",
                "--card",
                "old",
                "--out",
                "result.json",
            ],
        );
        assert!(!result.status.success(), "{includes} {alias}");
        assert_eq!(snapshot(root), before);
    }
}

#[test]
fn imported_pool_edit_is_revision_checked_and_preserves_reviews_and_proof_owner() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let old = root.join("old");
    for name in ["first", "second"] {
        let route = old.join("route").join(name);
        fs::create_dir_all(route.join("card")).unwrap();
        fs::write(
            route.join("route.yaml"),
            "# Review comment\nsections:\n- id: chapter\n  title: Title\n  items: [lemma, glue]\n",
        )
        .unwrap();
    }
    // The legacy fingerprint is SHA256("A2\nunclassified\nbody:Original result.")[:8].
    fs::write(
        old.join("route/first/card/glue.md"),
        "---\nid: glue\nkind: B1\nanchors: {lemma: 6d7710f7}\n---\n## 本文\nBridge\n",
    )
    .unwrap();
    fs::create_dir_all(old.join("pool/math")).unwrap();
    let path = old.join("pool/math/lemma.md");
    let original="---\nid: lemma\nkind: A2\nvariant: unclassified\nlegacy: true\naliases: [lem:orig]\nowner_route: first  # keep\n---\n## 本文\n\nOriginal result.\n\n## Review\nDo not overwrite.\n".replace('\n',"\r\n");
    fs::write(&path, &original).unwrap();
    let proof = old.join("pool/math/proof-lemma.md");
    fs::write(&proof,"---\nid: proof-lemma\nkind: A3\nlegacy: true\nowner: true\nproves: lemma\n---\n## 本文\nProof.\n").unwrap();
    let proof_before = fs::read(&proof).unwrap();
    let inspect = [
        "book", "excerpt", "old", "--route", "first", "--card", "lem:orig",
    ];
    let result = json(root, &inspect);
    let revision = result["cards"][0]["revision"].as_str().unwrap();
    assert_eq!(
        revision,
        format!("{:x}", Sha256::digest(original.as_bytes()))
    );
    let check = ["book", "sync", "old", "--route", "first"];
    assert_eq!(json(root, &check)["fingerprints"]["lemma"], "6d7710f7");
    let copy = [
        "book",
        "save",
        "old",
        "--route",
        "first",
        "--out",
        "copy.yaml",
    ];
    ok(root, &copy);
    assert!(!cli(root, &copy).status.success());
    assert_eq!(
        fs::read(old.join("route/first/route.yaml")).unwrap(),
        fs::read(root.join("copy.yaml")).unwrap()
    );
    let change = |owner: &str| {
        cli(
            root,
            &[
                "book",
                "set-owner",
                "old",
                "--route",
                "first",
                "--card",
                "lemma",
                "--revision",
                revision,
                "--owner",
                owner,
            ],
        )
    };
    assert!(!change("../escape").status.success());
    assert!(change("second").status.success());
    assert!(!change("first").status.success());
    let next = original.replace("owner_route: first", "owner_route: second");
    assert_eq!(fs::read_to_string(&path).unwrap(), next);
    let result = json(root, &inspect);
    let current = result["cards"][0]["revision"].as_str().unwrap();
    let save = |rev: &str| {
        cli(
            root,
            &[
                "book",
                "save",
                "old",
                "--route",
                "first",
                "--card",
                "lemma",
                "--revision",
                rev,
                "--from",
                "draft.txt",
            ],
        )
    };
    fs::write(root.join("draft.txt"), "## Review\nReplace").unwrap();
    assert!(!save(current).status.success());
    fs::write(root.join("draft.txt"), "Revised\nresult.\n").unwrap();
    assert!(!save(revision).status.success());
    assert!(save(current).status.success());
    assert!(!save(current).status.success());
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        next.replace("Original result.", "Revised\r\nresult.")
    );
    assert_eq!(fs::read(proof).unwrap(), proof_before);
    let sync = cli(root, &check);
    assert!(!sync.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&sync.stdout).unwrap()["findings"][0]["status"],
        "stale"
    );
    #[cfg(unix)]
    {
        let result = json(root, &inspect);
        let current = result["cards"][0]["revision"].as_str().unwrap();
        fs::hard_link(&path, root.join("review.md")).unwrap();
        assert!(!save(current).status.success());
    }
}

fn lesson_book(root: &Path) {
    let deck = root.join("legacy");
    fs::create_dir_all(deck.join("route/intro")).unwrap();
    fs::create_dir_all(deck.join("pool")).unwrap();
    fs::write(deck.join("route/intro/route.yaml"), "sections:\n- key: main\n  items: [proof, old-id, demo]\n- key: basics\n  items: [def, other]\n").unwrap();
    for (id, fields, body) in [
        (
            "claim",
            "kind: A2\naliases: [old-id]\nrequires: [old-def]",
            "## 仮定\nInput.\n## 結論\nResult.\n## 量化子\nAll.",
        ),
        (
            "proof",
            "kind: A3\nproves: old-id\nrequires: [demo]",
            "## Plan\nPlan.\n## Proof technique\nPrivate.\n## Steps\nBy [by: old-def].",
        ),
        (
            "demo",
            "kind: A4\nillustrates: claim",
            "## 設定\nExample.\n## 確認\nWorks.",
        ),
        (
            "def",
            "kind: A1\naliases: [old-def]",
            "## Definition\nDefinition.",
        ),
        (
            "other",
            "kind: A6",
            "## 規約\nConvention.\n## 適用範囲\nScope.",
        ),
    ] {
        fs::write(deck.join(format!("pool/{id}.md")), format!("---\nid: {id}\ntitle: {id}\n{fields}\n---\n{body}\n## Review\nPrivate. [[secret]]\n")).unwrap();
    }
}

#[test]
fn focused_lesson_orders_dependencies_and_pins_decisions_without_review_credit() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    lesson_book(root);
    let args = [
        "book",
        "plan-lesson",
        "legacy",
        "--route",
        "intro",
        "--goal",
        "old-id",
    ];
    let before = snapshot(root);
    let candidate = json(root, &args);
    assert_eq!(candidate["goals"], serde_json::json!(["claim"]));
    assert_eq!(
        candidate["order"],
        serde_json::json!(["demo", "def", "claim", "proof"])
    );
    assert_eq!(
        candidate["core"],
        serde_json::json!(["demo", "claim", "proof"])
    );
    assert_eq!(candidate["boundary"]["def"]["claim"][0], "requires");
    assert_eq!(candidate["boundary"]["def"]["proof"][0], "by");
    assert_eq!(candidate["status"], "candidate");
    let run = |extra: &[&str]| cli(root, &[args.as_slice(), extra].concat());
    let included: Value = serde_json::from_slice(&run(&["--include", "old-def"]).stdout).unwrap();
    assert_eq!(included["core"], candidate["order"]);
    assert_eq!(included["boundary"], serde_json::json!({}));
    for pair in [
        ["--goal", "claim"],
        ["--include", "other"],
        ["--goal", "missing"],
        ["--include", "claim"],
    ] {
        assert!(!run(&pair).status.success());
    }
    assert_eq!(before, snapshot(root));
    let decisions = r#"{"level":"standalone","outcome":"Know the result","bridges":{"def":{"mode":"assume","text":"Definition","check":"State it"}}}"#;
    let file = root.join("choices.json");
    fs::write(&file, decisions).unwrap();
    assert!(!run(&["--decisions", "choices.json"]).status.success());
    fs::write(&file, decisions.replace("standalone", "assumed")).unwrap();
    assert!(run(&["--decisions", "choices.json", "--out", "plan.json"])
        .status
        .success());
    let verify = ["--decisions", "choices.json", "--verify", "plan.json"];
    assert!(run(&verify).status.success());
    let path = root.join("legacy/pool/def.md");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("Definition.", "New definition."),
    )
    .unwrap();
    assert!(!run(&verify).status.success());
}

#[test]
fn preflight_and_split_preserve_public_ranges_and_diff_only_reading_content() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    lesson_book(root);
    let snapshot_before = snapshot(&root.join("legacy"));
    let prior = json(root, &["book", "preflight", "legacy", "--route", "intro"]);
    assert_eq!(prior["ok"], true);
    let split = [
        "book",
        "split-reader",
        "legacy",
        "--route",
        "intro",
        "--out",
        "copy",
    ];
    let summary = json(root, &split);
    assert_eq!(summary["sha256"], prior["sha256"]);
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join("copy/manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["files"].as_array().unwrap().len(), 2);
    let bytes = fs::read(root.join("copy/section-0001.json")).unwrap();
    assert_eq!(
        manifest["files"][0]["sha256"],
        format!("{:x}", Sha256::digest(&bytes))
    );
    let section: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(section["cards"][0]["parts"][1]["part"], "steps");
    assert_eq!(section["cards"][0]["parts"][1]["first_line"], 13);
    assert!(!section.to_string().contains("Private."));
    assert!(!cli(root, &split).status.success());
    assert_eq!(snapshot_before, snapshot(&root.join("legacy")));
    let compare = [
        "book",
        "compare-readers",
        "legacy",
        "--route",
        "intro",
        "--prior",
        "copy/manifest.json",
    ];
    let path = root.join("legacy/pool/claim.md");
    let change = |before: &str, after: &str| {
        fs::write(
            &path,
            fs::read_to_string(&path).unwrap().replace(before, after),
        )
        .unwrap()
    };
    change("Private.", "Other review.");
    assert_eq!(json(root, &compare)["changed"], serde_json::json!([]));
    change("Result.", "New result.");
    assert_eq!(
        json(root, &compare)["changed"],
        serde_json::json!(["claim"])
    );
    let outline = root.join("legacy/route/intro/route.yaml");
    fs::write(
        &outline,
        fs::read_to_string(&outline)
            .unwrap()
            .replace("def, other", "other, def"),
    )
    .unwrap();
    assert_eq!(
        json(root, &compare)["moved"],
        serde_json::json!(["def", "other"])
    );
    change("old-def", "unplaced");
    let failure = cli(root, &["book", "preflight", "legacy", "--route", "intro"]);
    assert_eq!(failure.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failure.stdout).contains("unplaced"));
    assert!(!cli(root, &compare).status.success());
    change("unplaced", "proof");
    let cycle = cli(
        root,
        &[
            "book",
            "plan-lesson",
            "legacy",
            "--route",
            "intro",
            "--goal",
            "old-id",
        ],
    );
    assert!(!cycle.status.success());
    assert!(String::from_utf8_lossy(&cycle.stderr).contains("cyclic prerequisites"));
}

#[test]
fn blank_inline_proof_needs_a_placed_proof_before_splitting() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    lesson_book(root);
    let route = root.join("legacy/route/intro/route.yaml");
    let claim = root.join("legacy/pool/claim.md");
    let blank =
        "---\nid: claim\nkind: A2\naliases: [old-id]\n---\n## 本文\nResult.\n## 証明\n   \n";
    fs::write(&route, "sections:\n- key: main\n  items: [claim]\n").unwrap();
    fs::write(&claim, blank).unwrap();
    let preflight = ["book", "preflight", "legacy", "--route", "intro"];
    let result = cli(root, &preflight);
    assert_eq!(result.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["findings"]["claim"][0], "no proof in reader");
    let split = [
        "book",
        "split-reader",
        "legacy",
        "--route",
        "intro",
        "--out",
        "copy",
    ];
    assert!(!cli(root, &split).status.success());
    assert!(!root.join("copy").exists());
    fs::write(&claim, format!("{blank}By definition.\n")).unwrap();
    assert_eq!(json(root, &preflight)["ok"], true);
    fs::write(&claim, blank).unwrap();
    fs::write(
        &route,
        "sections:\n- key: main\n  items: [def, claim, demo, proof]\n",
    )
    .unwrap();
    assert_eq!(json(root, &preflight)["ok"], true);
}

#[test]
fn native_lesson_uses_requires_and_explicit_card_references() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let plan = json(
        root,
        &["book", "plan-lesson", "book", "--goal", "ch1-thm-example"],
    );
    assert_eq!(
        plan["order"],
        serde_json::json!(["ch1-def-example", "ch1-thm-example"])
    );
    assert_eq!(
        plan["boundary"]["ch1-def-example"]["ch1-thm-example"],
        serde_json::json!(["ref", "requires"])
    );
    let saved = ["book", "preflight", "book", "--out", "before.json"];
    ok(root, &saved);
    assert!(!cli(root, &saved).status.success());
    let comparison = json(
        root,
        &["book", "compare-readers", "book", "--prior", "before.json"],
    );
    assert_eq!(comparison["sha256"], comparison["prior"]);
}

#[test]
fn truth_tables_check_all_rows_aliases_and_explicit_witnesses() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let path = root.join("book/cards/expl/ch1-intro.md");
    let text = r#"---
id: ch1-intro
---
## Statement
\begin{array}{cc|cc}
p&q&p\to q&\neg(p\land q)\\\hline
T&T&T&F\\
T&F&F&T\\
F&T&T&T\\
F&F&\mathrm{T}&T
\end{array}
\begin{array}{c|c}
p&A\\
T&F
\end{array}
## Notes
\begin{array}{unsupported}
"#;
    fs::write(&path, text).unwrap();
    fs::write(root.join("aliases.json"), r#"{"2":{"A":"¬p"}}"#).unwrap();
    let args = [
        "book",
        "check-truth-tables",
        "book",
        "--card",
        "ch1-intro",
        "--count",
        "2",
        "--aliases",
        "aliases.json",
        "--witness",
        "2=F",
    ];
    let before = snapshot(root);
    let result = json(root, &args);
    assert_eq!(result["tables"][0]["rows"], 4);
    assert_eq!(result["tables"][0]["outputs"], 8);
    assert_eq!(result["tables"][1]["witness"], "F");
    assert!(!cli(root, &args[..9]).status.success());
    assert_eq!(before, snapshot(root));
    for (from, to) in [
        ("T&T&T&F", "T&T&F&F"),
        ("T&F&F&T", "T&T&T&F"),
        ("T&F&F&T", ""),
        ("p\\to q", "p→q→p"),
        ("T&F\n", "T&T\n"),
    ] {
        fs::write(&path, text.replace(from, to)).unwrap();
        assert!(!cli(root, &args).status.success(), "{from} -> {to}");
    }
}

#[test]
fn fitch_scope_and_named_rows_round_trip_without_overwriting() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    copy_layout("templates/book", &root.join("book"));
    let rel = "book/cards/expl/ch1-intro.md";
    let path = root.join(rel);
    let sample = r#"---
id: ch1-intro
---
## Statement
1. $\mid\;A$　追加仮定（AS） [[fxc-nd-scope]]
2. $\mid\;A$　1行に再掲（R） [[fxc-nd-reiteration]]
3. $\mid\;A$　2行に再掲（R） [[fxc-nd-reiteration]]
4. $A\to A$　1–3行に条件文の導入（→I） [[fxc-nd-if-intro]]
"#
    .replace('\n', "\r\n");
    fs::write(&path, &sample).unwrap();
    let args = ["book", "check-fitch", "book", "--card", "ch1-intro"];
    let result = json(root, &args);
    assert_eq!(result["lines"], 4);
    assert_eq!(result["rule_uses"]["R"], 2);
    for (from, to) in [
        ("1–3", "1–2"),
        ("1–3", "1–4"),
        ("→I", "→E"),
        ("1行", "3行"),
        (r"A\to A", r"B\to A"),
        (" [[fxc-nd-if-intro]]", ""),
    ] {
        fs::write(&path, sample.replace(from, to)).unwrap();
        assert!(!cli(root, &args).status.success(), "{from}");
    }
    fs::write(
        &path,
        format!("{sample}5. $A$　2行に再掲（R） [[fxc-nd-reiteration]]\n"),
    )
    .unwrap();
    assert!(!cli(root, &args).status.success());
    fs::write(&path, &sample).unwrap();
    let freeze = ["book", "fitch-labels", "freeze", rel, "--out", "draft.md"];
    ok(root, &freeze);
    assert!(!cli(root, &freeze).status.success());
    let named = fs::read_to_string(root.join("draft.md")).unwrap();
    let key = format!(
        "{:x}",
        Sha256::digest(r"$\mid\;A$　 [[fxc-nd-reiteration]]".as_bytes())
    );
    assert!(named.contains(&format!("@{{l-{}-2}}", &key[..10])));
    let expand = ["book", "fitch-labels", "expand", "draft.md"];
    assert_eq!(ok(root, &expand), sample.as_bytes());
    fs::write(root.join("draft.md"), named.replace("@{", "@{missing-")).unwrap();
    assert!(!cli(root, &expand).status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), sample);
}

#[test]
fn fitch_first_order_quantifiers_equality_and_arbitrary_names() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let path = root.join("proof.md");
    fs::write(root.join("ids.txt"), "proof\n").unwrap();
    let args = ["book", "check-fitch", ".", "--ids", "ids.txt", "--fol"];
    let text = r#"1. $\forall x (P(x)\to Q)$　前提（PR） [[fxc-nd-proof]]
2. $\exists x P(x)$　前提（PR） [[fxc-nd-proof]]
3. $\mid\;P(a)$　追加仮定（AS） [[fxc-nd-scope]]
4. $\mid\;P(a)\to Q$　1行に全称除去（∀E） [[fxc-pr-36-all-elim]]
5. $\mid\;Q$　4、3行に条件文の除去（→E） [[fxc-nd-if-elim]]
6. $Q$　2、3–5行に存在除去（∃E） [[fxc-pr-36-exists-elim]]

1. $R(a,b)$　前提（PR） [[fxc-nd-proof]]
2. $b=a$　前提（PR） [[fxc-nd-proof]]
3. $R(a,a)$　2、1行に同一性除去（=E） [[fxc-pr-39-id-elim]]
4. $\exists x R(x,x)$　3行に存在導入（∃I） [[fxc-pr-36-exists-intro]]
5. $c=c$　同一性導入（=I） [[fxc-pr-39-id-intro]]
6. $\forall y (y=y)$　5行に全称導入（∀I） [[fxc-pr-36-all-intro]]

1. $\neg\forall x P(x)$　前提（PR） [[fxc-nd-proof]]
2. $\exists x\neg P(x)$　1行に量化子変換（CQ） [[fxc-pr-38-cq]]
"#;
    fs::write(&path, text).unwrap();
    let report = json(root, &args);
    assert_eq!(report["groups"], 3);
    assert_eq!(report["lines"], 14);
    assert!(!cli(root, &args[..5]).status.success());
    for (from, to) in [
        ("Q", "Q(a)"),
        ("c=c", "a=a"),
        ("P(a)", "P(y)"),
        ("R(a,a)", "R(a,c)"),
        ("R(a,a)", "R(a,b)"),
        ("R(x,x)", "R(x,b)"),
        ("P(a)", "P(a,b)"),
        (r"\exists x\neg", r"\forall x\neg"),
        ("P(a)", "P(f(a))"),
        ("3–5", "3–4"),
    ] {
        fs::write(&path, text.replace(from, to)).unwrap();
        assert!(!cli(root, &args).status.success(), "{from} -> {to}");
    }
}

#[test]
fn fitch_rule_sets_and_exceptions_must_be_explicit() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    fs::write(
        root.join("proof.md"),
        r#"1. $\neg(A\lor B)$　前提（PR） [[fxc-nd-proof]]
2. $\neg A\land\neg B$　1行にド・モルガンの規則（DeM） [[fxc-dr-dem]]
3. $\mid\;A$　追加仮定（AS） [[fxc-nd-scope]]
4. $C$　候補は3行に再掲（R） [[fxc-nd-reiteration]]
"#,
    )
    .unwrap();
    fs::write(root.join("ids.txt"), "proof").unwrap();
    let args = [
        "book",
        "check-fitch",
        ".",
        "--ids",
        "ids.txt",
        "--additional",
        "--partial",
        "proof",
        "--candidate",
        "proof",
    ];
    let report = json(root, &args);
    assert_eq!(report["lines"], 3);
    assert_eq!(report["excluded_candidate_lines"], 1);
    for end in [5, 6, 8] {
        assert!(!cli(root, &args[..end]).status.success());
    }
    for bad in ["proof proof", "../proof", "unknown", ""] {
        fs::write(root.join("ids.txt"), bad).unwrap();
        assert!(!cli(root, &args).status.success());
    }
}

#[test]
fn pinned_citations_deduplicate_physical_pages_across_routes() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    lesson_book(root);
    let p = root.join("legacy/pool/def.md");
    let input = fs::read_to_string(&p).unwrap();
    let source="kind: A1\nsources:\n- {src: demo, loc: '§A 印刷 1–2 頁、PDF 5–6 頁'}\n- {src: demo, loc: '§A 印刷 2 頁、PDF 6 頁'}";
    fs::write(&p, input.replace("kind: A1", source)).unwrap();
    let pdf = b"%PDF-1.4\nexample";
    let hash = format!("{:x}", Sha256::digest(pdf));
    fs::write(root.join("sample.pdf"), pdf).unwrap();
    fs::write(
        root.join("works.json"),
        serde_json::json!({"demo":{"path":"sample.pdf","sha256":hash,"roman_sections":["A"]}})
            .to_string(),
    )
    .unwrap();
    let preflight = || json(root, &["book", "preflight", "legacy", "--route", "intro"]);
    let first = preflight();
    let args = [
        "book",
        "reader-progress",
        "legacy",
        "--route",
        "intro",
        "--expected",
        first["sha256"].as_str().unwrap(),
        "--works",
        "works.json",
    ];
    let report = json(root, &args);
    assert_eq!(report["sources"][&hash]["pages"]["6"], "ii");
    assert_eq!(report["cited"], 2);
    assert_eq!(report["additional"], 2);
    let prior = serde_json::to_vec(&report).unwrap();
    let digest = format!("{:x}", Sha256::digest(&prior));
    fs::write(root.join("prior.json"), &prior).unwrap();
    let with_prior = [args.as_slice(), &["--prior", "prior.json", &digest]].concat();
    let second = json(root, &with_prior);
    assert_eq!(second["prior"], 2);
    assert_eq!(second["additional"], 0);
    fs::write(root.join("prior.json"), b"{}").unwrap();
    assert!(!cli(root, &with_prior).status.success());
    fs::write(root.join("sample.pdf"), b"changed").unwrap();
    assert!(!cli(root, &args).status.success());
    fs::write(root.join("sample.pdf"), pdf).unwrap();
    fs::write(&p, input.replace("kind: A1", &source.replace("5–6", "5–7"))).unwrap();
    assert!(!cli(root, &args).status.success());
    let next = preflight();
    let mut updated = args;
    updated[6] = next["sha256"].as_str().unwrap();
    assert!(!cli(root, &updated).status.success());
}

#[test]
fn split_pinned_reader_keeps_math_bundle_and_relocates_only_known_links() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let library = " ".repeat(1_000_001);
    let src = format!(
        r##"<html><head><title>Example</title></head><body><main>
<h2 id="chapter-one">Start</h2><h3 id="sec-a">A</h3><a href="#sec-%62">B</a>
<h3 id="sec-b">B</h3><a href="#chapter-one">A</a><a href="#sec-b">B</a>
</main><script>{library}</script><script>if (!target || navigation?.type === 'back_forward') return;</script></body></html>"##
    );
    let path = root.join("book.html");
    fs::write(&path, &src).unwrap();
    let hash = format!("{:x}", Sha256::digest(src.as_bytes()));
    let args = [
        "book",
        "split-html",
        "book.html",
        "--expected",
        &hash,
        "--out",
        "out",
    ];
    let broken = src.replace("#sec-%62", "#absent");
    fs::write(&path, &broken).unwrap();
    assert!(!cli(root, &args).status.success());
    let bad = format!("{:x}", Sha256::digest(broken.as_bytes()));
    let mut unknown = args;
    unknown[4] = &bad;
    assert!(!cli(root, &unknown).status.success());
    assert!(!root.join("out").exists());
    fs::write(&path, &src).unwrap();
    let report = json(root, &args);
    assert_eq!(report["targets"], 3);
    assert_eq!(report["sections"].as_array().unwrap().len(), 2);
    let page = |file: &str| fs::read_to_string(root.join("out").join(file)).unwrap();
    assert!(page("index.html").contains("href=\"section-02.html#sec-%62\""));
    assert!(page("section-02.html").contains("href=\"index.html#chapter-one\""));
    assert!(page("section-02.html").contains("href=\"#sec-b\""));
    assert_eq!(page("mathjax-local.js"), library);
    assert!(!cli(root, &args).status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), src);
}

#[test]
fn tex_mirror_selects_by_start_and_verifies_proof_and_solution_versions() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let tex = r"\section{Sketch}
\begin{definition}\label{def:x} X.\end{definition}
\begin{lemma*}[Bound]\label{lem:b}
Positive \% result. % ignore \end{lemma*}
\end{lemma*}
\index{result}
\begin{proof}
\begin{proof}sub\end{proof}
By induction.
\end{proof}
Prose outside cards.
\begin{exercise}\label{exer:t} Try it.\end{exercise}
\begin{proof}\label{sol:t} Done.\end{proof}
\begin{theorem}\label{thm:skip} Later.\end{theorem}";
    fs::write(root.join("text.tex"), tex).unwrap();
    fs::write(root.join("map.json"),r#"{"lem:b":{"id":"bound","aliases":["old"],"title":"Mapped","requires":["def-x","absent"]}}"#).unwrap();
    let mut import = vec![
        "book",
        "import-tex",
        "text.tex",
        "--route",
        "calc",
        "--area",
        "math",
        "--owner",
        "calc",
        "--map",
        "map.json",
        "--lines",
        "2-3",
        "--lines",
        "11-13",
    ];
    let before = snapshot(root);
    let dry = json(root, &import);
    assert_eq!(dry["written"], 0);
    assert_eq!(dry["cards_planned"], 5);
    assert_eq!(dry["lines_not_in_any_card"], 1);
    assert_eq!(
        dry["dangling_requires"],
        serde_json::json!([["proof-bound", "absent"]])
    );
    assert_eq!(snapshot(root), before);
    import.extend(["--out", "copy"]);
    let result = json(root, &import);
    assert_eq!(result["written"], 5);
    assert!(!root.join("copy/pool/math/thm-skip.md").exists());
    assert!(fs::read_to_string(root.join("copy/pool/math/bound.md"))
        .unwrap()
        .contains("owner_route: calc"));
    let proof = root.join("copy/pool/math/proof-bound.md");
    let original = fs::read_to_string(&proof).unwrap();
    assert!(original.contains("def-x") && original.contains(r"\begin{proof}sub\end{proof}"));
    let pinned = snapshot(root);
    let verify = [
        "book",
        "verify-import",
        "copy",
        "--route",
        "calc",
        "--tex",
        "text.tex",
        "--lines",
        "2-3",
        "--lines",
        "11-13",
    ];
    let ok = json(root, &verify);
    assert_eq!(ok["checked"], 5);
    assert_eq!(ok["tex_lines"], 5);
    assert_eq!(ok["lines_not_in_any_card"], 1);
    assert!(!cli(root, &import).status.success());
    assert_eq!(snapshot(root), pinned);
    fs::write(
        &proof,
        original.replace("By induction.", "By   induction. % note"),
    )
    .unwrap();
    assert!(cli(root, &verify).status.success());
    fs::write(&proof, original.replace("By induction.", "Wrong.")).unwrap();
    let drift = cli(root, &verify[..7]);
    assert!(!drift.status.success());
    let report: Value = serde_json::from_slice(&drift.stdout).unwrap();
    assert_eq!(report["changed_text"][0]["card"], "proof-bound");
    assert_eq!(report["missing_cards"][0], "thm:skip");
    assert_eq!(fs::read_to_string(root.join("text.tex")).unwrap(), tex);
}

#[test]
fn tex_mirror_rejects_unsafe_ids_bad_ranges_and_incomplete_sources() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let claim = r"\begin{axiom}\label{ax:z}A\end{axiom}";
    fs::write(root.join("t.tex"), claim).unwrap();
    fs::write(root.join("map.json"), r#"{"ax:z":{"id":"../escape"}}"#).unwrap();
    let base = [
        "book",
        "import-tex",
        "t.tex",
        "--route",
        "r",
        "--area",
        "math",
        "--out",
        "result",
    ];
    for opt in [
        ["--lines", "0-1"],
        ["--lines", "2-1"],
        ["--lines", "1-2"],
        ["--map", "map.json"],
        ["--owner", "../x"],
    ] {
        assert!(!cli(root, &[base.as_slice(), &opt].concat())
            .status
            .success());
    }
    fs::write(
        root.join("t.tex"),
        format!("{claim}\n\\begin{{proof}}unfinished"),
    )
    .unwrap();
    assert!(!cli(root, &base).status.success());
    assert!(!root.join("result").exists());
}

fn review_fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    for dir in ["old/route/r/map", "old/pool/math", "old/src"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("old/route/r/route.yaml"),
        "sections:\n- id: first\n  title: Start\n  items: [def, claim, answer]\n",
    )
    .unwrap();
    let source = "sources: [{src: src, loc: '§2 印刷 4–5 頁、PDF 8–9 頁'}]";
    for (id,fields,body) in [
        ("def","kind: A1\nsearched: {term: foo}","## 定義\nThis is a concept."),
        ("claim","kind: A2\nrequires: [def]\nsearched: {term: bar}\nstatus: drafted\nreviews: [{kind: math, result: pass, fp: abcd1234}]","## 結論\nA claim."),
        ("answer","kind: A3\nproves: claim\nowner: true\nrequires: [def]","## 段階\nBy definition [by: def]."),
    ]{
        fs::write(root.join(format!("old/pool/math/{id}.md")),format!("---\nid: {id}\n{fields}\n{source}\n---\n{body}\n")).unwrap();
    }
    fs::write(
        root.join("old/src/src.md"),
        "---\nid: src\nkind: C1\nedition: first\nsha256: abcd\n---\n## 書誌\nBook\n",
    )
    .unwrap();
    fs::write(root.join("old/route/r/map/map.md"),format!("---\nid: map\nkind: C2\nscope_audit: OUT\nadoption: not-adopted\nmaps_to: [{{card: claim, diff: fixed}}]\n{source}\n---\n## 原著との差\nNew.\n")).unwrap();
    fs::write(root.join("source.txt"),"A very different description of the material appearing in this book, with no shared words.").unwrap();
    fs::write(root.join("math.txt"), "answer claim def").unwrap();
    fs::write(root.join("mapping.txt"), "map").unwrap();
    tmp
}

#[test]
fn review_batches_bind_context_and_owner_without_granting_credit() {
    let tmp = review_fixture();
    let root = tmp.path();
    let base = [
        "book",
        "plan-review-batches",
        "old",
        "--route",
        "r",
        "--cards-file",
        "math.txt",
        "--role",
        "math",
        "--limits",
        "2",
        "4096",
        "--out",
        "packets",
    ];
    let report = json(root, &base);
    assert_eq!(report["suggested_limit"], 4096);
    assert_eq!(report["trials"][0]["fits"], false);
    assert_eq!(report["trials"][1]["counts"], serde_json::json!([3]));
    let cards = root.join("packets/packet-01/cards.md");
    let body = fs::read_to_string(&cards).unwrap();
    assert!(!body.contains("status:") && !body.contains("reviews:") && !body.contains("searched:"));
    assert!(body.find("REVIEW def").unwrap() < body.find("REVIEW claim").unwrap());
    let ledger = [
        "book",
        "review-ledger",
        "old",
        "--route",
        "r",
        "--input",
        "packets",
        "--cards-file",
        "math.txt",
    ];
    let before = snapshot(root);
    let result = json(root, &ledger);
    assert_eq!(result["approval_granted"], false);
    assert_eq!(result["history"]["claim"]["other_fingerprint"], 1);
    let exposure = json(
        root,
        &["book", "review-exposure", "packets", "--changed", "answer"],
    );
    assert_eq!(exposure["affected"], 2);
    assert!(!cli(
        root,
        &["book", "review-exposure", "packets", "--changed", "absent"]
    )
    .status
    .success());
    let trial = [
        "book",
        "trial-check",
        "old",
        "--route",
        "r",
        "--source-id",
        "src",
        "--source-text",
        "source.txt",
        "--review-input",
        "packets",
    ];
    let evidence = json(root, &trial);
    assert!(evidence["manual"].as_array().unwrap().len() >= 5);
    assert!(!cli(root, &base).status.success());
    assert_eq!(snapshot(root), before);
    let proof = root.join("old/pool/math/answer.md");
    fs::write(
        &proof,
        fs::read_to_string(&proof)
            .unwrap()
            .replace("By definition", "Changed"),
    )
    .unwrap();
    let mismatch = cli(root, &ledger);
    assert!(!mismatch.status.success());
    let changed: Value = serde_json::from_slice(&mismatch.stdout).unwrap();
    assert!(changed["changed"]["claim"].is_array());
    assert!(changed["changed"]["answer"].is_array());
    fs::write(cards, "tamper").unwrap();
    assert!(!cli(root, &["book", "review-exposure", "packets"])
        .status
        .success());
}

#[test]
fn trial_checks_every_step_citation_against_declared_premises() {
    let tmp = review_fixture();
    let root = tmp.path();
    let args = [
        "book",
        "trial-check",
        "old",
        "--route",
        "r",
        "--source-id",
        "src",
        "--source-text",
        "source.txt",
    ];
    let proof = root.join("old/pool/math/answer.md");
    let original = fs::read_to_string(&proof).unwrap();
    fs::write(
        root.join("old/pool/math/even.md"),
        "---\nid: even\nkind: A1\n---\n## Definition\nAn even integer has the form $2k$.\n",
    )
    .unwrap();
    for extra in ["even", "absent"] {
        let text = original.replace(
            "By definition [by: def].",
            &format!("$2k+2=2(k+1)$ [by: def, {extra}]."),
        );
        fs::write(&proof, text).unwrap();
        let before = snapshot(root);
        let result = cli(root, &args);
        assert!(!result.status.success());
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["checks"]["proof_citations"], false);
        assert_eq!(report["approval_granted"], false);
        assert_eq!(snapshot(root), before);
    }
    let fixed = original
        .replace("requires: [def]", "requires: [def, even]")
        .replace("By definition [by: def].", "$2k+2=2(k+1)$ [by: def, even].");
    fs::write(&proof, fixed).unwrap();
    assert_eq!(json(root, &args)["checks"]["proof_citations"], true);
}

#[test]
fn source_packets_pin_only_fields_shared_by_the_whole_selection() {
    let tmp = review_fixture();
    let root = tmp.path();
    let source_hash = "a".repeat(64);
    for (id, edition) in [("map", "first"), ("second", "revised")] {
        let text = format!("---\nid: {id}\nkind: C2\njob_scope: 偶数と奇数\nedition: {edition}\nsource_sha256: {source_hash}\nscope_audit: OUT\nadoption: not-adopted\nreason: appendix\nsources: [{{src: src, loc: p.4}}]\n---\n## 原著との差\n奇数の積を補足する。\n");
        fs::write(root.join(format!("old/route/r/map/{id}.md")), text).unwrap();
    }
    fs::write(root.join("mapping.txt"), "map second").unwrap();
    let before = snapshot(&root.join("old"));
    let report = json(
        root,
        &[
            "book",
            "plan-review-batches",
            "old",
            "--route",
            "r",
            "--cards-file",
            "mapping.txt",
            "--role",
            "source",
            "--limits",
            "4096",
            "--out",
            "output",
        ],
    );
    let packet = root.join("output/packet-01");
    let cards = fs::read_to_string(packet.join("cards.md")).unwrap();
    assert!(cards.contains("edition: first") && cards.contains("edition: revised"));
    assert!(!cards.contains("job_scope:") && !cards.contains("source_sha256:"));
    assert_eq!(report["trials"][0]["sizes"][0], cards.chars().count());
    let anchors = packet.join("anchors.md");
    let shared: Value = serde_yaml::from_str(&fs::read_to_string(&anchors).unwrap()).unwrap();
    assert_eq!(
        shared,
        serde_json::json!({"job_scope":"偶数と奇数","source_sha256":source_hash})
    );
    let ledger = [
        "book",
        "review-ledger",
        "old",
        "--route",
        "r",
        "--input",
        "output",
    ];
    assert_eq!(json(root, &ledger)["checked"], 2);
    assert_eq!(snapshot(&root.join("old")), before);
    fs::write(anchors, "job_scope: changed\n").unwrap();
    assert!(!cli(root, &ledger).status.success());
}

#[test]
fn output_reviews_pin_omissions_and_reject_stale_copies() {
    let tmp = review_fixture();
    let root = tmp.path();
    json(
        root,
        &[
            "book",
            "plan-review-batches",
            "old",
            "--route",
            "r",
            "--cards-file",
            "mapping.txt",
            "--role",
            "source",
            "--limits",
            "4096",
            "--out",
            "output",
        ],
    );
    let check = [
        "book",
        "review-ledger",
        "old",
        "--route",
        "r",
        "--input",
        "output",
    ];
    assert_eq!(json(root, &check)["checked"], 1);
    fs::create_dir(root.join("share")).unwrap();
    let raw = "---\nid: replacement\n---\n## 本文\nTest\n";
    fs::write(root.join("share/replacement.md"), raw).unwrap();
    fs::write(
        root.join("pairs.txt"),
        format!("replacement {:x}\n", Sha256::digest(raw.as_bytes())),
    )
    .unwrap();
    fs::write(root.join("plan.json"), r#"{"map":["replacement"]}"#).unwrap();
    let args = [
        "book",
        "omission-evidence",
        "output/packet-01",
        "--share",
        "share",
        "--pairs",
        "pairs.txt",
        "--plan",
        "plan.json",
        "--out",
        "supplement",
    ];
    assert_eq!(json(root, &args)["excerpts"], 1);
    assert_eq!(
        fs::read_to_string(root.join("supplement/replacement.md")).unwrap(),
        raw
    );
    assert!(!cli(root, &args).status.success());
    fs::write(root.join("share/replacement.md"), "different").unwrap();
    assert!(!cli(root, &[&args[..10], &["changed"]].concat())
        .status
        .success());
    assert!(!root.join("changed").exists());
    fs::write(root.join("output/packet-01/anchors.md"), "tamper").unwrap();
    assert!(!cli(root, &check).status.success());
}

#[test]
fn old_truth_packet_round_trips_complete_rows_and_rejects_changes() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let raw =
        "Intro\n\\mathrm{T} & \\mathrm{F} & \\mathrm{T} \\\\\n\\mathrm{F} & \\mathrm{F}\nLast";
    fs::write(root.join("cards.md"), raw).unwrap();
    fs::write(
        root.join("manifest.json"),
        serde_json::json!({"cards_sha256":format!("{:x}",Sha256::digest(raw))}).to_string(),
    )
    .unwrap();
    let cmd = ["book", "view-truth-rows", "."];
    let compact = String::from_utf8(ok(root, &cmd)).unwrap();
    assert!(compact.ends_with("Intro\n§TF§TFT \\\\\n§TF§FF\nLast"));
    fs::write(root.join("cards.md"), "new").unwrap();
    assert!(!cli(root, &cmd).status.success());
}

#[test]
fn locators_hold_ambiguous_notes_and_density_requires_exact_placement() {
    let tmp = review_fixture();
    let root = tmp.path();
    let card = root.join("old/pool/math/claim.md");
    fs::write(
        &card,
        fs::read_to_string(&card).unwrap().replace(
            "§2 印刷 4–5 頁、PDF 8–9 頁",
            "printed pp. 4–5 / PDF 8–9 (appendix)",
        ),
    )
    .unwrap();
    let report = json(root, &["book", "locator-audit", "old", "--route", "r"]);
    assert_eq!(report["counts"]["paired"], 2);
    assert_eq!(report["counts"]["held"], 1);
    assert_eq!(report["counts"]["unique"], 2);
    assert!(report["locators"]
        .as_object()
        .unwrap()
        .values()
        .any(|item| item["annotated_candidates"][0]["start"] == 4));
    fs::write(root.join("checks.json"),serde_json::json!({"reading_plan":[{"number":1,"title":"First","focus":["claim"],"placed":["def","claim","answer"],"exercises":[]}]}).to_string()).unwrap();
    let aux="\\newlabel{card:def}{{1}{1}}\n\\newlabel{card:claim}{{2}{4}}\n\\newlabel{card:answer}{{3}{8}}\n";
    fs::write(root.join("test.aux"), aux).unwrap();
    let args = [
        "book",
        "audit-density",
        "old",
        "--route",
        "r",
        "--edition",
        ".",
        "--aux",
        "test.aux",
    ];
    assert_eq!(json(root, &args)["sections"][0]["inspect"], true);
    fs::write(
        root.join("test.aux"),
        aux.replace("card:claim", "card:other"),
    )
    .unwrap();
    assert!(!cli(root, &args).status.success());
}

#[test]
fn duration_forecast_needs_comparable_checked_walks_and_timezone() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    for (key, time) in [("a", 10), ("b", 20), ("c", 40)] {
        let walked = [1366, 1024, 768, 430, 390, 360, 320]
            .map(|width| (width.to_string(), 5))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let receipt = serde_json::json!({"html_sha256":key.repeat(64),"state":"checked","html":{"cards":7,"links":6,"urls":["external"],"walked":walked},"seconds":time});
        fs::write(root.join(key), receipt.to_string()).unwrap();
    }
    let args = [
        "book",
        "estimate-walk",
        "a",
        "b",
        "c",
        "--deadline",
        "2024-03-01T00:00:15+09:00",
    ];
    let report = json(root, &args);
    assert_eq!(report["seconds"]["typical"], 30.);
    assert_eq!(
        report["start_by_high_estimate"],
        "2024-02-29T23:59:35+09:00"
    );
    assert!(!cli(root, &["book", "estimate-walk", "a", "b", "b"])
        .status
        .success());
    assert!(!cli(
        root,
        &[
            "book",
            "estimate-walk",
            "a",
            "b",
            "c",
            "--deadline",
            "2024-01-01T00:00:00"
        ]
    )
    .status
    .success());
}

fn linked_pdf(lesson: bool, links: usize) -> Vec<u8> {
    let refs = (0..links)
        .map(|i| format!("{} 0 R", i + 4))
        .collect::<Vec<_>>()
        .join(" ");
    let names = if lesson {
        ""
    } else {
        " /Names << /Dests << /Names [(dest) [3 0 R /Fit]] >> >>"
    };
    let mut bodies=vec![format!("<< /Type /Catalog /Pages 2 0 R{names} >>"),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Annots [{refs}] >>")];
    for _ in 0..links {
        bodies.push("<< /Type /Annot /Subtype /Link /Rect [20 10 40 90] /A << /S /GoToR /F (../parent/book.pdf) /D (dest) >> >>".to_owned());
    }
    let mut result = String::from("%PDF-1.4\n");
    let mut xref = String::from("0000000000 65535 f \n");
    let count = bodies.len() + 1;
    for (i, body) in bodies.iter().enumerate() {
        xref.push_str(&format!("{:010} 00000 n \n", result.len()));
        result.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }
    let offset = result.len();
    result.push_str(&format!("xref\n0 {count}\n{xref}trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n"));
    result.into_bytes()
}

#[test]
fn lesson_audit_requires_one_remote_pdf_annotation_per_html_occurrence() {
    if !Command::new("qpdf")
        .arg("--version")
        .output()
        .is_ok_and(|r| r.status.success())
    {
        return;
    }
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    for dir in ["parent", "lesson"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let parent_html = "<h2 id='x'>X</h2>";
    let pdf = linked_pdf(false, 0);
    fs::write(root.join("parent/index.html"), parent_html).unwrap();
    fs::write(root.join("parent/book.pdf"), &pdf).unwrap();
    fs::write(
        root.join("lesson/index.html"),
        "<a href='../parent/index.html#x'>claim</a>".repeat(2),
    )
    .unwrap();
    fs::write(root.join("lesson/book.pdf"), linked_pdf(true, 2)).unwrap();
    let proof = serde_json::json!({"state":"checked","html_sha256":format!("{:x}",Sha256::digest(parent_html)),"pdf_sha256":format!("{:x}",Sha256::digest(&pdf))});
    fs::write(root.join("proof.json"), proof.to_string()).unwrap();
    fs::write(
        root.join("targets.json"),
        r#"{"x":{"anchor":"x","destination":"dest","page":1}}"#,
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
            .arg("--root")
            .arg(root)
            .args([
                "book",
                "check-lesson-links",
                "lesson",
                "parent",
                "proof.json",
                "targets.json",
            ])
            .output()
            .unwrap()
    };
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["repeated"], 1);
    fs::write(root.join("lesson/book.pdf"), linked_pdf(true, 1)).unwrap();
    assert!(!run().status.success());
}

#[test]
fn checked_excerpt_is_a_closed_draft_and_refuses_modified_joined_cards() {
    let tmp = review_fixture();
    let root = tmp.path();
    // Legacy YAML 1.1 does not quote an exponent-shaped hexadecimal pin.
    // The index mapping also tests preservation of the reader field order.
    let def = root.join("old/pool/math/def.md");
    let body = fs::read_to_string(&def)
        .unwrap()
        .replace("This is a concept.", "Term 117")
        .replace("kind: A1", "kind: A1\nindex: [{term: Term, reading: term}]");
    fs::write(&def, body).unwrap();
    let map = root.join("old/route/r/map/map.md");
    let body = fs::read_to_string(&map)
        .unwrap()
        .replace("kind: C2", "kind: C2\nanchors:\n  def: 725099e2");
    fs::write(&map, body).unwrap();
    let hash = |s: &[u8]| format!("{:x}", Sha256::digest(s));
    for dir in ["bundle", "parent/final", "parent/checked/reader"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::rename(root.join("old"), root.join("bundle/book")).unwrap();
    let inventory = snapshot(&root.join("bundle/book"))
        .into_iter()
        .map(|(key, data)| (key.to_str().unwrap().replace('\\', "/"), hash(&data)))
        .collect::<BTreeMap<_, _>>();
    let mut join = serde_json::json!({"schema":1,"name":"r","lists":{},"editions":{},"files":hash(&serde_json::to_vec(&inventory).unwrap())});
    for file in ["math.txt", "source.txt", "text.txt"] {
        fs::write(root.join("bundle").join(file), "cards").unwrap();
        join["lists"][file] = hash(b"cards").into();
    }
    join["sha256"] = hash(&serde_json::to_vec(&join).unwrap()).into();
    fs::write(root.join("bundle/join.json"), join.to_string()).unwrap();
    for file in [
        "final/index.html",
        "final/main.tex",
        "checked/reader/index.html",
        "checked/reader/book.pdf",
    ] {
        fs::write(root.join("parent").join(file), b"fixed").unwrap();
    }
    let edition = "d".repeat(64);
    let stamp = hash(b"fixed");
    let proof = serde_json::json!({"edition":edition,"state":"checked","html_sha256":stamp,"pdf_sha256":stamp});
    let plan = serde_json::json!([{"id":"first","title":"Start","focus":["claim"],"placed":["def","claim","answer"],"exercises":[]}]);
    let checks = serde_json::json!({"sha256":edition,"state":"checked","files":{"index.html":stamp,"main.tex":stamp},"reading_plan":plan});
    let refs = serde_json::json!({"reading_plan":plan,"step_references":{"rows":{"answer":[["def"]]}},"works":{"src":{"title":"Book"}}});
    for (path, value) in [
        ("final/checks.json", checks),
        ("checked/proof.json", proof),
        ("references.json", refs),
    ] {
        fs::write(root.join("parent").join(path), value.to_string()).unwrap();
    }
    let args = [
        "book",
        "extract-reader",
        "parent",
        "--bundle",
        "bundle",
        "--expected",
        &edition,
        "--section",
        "first",
        "--focus-only",
        "--out",
        "draft",
    ];
    let data = json(root, &args);
    let projected_map =
        fs::read_to_string(root.join("draft/book/route/excerpt/map/map.md")).unwrap();
    let header = projected_map.split("---\n").nth(1).unwrap();
    let fields: Value = serde_yaml::from_str(header).unwrap();
    assert_eq!(fields["anchors"]["def"], "725099e2");
    assert_eq!(data["total"], 3);
    assert_eq!(data["state"], "draft");
    let claim = fs::read_to_string(root.join("draft/book/pool/excerpt/claim.md")).unwrap();
    assert!(!claim.contains("reviews:"));
    assert!(fs::read_to_string(root.join("draft/book/src/src.md"))
        .unwrap()
        .contains("## 書誌"));
    assert!(
        fs::read_to_string(root.join("draft/book/route/excerpt/map/map.md"))
            .unwrap()
            .contains("## 原著との差")
    );
    assert!(
        fs::read_to_string(root.join("draft/book/route/excerpt/route.yaml"))
            .unwrap()
            .contains("proof: omit")
    );
    json(
        root,
        &["book", "structure", "draft/book", "--route", "excerpt"],
    );
    assert!(!cli(root, &args).status.success());
    let path = root.join("parent/final/checks.json");
    let saved = fs::read_to_string(&path).unwrap();
    let mut swapped: Value = serde_json::from_str(&saved).unwrap();
    swapped["reading_plan"][0]["placed"] = serde_json::json!(["claim", "def", "answer"]);
    fs::write(&path, swapped.to_string()).unwrap();
    assert!(!cli(root, &[&args[..7], &["--catalog"]].concat())
        .status
        .success());
    fs::write(&path, saved).unwrap();
    fs::write(root.join("bundle/book/pool/math/def.md"), "changed").unwrap();
    assert!(!cli(root, &[&args[..7], &["--catalog"]].concat())
        .status
        .success());
}

#[test]
fn legacy_exercise_keeps_source_records_and_last_heading_fingerprint() {
    let tmp = review_fixture();
    let root = tmp.path();
    let file = root.join("old/pool/math/exercise.md");
    let exercise = "---\nid: exercise\nkind: A5\nfrom:\n- src: src\n  loc: page 8\n- src: src\n  loc: page 9\n---\n## 問\nOld.\n## Question\nCurrent.\n## 解答\nYes.\n";
    fs::write(&file, exercise).unwrap();
    fs::write(root.join("selection.txt"), "exercise").unwrap();
    let original = snapshot(&root.join("old"));
    ok(
        root,
        &[
            "book",
            "plan-review-batches",
            "old",
            "--route",
            "r",
            "--cards-file",
            "selection.txt",
            "--role",
            "math",
            "--limits",
            "4096",
            "--out",
            "exercise-input",
        ],
    );
    let batch = root.join("exercise-input/packet-01");
    let cards = fs::read_to_string(batch.join("cards.md")).unwrap();
    let raw = cards
        .split_once("\n---\n")
        .unwrap()
        .1
        .split_once("\n---\n")
        .unwrap()
        .0;
    let emitted: Value = serde_yaml::from_str(raw).unwrap();
    assert_eq!(
        emitted["from"],
        serde_json::json!([{"src":"src","loc":"page 8"},{"src":"src","loc":"page 9"}])
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(batch.join("manifest.json")).unwrap()).unwrap();
    let expected = format!(
        "{:x}",
        Sha256::digest(b"A5\n\nquestion:Current.\nsolution:Yes.")
    );
    assert_eq!(manifest["cards"][0]["fp"], &expected[..8]);
    let ledger = [
        "book",
        "review-ledger",
        "old",
        "--route",
        "r",
        "--input",
        "exercise-input",
    ];
    let result = json(root, &ledger);
    assert_eq!(result["ok"], true);
    assert_eq!(result["approval_granted"], false);
    assert_eq!(
        result["repeated_sections"]["exercise"],
        serde_json::json!(["question"])
    );
    assert_eq!(snapshot(&root.join("old")), original);

    // The legacy exception never permits lists on ordinary cards or invalid source records.
    assert!(fuzukue_cards::parse_card(root, &file, exercise).is_err());
    for broken in [
        exercise.replace("kind: A5", "kind: A1"),
        exercise.replace("- src: src", "- src: []"),
        exercise.replace("- src: src", "- invalid: src"),
        exercise.replace("kind: A5", "kind: A5\nrequires: oops"),
    ] {
        fs::write(&file, broken).unwrap();
        let before = snapshot(root);
        assert!(!cli(root, &ledger).status.success());
        assert_eq!(snapshot(root), before);
    }
}

#[test]
fn public_locator_digest_expands_prose_but_not_formula_or_private_fields() {
    let tmp = review_fixture();
    let root = tmp.path();
    let card = root.join("old/pool/math/answer.md");
    let expected="---\nid: answer\nkind: A3\nrequires:\n- def\nproves: claim\n---\n## 段階\n\n[用語](./def.md) $[[def]]$ （[def](./def.md)、[claim](./claim.md)）";
    let check = || {
        let report = json(root, &["book", "locator-audit", "old", "--route", "r"]);
        report["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "answer")
            .unwrap()
            .clone()
    };
    let text="---\nid: answer\nkind: A3\nproves: claim\nowner: true\nrequires: [def]\n---\n## 方針\nPrivate\n## Steps\n[[def|用語]] $[[def]]$ [by: def, claim]\n## 証明の手筋\nPrivate.\n";
    fs::write(&card, text).unwrap();
    let first = check();
    assert_eq!(
        first["public_sha256"],
        format!("{:x}", Sha256::digest(expected.as_bytes()))
    );
    fs::write(&card, text.replace("Private", "Other")).unwrap();
    let next = check();
    assert_eq!(next["public_sha256"], first["public_sha256"]);
    assert_ne!(next["file_sha256"], first["file_sha256"]);
}

#[test]
fn checked_ancestry_replays_multiple_excerpts_and_rejects_tampering() {
    checked_ancestry(false);
}

#[test]
fn inherited_maps_materialize_only_verified_ranges_and_recheck_the_donor_on_replay() {
    checked_ancestry(true);
}

fn checked_ancestry(inherit: bool) {
    use serde_json::json;
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path();
    let hash = |s: &[u8]| format!("{:x}", Sha256::digest(s));
    let pin = |value: &Value| hash(&serde_json::to_vec(value).unwrap());
    let read =
        |file: &str| serde_json::from_slice::<Value>(&fs::read(root.join(file)).unwrap()).unwrap();
    let write = |file: &str, data: &Value| fs::write(root.join(file), data.to_string()).unwrap();
    let bundle = root.join("join");
    fs::create_dir_all(bundle.join("book/route/r")).unwrap();
    fs::create_dir_all(bundle.join("book/pool/math")).unwrap();
    let outline="title: Title\nchapters: {part: {title: Part}}\nsections:\n- id: first\n  chapter: part\n  title: First\n  items: [def]\n";
    let mut def = json!({"kind":"A1","id":"def"});
    if inherit {
        def["sources"] = json!([{"src":"src","loc":"§2 印刷 4–5 頁、PDF 8–9 頁"}]);
    }
    let source = format!(
        "---\n{}---\n## 定義\nA term.\n",
        serde_yaml::to_string(&def).unwrap()
    );
    fs::write(bundle.join("book/route/r/route.yaml"), outline).unwrap();
    fs::write(bundle.join("book/pool/math/def.md"), &source).unwrap();
    let mut inventory = json!({"route/r/route.yaml":hash(outline.as_bytes()),"pool/math/def.md":hash(source.as_bytes())});
    let mut versions = json!({"def":pin(&json!([def,"## 定義\nA term.\n"]))});
    let src = "---\nid: src\nkind: C1\nedition: first\n---\n## 書誌\nBook\n";
    if inherit {
        fs::create_dir_all(bundle.join("book/src")).unwrap();
        fs::write(bundle.join("book/src/src.md"), src).unwrap();
        inventory["src/src.md"] = json!(hash(src.as_bytes()));
        versions["src"] = json!(pin(
            &json!([{"id":"src","kind":"C1","edition":"first"},"## 書誌\nBook\n"])
        ));
    }
    let mut join = json!({"schema":1,"name":"r","lists":{},"editions":{},"files":pin(&inventory)});
    for name in ["math.txt", "source.txt", "text.txt"] {
        fs::write(bundle.join(name), "def").unwrap();
        join["lists"][name] = json!(hash(b"def"));
    }
    join["versions"] = versions.clone();
    join["sha256"] = json!(pin(&join));
    write("join/join.json", &join);
    let public = hash("---\nid: def\nkind: A1\n---\n## 定義\n\nA term.".as_bytes());
    let mut cfg = json!({"reading_plan":{"chapters":[{"id":"intro","title":"Intro","sections":[{"id":"topic","title":"Topic","question":"Which?","outcome":"A term","focus":["def"],"parts":[{"from":["first"]}]}]}]},
        "step_references":{"rows":{},"pins":{"def":public}},"works":{}});
    let plan = json!([{"id":"topic","title":"Topic","question":"Which?","outcome":"A term","focus":["def"],"exercises":[],"source_sections":["first"],"placed":["def"]}]);
    let route = json!({"slug":"r","title":"Title","sections":[{"id":"first","title":"First","items":[{"card":"def"}],"chapter":{"id":"part","title":"Part","appendix":false},"origin":["r","Title"],"work_units":[],"preface":false}],"appendix":[],"strict_borrows":true,"hierarchical":true});
    let seq = json!([{"id":"def","role":"item","section":0}]);
    let detail = json!({"local":1,"inserted":0,"roots":{},"links":{},"supplements":[]});
    let material = pin(&json!([route, seq, detail, versions]));
    let donor = root.join("donor");
    let receipt = "donor/book/route/r/share/all.json";
    let mut prior = join.clone();
    let reviewed = json!({"src":"src","loc":"§2 印刷 3–6 頁、PDF 7–10 頁"});
    let decision = json!({"id":"map","kind":"C2","maps_to":[{"card":"def"}],"reviews":[{"kind":"source"}],
        "sources":[reviewed,{"src":"src","loc":"§3 印刷 7 頁、PDF 11 頁"}]});
    let write_map = |map: &Value, prior: &mut Value| {
        let text = format!(
            "---\n{}---\n## 原著との差\nNew.\n",
            serde_yaml::to_string(map).unwrap()
        );
        fs::write(donor.join("book/route/r/map/map.md"), &text).unwrap();
        let mut files = inventory.clone();
        files["route/r/map/map.md"] = json!(hash(text.as_bytes()));
        prior["files"] = json!(pin(&files));
        prior.as_object_mut().unwrap().remove("sha256");
        prior["sha256"] = json!(pin(prior));
        write("donor/join.json", prior);
    };
    if inherit {
        for (path, data) in snapshot(&bundle) {
            let target = donor.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, data).unwrap();
        }
        for dir in ["share", "map"] {
            fs::create_dir_all(donor.join("book/route/r").join(dir)).unwrap();
        }
        write(receipt, &json!({"cards":{"def":public}}));
        write_map(&decision, &mut prior);
        cfg["works"]["src"] = json!({"verify_maps":true});
        cfg["inherited_maps"] = json!([{"bundle":donor.canonicalize().unwrap(),"sha256":prior["sha256"],"cards":["def"]}]);
    }
    let edition = |name: &str, manifest: &Value, refs: &Value, reading: &Value| {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("final")).unwrap();
        fs::create_dir_all(dir.join("checked/reader")).unwrap();
        for file in [
            "final/index.html",
            "final/main.tex",
            "checked/reader/index.html",
            "checked/reader/book.pdf",
        ] {
            fs::write(dir.join(file), name).unwrap();
        }
        let stamp = hash(name.as_bytes());
        let files = json!({"index.html":stamp,"main.tex":stamp});
        let id = pin(&json!([
            manifest["material"],
            files,
            manifest["cards"],
            refs
        ]));
        write(
            &format!("{name}/final/checks.json"),
            &json!({"state":"checked","sha256":id,"reader_cards":1,"files":files,"reading_plan":reading}),
        );
        write(
            &format!("{name}/checked/proof.json"),
            &json!({"state":"checked","edition":id,"html_sha256":stamp,"pdf_sha256":stamp}),
        );
        write(&format!("{name}/references.json"), refs);
        id
    };
    let first = edition(
        "parent",
        &json!({"material":material,"cards":{"def":public}}),
        &cfg,
        &plan,
    );
    let source_before = snapshot(&bundle);
    let output = json(
        root,
        &[
            "book",
            "extract-reader",
            "parent",
            "--bundle",
            "join",
            "--expected",
            &first,
            "--section",
            "topic",
            "--out",
            "one",
        ],
    );
    assert_eq!(output["edition_verified"], true);
    assert_eq!(
        fs::read_to_string(root.join("one/pairs.txt")).unwrap(),
        format!("def {public}\n")
    );
    if inherit {
        let key = format!(
            "extract-map-{}",
            &pin(&json!([
                "map",
                decision["maps_to"],
                [],
                prior["sha256"],
                [reviewed]
            ]))[..24]
        );
        let sel = read("one/selection.json");
        assert_eq!(
            sel["mappings"][&key],
            json!({"bundle":prior["sha256"],"parent":"map","parent_only_glue":[],"targets":["def"]})
        );
        let text =
            fs::read_to_string(root.join(format!("one/book/route/excerpt/map/{key}.md"))).unwrap();
        assert!(text.contains("§2 印刷 3–6 頁"));
        assert!(!text.contains("§3") && !text.contains("reviews"));
        assert!(read("one/references.json").get("inherited_maps").is_none());
    }
    let checked = |folder: &str, name: &str| {
        let manifest = read(&format!("{folder}/selection.json"));
        let refs = read(&format!("{folder}/references.json"));
        edition(name, &manifest, &refs, &refs["reading_plan"])
    };
    let second = checked("one", "child");
    let mut args = vec![
        "book",
        "extract-reader",
        "child",
        "--bundle",
        "one",
        "--expected",
        &second,
        "--origin",
        "parent",
        "join",
        &first,
    ];
    let project = |args: &[&str], out: &str| {
        [args, &["--section", "topic", "--out", out]]
            .concat()
            .iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
    };
    let draft = |args: &[&str], out: &str| {
        let command = project(args, out);
        cli(
            root,
            &command.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    };
    assert!(!draft(&args[..7], "missing").status.success());
    assert!(!draft(&args, "parent/wrong").status.success());
    if inherit {
        assert!(!draft(&args, "donor/new").status.success());
        assert!(!donor.join("new").exists());
    }
    let result = draft(&args, "two");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let third = checked("two", "grandchild");
    args[2] = "grandchild";
    args[4] = "two";
    args[6] = &third;
    args.extend(["--origin", "child", "one", &second, "--catalog"]);
    let shown = json(root, &args);
    assert_eq!(shown["ancestors"], 2);
    assert_eq!(shown["approval_granted"], false);
    for (file, field) in [
        ("one/selection.json", "boundaries"),
        ("two/selection.json", "material"),
        ("two/selection.json", "mappings"),
        ("one/plan.json", "select"),
        ("parent/references.json", "works"),
        ("grandchild/final/checks.json", "reading_plan"),
    ] {
        let original = read(file);
        let mut changed = original.clone();
        changed[field] = json!("tampered");
        write(file, &changed);
        assert!(
            !cli(root, &args).status.success(),
            "accepted {file} {field}"
        );
        write(file, &original);
    }
    if inherit {
        let original = read(receipt);
        write(receipt, &json!({"cards":{}}));
        assert!(!cli(root, &args).status.success());
        write(receipt, &original);
        let mut changed = decision.clone();
        changed["sources"][0]["loc"] = json!("§2 印刷 3–6 頁、PDF 8–11 頁");
        write_map(&changed, &mut prior);
        assert!(!cli(root, &args).status.success());
        // Re-pin both joins and the checked parent to isolate location checks.
        cfg["inherited_maps"][0]["sha256"] = prior["sha256"].clone();
        let updated = edition(
            "repinned",
            &json!({"material":material,"cards":{"def":public}}),
            &cfg,
            &plan,
        );
        let rejected = cli(
            root,
            &[
                "book",
                "extract-reader",
                "repinned",
                "--bundle",
                "join",
                "--expected",
                &updated,
                "--catalog",
            ],
        );
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("missing verified donor location"),
            "{}",
            String::from_utf8_lossy(&rejected.stderr)
        );
    }
    assert_eq!(source_before, snapshot(&bundle));
    assert!(!root.join("parent/wrong").exists());
}
