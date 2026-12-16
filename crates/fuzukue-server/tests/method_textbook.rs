#![cfg(unix)]

//! Synthetic, offline lesson fixtures. No command on a card may execute.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn put(root: &Path, name: &str, value: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value).unwrap();
}

fn method(root: &Path, args: &[&str], ok: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .env("PATH", "")
        .env("HOME", root)
        .args(["research-harness", "method", "--root", "."])
        .args(args)
        .args(["--route", "course"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    if !ok {
        assert!(output.stdout.is_empty());
    }
    String::from_utf8(output.stdout).unwrap()
}

fn report(root: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&method(root, args, true)).unwrap()
}

const PLAN: &str = r#"assumed: {basic: 整数}
needs:
  - {topic: "<加法>", use: theorem, teach: [definition]}
  - {topic: 変数, use: compute, assume: basic}
later:
  - {topic: 合成, where: 応用, lookup: [演算]}
"#;

fn course() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    write_course(tmp.path());
    tmp
}

fn write_course(root: &Path) {
    put(root, "harness.toml", "[reader]\n");
    put(
        root,
        "route/course/route.yaml",
        r#"title: 例題
textbook:
  prerequisites: true
  reading: "順に読む <script>"
sections:
  - title: 既習
    items: [definition, first]
  - title: 演習
    items: [theorem, compute]
  - title: 別の章
    items: [other]
"#,
    );
    put(root, "route/course/prerequisites.yaml", PLAN);
    put(root,"pool/test/definition.md","---\nid: definition\nkind: claim\ntitle: 定義\nsupplement: true\n---\n## 内容\nPrep body.\n");
    put(root,"pool/test/theorem.md","---\nid: theorem\nkind: claim\ntitle: 命題\nrequires: [definition]\n---\n## 内容\nSee [[proof:definition]].\n## 証明\nDetailed proof.\n");
    for id in ["first", "compute"] {
        let dep = if id == "first" {
            "definition"
        } else {
            "theorem, first"
        };
        put(root,&format!("pool/test/{id}.md"),&format!("---\nid: {id}\nkind: step\nrequires: [{dep}]\ncode: {{src: source, file: toy.txt, lines: [2, 3]}}\n---\n## 説明\nFind {id}.\n## 行別解説\nImplementation.\n## 確認\nAnswer.\n"));
    }
    put(root,"pool/test/other.md","---\nid: other\nkind: run\ncommand: [/bin/sh, -c, 'touch unexpected']\n---\n## 内容\nUnrelated topic.\n");
    put(
        root,
        "src/source.md",
        "---\nid: source\nkind: source\ncode_root: code\n---\n",
    );
    put(
        root,
        "code/toy.txt",
        "Excluded.\nx = 1\ny = x + x\nExcluded.\n",
    );
}

#[test]
fn trace_accepts_workspace_siblings_and_rejects_stale_or_escaping_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path().join("project");
    let root = workspace.join("Method");
    write_course(&root);
    let trace = ["textbook", "--trace", "compute"];
    let source = |base: &str| {
        put(
            &root,
            "src/source.md",
            &format!("---\nid: source\nkind: source\ncode_root: {base}\n---\n"),
        );
    };
    let pin = format!("{:x}", Sha256::digest(b"alpha\nbeta"));
    let step = |name: &str| {
        put(
            &root,
            "pool/test/compute.md",
            &format!(
                "---\nid: compute\nkind: step\nrequires: [theorem, first]\ncode: {{src: source, file: {name}, lines: [2, 3], fp: '{}'}}\n---\n## 説明\nFind compute.\n",
                &pin[..8]
            ),
        );
    };
    let code = "skip\nalpha\nbeta\nskip\n";
    put(&workspace, "v2/toy.txt", code);
    put(tmp.path(), "outside/toy.txt", code);
    source("../v2");
    step("toy.txt");
    method(&root, &trace, false);
    put(&workspace, "fuzukue.toml", "");
    let output = method(&root, &trace, true);
    assert!(output.contains("2  alpha\n   3  beta") && !output.contains("skip"));
    put(&workspace, "v2/toy.txt", "skip\nalpha\nchanged\n");
    method(&root, &trace, false);
    put(&workspace, "v2/toy.txt", code);
    source("../../outside");
    method(&root, &trace, false);
    source(".");
    step("../../outside/toy.txt");
    method(&root, &trace, false);
    step("../v2/toy.txt");
    method(&root, &trace, true);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("v2", workspace.join("linked")).unwrap();
        step("../linked/toy.txt");
        method(&root, &trace, false);
        std::os::unix::fs::symlink("toy.txt", workspace.join("v2/link.txt")).unwrap();
        source("../v2");
        step("link.txt");
        method(&root, &trace, false);
    }
    source("../absent");
    step("toy.txt");
    let blind = method(&root, &["textbook", "--blind", "compute"], true);
    assert!(blind.contains("Find compute.") && !blind.contains("alpha"));
}

