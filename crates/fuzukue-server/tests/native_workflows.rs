#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn invoke(root: &Path, args: &[&str], input: &str, success: bool) -> String {
    let mut proc = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .arg("research-harness")
        .args(args)
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    proc.stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = proc.wait_with_output().unwrap();
    assert_eq!(output.status.success(), success, "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn ok(root: &Path, args: &[&str]) -> String {
    invoke(root, args, "", true)
}

fn put(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn small_worker_guides_are_bundled_and_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let launcher = root.join("my launcher");
    fs::write(&launcher, "").unwrap();
    let args = [
        "export-worker-skills",
        "workers",
        "--launcher",
        launcher.to_str().unwrap(),
    ];
    ok(&root, &args);
    invoke(&root, &args, "", false);
    for family in ["method", "writing", "slide", "book", "literature"] {
        let path = root.join(format!("workers/{family}-harness"));
        let file = fs::read_to_string(path.join("SKILL.md")).unwrap();
        assert!(
            file.len() < 2048
                && file.contains("my launcher")
                && file.contains(&format!("guide {family}"))
        );
        assert_eq!(path.read_dir().unwrap().count(), 1);
        assert!(ok(&root, &["guide", family]).starts_with("---"));
    }
    assert!(!ok(&root, &["guide", "writing", "references/cards.md"]).is_empty());
    for reference in [
        "../../SKILL.md",
        "references/../../SKILL.md",
        "assets/native.toml",
    ] {
        invoke(&root, &["guide", "method", reference], "", false);
    }
    invoke(
        &root,
        &[
            "export-worker-skills",
            "elsewhere",
            "--launcher",
            "relative",
        ],
        "",
        false,
    );
    assert!(!root.join("elsewhere").exists());
}

#[test]
fn hook_coalesces_scoped_writes_and_protects_human_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    ok(&root, &["writing", "init", "work"]);
    put(
        &root,
        "work/harness.toml",
        "[build]\npdf_command = ['must-never-run']\n",
    );
    let args = ["writing", "--root", "work", "hook", "--no-pdf"];
    let event = json!({"tool_input":{"file_path":"work/structure.yaml","edits":[{"file_path":"work/structure.yaml"}]}}).to_string();
    invoke(&root, &args[..4], &event, false);
    invoke(
        &root,
        &args,
        r#"{"paths":["elsewhere/structure.yaml","work/html/index.html"]}"#,
        true,
    );
    let page = root.join("work/html/read.html");
    assert!(!page.exists());
    assert!(!invoke(&root, &args, &event, true).is_empty());
    assert!(page.is_file());
    assert_eq!(invoke(&root, &args, &event, true), "");
    // A one-section render of the same input is not a full build.
    ok(
        &root,
        &["writing", "--root", "work", "render", "--sections", "1"],
    );
    assert!(!invoke(&root, &args, &event, true).is_empty());
    assert_eq!(invoke(&root, &args, &event, true), "");
    put(
        &root,
        "work/structure.yaml",
        "title: Editing\nsections: []\n",
    );
    let paths = r#"{"cwd":"work","paths":["structure.yaml","structure.yaml"]}"#;
    assert!(!invoke(&root, &args, paths, true).is_empty());
    assert!(fs::read_to_string(&page).unwrap().contains("Editing"));
    fs::write(&page, "hand edit").unwrap();
    put(
        &root,
        "work/structure.yaml",
        "title: Another\nsections: []\n",
    );
    let tex = root.join("work/paper/cards.tex");
    let before = fs::read(&tex).unwrap();
    invoke(&root, &args, paths, false);
    assert_eq!(fs::read(&tex).unwrap(), before);
    assert_eq!(fs::read_to_string(page).unwrap(), "hand edit");
    invoke(&root, &args, r#"{"paths":["work/harness.toml"]}"#, false);
    invoke(&root, &args, r#"{"#, false);
}

#[test]
fn local_literature_search_caps_results_and_omits_private_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    put(&root, "lib/harness.toml", "");
    put(&root,"lib/pool/claims/reading.md","---\nid: reading\ntitle: Reading\nsupports: [item]\nagainst: [missing]\n---\nPrivate text.\n");
    put(
        &root,
        "lib/src/catalogue.md",
        "---\nid: catalogue\ntitle: Catalogue\n---\n",
    );
    put(
        &root,
        "lib/pool/records/data.yaml",
        "- id: item\n  src: catalogue\n  title: Reading list\n",
    );
    put(
        &root,
        "lib/search/list.yaml",
        "query: reading confidential\n",
    );
    let run = |cmd: &[&str]| ok(&root, &[&["literature", "--root", "lib"][..], cmd].concat());
    let text = run(&["search", "READING", "--limit", "1"]);
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["total"], 3);
    assert_eq!(result["matches"].as_array().unwrap().len(), 1);
    assert_eq!(result["matches"][0]["id"], "reading");
    assert!(!run(&["search", "reading"]).contains("confidential"));
    assert!(!run(&["search", "private"]).contains("Private text"));
    let graph = run(&["diagram", "reading"]);
    assert!(graph.contains("missing (missing)") && graph.contains("supports"));
    invoke(
        &root,
        &[
            "literature",
            "--root",
            "lib",
            "search",
            "q",
            "--limit",
            "201",
        ],
        "",
        false,
    );
}