#[test]
fn initial_read_and_trace_are_distinct_and_leave_no_artifacts() {
    let tmp = course();
    let root = tmp.path();
    let prep = report(root, &["textbook", "--prerequisites"]);
    assert_eq!(
        prep["preparation"]["course"]["needs"][0]["teach"],
        json!(["definition"])
    );
    let blind = method(
        root,
        &["textbook", "--blind", "compute", "--after", "first"],
        true,
    );
    for word in ["Find compute.", "Detailed proof.", "初読確認"] {
        assert!(blind.contains(word), "{blind}");
    }
    for word in [
        "Find first.",
        "Prep body.",
        "Implementation.",
        "Answer.",
        "y = x",
        "Unrelated topic.",
    ] {
        assert!(!blind.contains(word), "{blind}");
    }
    let trace = method(root, &["textbook", "--trace", "compute"], true);
    for word in ["Implementation.", "3  y = x + x", "Detailed proof."] {
        assert!(trace.contains(word), "{trace}");
    }
    assert!(!trace.contains("Excluded."));
    method(
        root,
        &["textbook", "--trace", "compute", "--after", "first"],
        false,
    );
    method(
        root,
        &["textbook", "--blind", "first", "--after", "compute"],
        false,
    );
    method(
        root,
        &["textbook", "--blind", "compute", "--trace", "compute"],
        false,
    );
    assert!(!root.join("out").exists() && !root.join("unexpected").exists());
}

#[test]
fn course_and_excerpt_are_separate_and_require_current_plans() {
    let tmp = course();
    let root = tmp.path();
    let plan = report(root, &["excerpt", "--target", "theorem", "--plan"]);
    let id = plan["plan_id"].as_str().unwrap();
    let publish = ["excerpt", "--target", "theorem", "--reader", id];
    method(
        root,
        &[
            "excerpt",
            "--target",
            "theorem",
            "--reader",
            id,
            "--max-cards",
            "1",
        ],
        false,
    );
    put(
        root,
        "route/course/prerequisites.yaml",
        &PLAN.replace("整数", "実数"),
    );
    method(root, &publish, false);
    assert!(!root.join("out").exists());
    put(root, "route/course/prerequisites.yaml", PLAN);
    method(root, &publish, true);
    let excerpt = root.join(format!("out/course-excerpt-{id}-pinned"));
    let html = fs::read_to_string(excerpt.join("index.html")).unwrap();
    assert!(html.contains("Detailed proof.") && html.contains("&lt;加法&gt;"));
    assert!(!html.contains("Unrelated topic.") && !html.contains("別の章"));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(excerpt.join("selection.json")).unwrap())
            .unwrap(),
        plan
    );
    method(root, &publish, false);
    method(root, &["textbook"], true);
    let full = fs::read_to_string(root.join("out/course-textbook/index.html")).unwrap();
    assert!(full.contains("順に読む &lt;script&gt;") && full.contains("Unrelated topic."));
    assert!(!root.join("unexpected").exists());
}

#[test]
fn edition_is_pinned_by_exact_output_and_cannot_be_refreshed_or_nested() {
    let tmp = course();
    let root = tmp.path().canonicalize().unwrap();
    for (tool, kind) in [("textbook", "textbook"), ("reader", "route-only")] {
        let plan = report(&root, &[tool, "--plan-pins"]);
        assert_eq!(plan["kind"], kind);
        let id = plan["pin_id"].as_str().unwrap();
        let out = root.join(format!("out/course-{kind}-{id}-pinned"));
        assert!(!out.exists());
        let pin = [tool, "--pin-new", id];
        let card = fs::read_to_string(root.join("pool/test/theorem.md")).unwrap();
        put(
            &root,
            "pool/test/theorem.md",
            &card.replace("Detailed proof.", "Updated proof."),
        );
        method(&root, &pin, false);
        assert!(!out.exists());
        put(&root, "pool/test/theorem.md", &card);
        method(&root, &pin, true);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(out.join("edition.json")).unwrap()).unwrap(),
            plan
        );
        for (name, expected) in plan["files"].as_object().unwrap() {
            assert_eq!(
                expected.as_str().unwrap(),
                format!("{:x}", Sha256::digest(fs::read(out.join(name)).unwrap()))
            );
        }
        method(&root, &pin, false);
        method(
            &root,
            &["reader", "--out", out.join("nested").to_str().unwrap()],
            false,
        );
        assert_eq!(
            fs::read_to_string(root.join("pool/test/theorem.md")).unwrap(),
            card
        );
    }
}

#[test]
fn invalid_prerequisites_stop_publication() {
    let tmp = course();
    let root = tmp.path();
    for broken in [
        PLAN.replace("assume: basic", "assume: unavailable"),
        PLAN.replace("use: theorem", "use: definition"),
        PLAN.replace("use: theorem", "use: first"),
        "x".repeat(1024 * 1024 + 1),
    ] {
        put(root, "route/course/prerequisites.yaml", &broken);
        method(root, &["textbook"], false);
    }
    #[cfg(unix)]
    {
        fs::rename(
            root.join("route/course/prerequisites.yaml"),
            root.join("original.yaml"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            "../../original.yaml",
            root.join("route/course/prerequisites.yaml"),
        )
        .unwrap();
        method(root, &["textbook", "--prerequisites"], false);
    }
    assert!(!root.join("out").exists());
}

#[test]
fn textbook_expands_only_reviewed_book_statements_and_selected_proofs() {
    use fuzukue_cards::book_harness::RouteEvidence;
    let tmp = course();
    let root = tmp.path().canonicalize().unwrap();
    put(&root, "fuzukue.toml", "");
    put(
        &root,
        "harness.toml",
        "[book_harnesses.math]\nroot='local/Book'\nroute='book'\n",
    );
    put(
        &root,
        "local/Book/route/book/route.yaml",
        "sections: [{items: [{card: claim, proof: demo}]}]\n",
    );
    put(&root,"local/Book/pool/math/claim.md","---\nid: claim\nkind: A2\ntitle: Addition\n---\n## 結論\nPublic statement.\n## 備考\nPrivate note.\n");
    let path = "local/Book/pool/math/demo.md";
    let proof = "---\nid: demo\nkind: A3\nproves: claim\n---\n## Steps\nChosen Book proof.\n";
    put(&root, path, proof);
    put(
        &root,
        "local/Book/pool/math/other.md",
        "---\nid: other\nkind: A3\nowner: true\nproves: claim\n---\n## Steps\nAlternative proof.\n",
    );
    let version = RouteEvidence::default()
        .version(&root, &root.join("local/Book"), "book", "claim")
        .unwrap();
    let args = ["textbook", "--prerequisites"];
    assert!(report(&root, &args).get("books").is_none());
    let card = "pool/test/definition.md";
    let content = format!(
        r#"---
id: definition
kind: claim
title: Example
form: theorem
supplement: true
book_basis:
  ref: math:claim
  mode: inline
  reason: "Read <addition>"
  version: "{version}"
---
## 内容
{{{{book:statement}}}}
## 証明
{{{{book:proof}}}}
"#
    );
    put(&root, card, &content);
    let details = report(&root, &args);
    assert_eq!(details["books"]["definition"]["version"], version);
    assert_eq!(details["books"]["definition"]["proof"], "demo");
    assert!(!details.to_string().contains("Public statement"));
    method(&root, &["textbook"], true);
    let output = root.join("out/course-textbook/index.html");
    let html = fs::read_to_string(&output).unwrap();
    for required in [
        "Public statement.",
        "Chosen Book proof.",
        "math:claim",
        &version,
        "Read &lt;addition&gt;",
    ] {
        assert!(html.contains(required), "{required}");
    }
    for private in ["Private note.", "Alternative proof.", "{{book:"] {
        assert!(!html.contains(private), "{private}");
    }
    assert_eq!(fs::read_to_string(root.join(card)).unwrap(), content);
    for altered in [
        content.replace("{{book:proof}}", "Fragment"),
        content.replace("mode: inline", "mode: inline\n  bridge: {extra: basic}"),
        content.replace("Read <addition>", " "),
    ] {
        put(&root, card, &altered);
        method(&root, &args, false);
    }
    put(&root, card, &content);
    put(&root, path, &proof.replace("Chosen", "Changed"));
    method(&root, &["textbook"], false);
    assert_eq!(fs::read_to_string(&output).unwrap(), html);
}