#[test]
fn direct_deck_fingerprints_match_exported_maps_and_detect_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    put(&root, "lit/harness.toml", "");
    put(
        &root,
        "lit/pool/claims/reading.md",
        "---\nid: reading\next: [survey:toy, paper:lemma]\n---\nReading.\n",
    );
    put(&root, "survey/harness.toml", "");
    put(
        &root,
        "survey/pool/toy.md",
        "---\nid: toy\nkind: definition\n---\n## Statement\nOriginal.\n",
    );
    put(&root, "paper/harness.toml", "");
    let card = "---\nid: lemma\nkind: lemma\nstatus: stated\n---\n## Statement\nOriginal.\n";
    put(&root, "paper/cards/prop/lemma.md", card);
    for (group, dir) in [("writing", "paper"), ("method", "survey")] {
        let json = ok(&root, &[group, "--root", dir, "fingerprints"]);
        put(&root, &format!("{dir}.json"), &json);
    }
    let writing: Value =
        serde_json::from_slice(&fs::read(root.join("paper.json")).unwrap()).unwrap();
    let method: Value =
        serde_json::from_slice(&fs::read(root.join("survey.json")).unwrap()).unwrap();
    put(
        &root,
        "lit/pool/anchors.yaml",
        &format!(
            "reading:\n  paper:lemma: {}\n  survey:toy: {}\n",
            writing["lemma"], method["toy"]
        ),
    );
    let prefix = [
        "literature",
        "--root",
        "lit",
        "export",
        "--method",
        "survey=survey",
        "--writing",
        "paper=paper",
    ];
    let args = |extra: &[&'static str]| [&prefix[..], extra].concat();
    let native = args(&["--native-fingerprints"]);
    let explicit = args(&[
        "--fingerprints",
        "paper=paper.json",
        "--fingerprints",
        "survey=survey.json",
    ]);
    let run = |args: &[&str]| serde_json::from_str::<Value>(&ok(&root, args)).unwrap();
    assert_eq!(run(&explicit)["published"], true);
    assert_eq!(run(&native)["written_files"], 0);
    put(
        &root,
        "paper/cards/prop/lemma.md",
        &card.replace("Original", "Edited"),
    );
    assert_eq!(run(&native)["published"], true);
    assert_eq!(run(&native)["written_files"], 0);
    let manifest = root.join("lit.fuzukue-literature.json");
    let before = fs::read(&manifest).unwrap();
    put(
        &root,
        "survey/pool/figure.md",
        "---\nid: figure\nkind: figure\nimage: ../paper.json\n---\n",
    );
    invoke(&root, &native, "", false);
    assert_eq!(fs::read(&manifest).unwrap(), before);
    put(&root, "fuzukue.toml", "");
    put(
        &root,
        "survey/pool/figure.md",
        "---\nid: figure\nkind: figure\nimage: ../illustrations/test.png\n---\n",
    );
    put(&root, "illustrations/test.png", "synthetic asset");
    put(
        &root,
        "survey/src/code.md",
        "---\nid: code\nkind: source\ncode_root: local\n---\n",
    );
    put(&root, "survey/local/toy.txt", "local");
    put(
        &root,
        "survey/pool/run.md",
        "---\nid: run\nkind: run\nsrc: code\nfiles: [toy.txt, ../../illustrations/plot.txt]\n---\n",
    );
    put(&root, "illustrations/plot.txt", "plot data");
    let scoped = args(&[
        "--native-fingerprints",
        "--method-input",
        "survey=../illustrations",
    ]);
    invoke(&root, &native, "", false);
    run(&scoped);
    assert_eq!(run(&scoped)["written_files"], 0);
    for value in [
        "survey=..",
        "paper=../illustrations",
        "wrong=../illustrations",
        "survey=../../outside",
        "survey=../paper",
    ] {
        invoke(
            &root,
            &args(&["--native-fingerprints", "--method-input", value]),
            "",
            false,
        );
    }
    fs::remove_file(root.join("survey/pool/figure.md")).unwrap();
    for flags in [
        &[
            "--native-fingerprints",
            "--watch",
            "--method-input",
            "survey=..",
        ][..],
        &[
            "--native-fingerprints",
            "--fingerprints",
            "survey=survey.json",
        ],
        &["--native-fingerprints", "--method", "other=../outside"],
    ] {
        invoke(&root, &args(flags), "", false);
    }
}

#[test]
fn native_watcher_rechecks_granted_figure_without_a_card_edit() {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;
    use std::time::Duration;

    struct Watch(std::process::Child);
    impl Drop for Watch {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    put(&root, "fuzukue.toml", "");
    put(&root, "lit/harness.toml", "");
    put(
        &root,
        "lit/pool/claims/reading.md",
        "---\nid: reading\next: [study:figure]\n---\nReading.\n",
    );
    put(&root, "study/harness.toml", "");
    put(
        &root,
        "study/pool/figure.md",
        "---\nid: figure\nkind: figure\nimage: ../figures/example.png\n---\n",
    );
    put(&root, "figures/example.png", "first");
    let original: Value =
        serde_json::from_str(&ok(&root, &["method", "--root", "study", "fingerprints"])).unwrap();
    let anchors = format!("reading:\n  study:figure: {}\n", original["figure"]);
    put(&root, "lit/pool/anchors.yaml", &anchors);
    let args = [
        "literature",
        "--root",
        "lit",
        "export",
        "--native-fingerprints",
        "--method",
        "study=study",
        "--method-input",
        "study=../figures",
    ];
    let mut child = Watch(
        Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .current_dir(&root)
            .arg("research-harness")
            .args(args)
            .arg("--watch")
            .env("PATH", "")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let (send, recv) = mpsc::channel();
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let errors = send.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if errors.send(line).is_err() {
                break;
            }
        }
    });
    let next = || recv.recv_timeout(Duration::from_secs(20)).unwrap();
    let first: Value = serde_json::from_str(&next()).unwrap();
    assert_eq!(first["published"], true);
    let manifest = root.join("lit.fuzukue-literature.json");
    let before = fs::read(&manifest).unwrap();
    fs::remove_file(root.join("figures/example.png")).unwrap();
    assert!(next().contains("Literature refresh failed"));
    assert_eq!(fs::read(&manifest).unwrap(), before);
    put(&root, "figures/example.png", "other");
    let second: Value = serde_json::from_str(&next()).unwrap();
    assert_ne!(second["generation"], first["generation"]);
    let now: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(now["generation"], second["generation"]);
    assert!(now["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == "lit:reading" && row["impacted"] == true));
    assert_eq!(
        fs::read_to_string(root.join("lit/pool/anchors.yaml")).unwrap(),
        anchors
    );
    drop(child);
    assert_eq!(
        serde_json::from_str::<Value>(&ok(&root, &args)).unwrap()["written_files"],
        0
    );
}

#[test]
fn read_batch_reuses_the_cli_and_refuses_mutations_before_the_first_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    put(&root, "method/harness.toml", "");
    put(&root, "lit/harness.toml", "");
    ok(&root, &["writing", "init", "paper"]);
    let first = [
        "read-batch",
        "method",
        "--root",
        "method",
        "fingerprints",
        "::",
    ];
    let mut args = first.to_vec();
    args.extend([
        "writing",
        "--root",
        "paper",
        "fingerprints",
        "::",
        "literature",
        "--root",
        "lit",
        "status",
    ]);
    let output = ok(&root, &args);
    for label in [
        "1 method fingerprints",
        "2 writing fingerprints",
        "3 literature status",
    ] {
        assert!(output.contains(label), "{output}");
    }
    put(&root, "lit/harness.toml", "[primary_classification]\nfile = 'index.yaml'\n");
    put(&root, "lit/index.yaml", "label: Library\noverview: floor\ndiagrams: [floor]\nitems: []\n");
    put(&root, "lit/pool/items.yaml", "[]");
    put(&root, "lit/diagram/maps.yaml", "floor: {nodes: {desk: {label: Desk}}}\n");
    let small = ok(&root, &[
        "read-batch", "literature", "--root", "lit", "sketch", "--check", "::",
        "literature", "--root", "lit", "classification", "--summary",
    ]);
    assert!(small.contains("\"sketches\":0") && small.contains("\"unplaced\":0"));
    put(&root, "lit/pool/claims/arc.md", "---\nid: arc\ntitle: Arc length\n---\n");
    ok(&root, &["literature", "--root", "lit", "export"]);
    ok(&root, &["literature", "--root", "lit", "workflow", "init", "read"]);
    let recipes = ok(&root, &[
        "read-batch", "literature", "--root", "lit", "workflow", "list", "::",
        "literature", "--root", "lit", "workflow", "plan", "read",
    ]);
    assert!(recipes.contains("main/lit:arc") && recipes.contains("confirmation"));
    assert!(!root.join("lit/collections").exists());
    for extra in [
        &["writing", "--root", "paper", "graph"][..],
        &["writing", "--root", "paper", "build"],
        &["method", "--root", "method", "run", "x"],
        &["method", "--root", "method", "show", "x", "--out", "bad"],
        &["slide", "--root", ".", "check", "a", "--pdf", "a.pdf"],
        &["literature", "--root", "lit", "export", "--watch"],
        &["literature", "--root", "lit", "workflow", "init", "other"],
        &["literature", "--root", "lit", "workflow", "decide", "read"],
        &["literature", "--root", "lit", "workflow", "save", "read"],
        &["literature", "--root", "lit", "workflow", "plan", "read", "--also", "b=Book"],
        &["literature", "--root", "lit", "classification", "--html"],
        &["literature", "--root", "lit", "sketch", "large", "--html"],
        &["read-batch", "--root", "paper", "status"],
        &[],
    ] {
        let mut args = first.to_vec();
        args.extend_from_slice(extra);
        assert_eq!(invoke(&root, &args, "", false), "");
    }
    assert!(!root.join("paper/dependencies.yaml").exists());
}

#[test]
fn method_resolves_only_registered_external_evidence_inside_the_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    put(&root, "fuzukue.toml", "");
    put(&root, "lit/harness.toml", "");
    put(
        &root,
        "lit/pool/claims/reader.md",
        "---\nid: reader\n---\nA claim.\n",
    );
    let config = "[literature_harnesses]\nlit = '../lit'\n";
    let content = "---\nid: toy\nkind: claim\ntitle: Toy\nreferences: [lit:reader]\n---\n## 内容\nEvidence.\n";
    let check = ["method", "--root", "method", "check"];
    put(&root, "method/pool/toy.md", content);
    put(&root, "method/harness.toml", "");
    assert!(ok(&root, &check).contains("UNVERIFIED-LITERATURE"));
    put(&root, "method/harness.toml", config);
    assert!(!ok(&root, &check).contains("UNVERIFIED-LITERATURE"));
    put(
        &root,
        "method/pool/toy.md",
        &content.replace("lit:reader", "lit:missing"),
    );
    assert!(invoke(&root, &check, "", false).contains("MISSING-LITERATURE"));
    put(
        &root,
        "method/pool/toy.md",
        &content.replace("references", "requires"),
    );
    assert!(invoke(&root, &check, "", false).contains("UNKNOWN-REF"));
    put(&root, "method/pool/toy.md", content);
    put(
        &root,
        "method/harness.toml",
        &config.replace("../lit", "../../lit"),
    );
    invoke(&root, &check, "", false);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("lit"), root.join("alias")).unwrap();
        put(
            &root,
            "method/harness.toml",
            &config.replace("../lit", "../alias"),
        );
        invoke(&root, &check, "", false);
    }
}

#[test]
fn print_edition_is_literal_and_aux_labels_bind_card_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    put(&root, "harness.toml", "");
    put(
        &root,
        "route/basic/route.yaml",
        "sections:\n- items: [toy]\n",
    );
    let body = "---\nid: toy\nkind: claim\ntitle: '100%_#'\n---\n## 内容\n\\input{bad} ^^41\n";
    put(&root, "pool/toy.md", body);
    let mut args = vec![
        "method", "--root", ".", "textbook", "--route", "basic", "--tex",
    ];
    let source = ok(&root, &args);
    assert!(source.contains(r"100\%\_\#"));
    assert!(!source.contains(r"\input") && !source.contains("^^"));
    args[6] = "--paper-report";
    let report: Value = serde_json::from_str(&ok(&root, &args)).unwrap();
    let key = report["cards"][0]["label"].as_str().unwrap();
    assert!(source.contains(key));
    let label = format!("\\newlabel{{{key}}}{{{{1}}{{2}}{{}}{{section.1}}{{}}}}\n");
    put(&root, "book.aux", &label);
    args[6] = "--verify-paper";
    args.push("book.aux");
    let report: Value = serde_json::from_str(&ok(&root, &args)).unwrap();
    assert_eq!(report["cards"][0]["page"], 2);
    put(&root, "book.aux", &label.repeat(2));
    invoke(&root, &args, "", false);
    put(&root, "book.aux", &label);
    put(&root, "pool/toy.md", &body.replace("41", "42"));
    invoke(&root, &args, "", false);
}

#[test]
fn installation_audit_matches_every_bundled_asset_and_refuses_legacy_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    ok(root, &["export-skills", "skills"]);
    ok(root, &["export-worker-skills", "workers"]);
    let check = ["audit-skills", "--assets", "skills", "--workers", "workers"];
    let info: Value = serde_json::from_str(&ok(root, &check)).unwrap();
    assert_eq!(
        info["families"],
        json!(["book", "literature", "method", "slide", "writing"])
    );
    let exported = walkdir::WalkDir::new(root.join("skills"))
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file() && e.file_name() != "fuzukue-server-path.txt")
        .count();
    assert_eq!(info["files"], exported);
    for path in [
        "book-harness/SKILL.md",
        "method-harness/assets/native.toml",
        "writing-harness/assets/comment-layer.js",
        "literature-harness/SKILL.md",
        "slide-harness/SKILL.md",
    ] {
        assert!(root.join("skills").join(path).is_file(), "{path}");
    }
    assert_eq!(info["sha256"].as_str().unwrap().len(), 64);
    let legacy = "skills/method-harness/scripts/method.py";
    put(root, legacy, "never run this");
    invoke(root, &check, "", false);
    fs::remove_file(root.join(legacy)).unwrap();
    fs::remove_dir(root.join("skills/method-harness/scripts")).unwrap();
    let skill = root.join("workers/writing-harness/SKILL.md");
    let original = fs::read(&skill).unwrap();
    fs::write(&skill, "wrong").unwrap();
    invoke(root, &check, "", false);
    fs::write(&skill, &original).unwrap();
    put(
        root,
        "workers/unrelated/SKILL.md",
        "not part of this bundle",
    );
    ok(root, &check);
    let guide = root.join("skills/method-harness/references/harness.md");
    fs::rename(&guide, root.join("external.md")).unwrap();
    std::os::unix::fs::symlink(root.join("external.md"), guide).unwrap();
    invoke(root, &check, "", false);
}
