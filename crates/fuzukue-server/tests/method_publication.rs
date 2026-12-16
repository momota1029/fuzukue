#![cfg(unix)]

//! Synthetic local course. Staging must not run a calculation or rewrite a source.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn put(root: &Path, name: &str, data: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}
fn command(root: &Path, args: &[&str], ok: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .env("PATH", "")
        .args(["research-harness", "method", "--root", "."])
        .args(args)
        .args(["--route", "demo"])
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    if ok {
        String::from_utf8(result.stdout).unwrap()
    } else {
        String::from_utf8(result.stderr).unwrap()
    }
}
fn report(root: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&command(root, args, true)).unwrap()
}
fn fp(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..8].to_string()
}
const SOURCE: &str = "from helpers import add\nanswer = add(1, 2)\nopen('executed', 'w')\n";
const HELPERS: &str = "def add(a, b): return a + b\n";
fn sample() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "harness.toml", "[reader]\n");
    put(root,"route/demo/route.yaml","title: 'Lesson <script>'\nsections: [{id: intro, title: Start, items: [sum, compute, other]}]\n");
    put(root,"pool/math/sum.md","---\nid: sum\nkind: claim\ntitle: 'A < B'\nequations: [addition]\n---\n## 内容\nUse addition.\n## 証明\nBy definition.\n");
    put(
        root,
        "pool/math/other.md",
        "---\nid: other\nkind: claim\ntitle: Separate\n---\n## 内容\nUnrelated.\n",
    );
    put(
        root,
        "src/codebase.md",
        "---\nid: codebase\nkind: source\ncode_root: project\n---\n",
    );
    put(root, "project/calc.py", SOURCE);
    put(root, "project/helpers.py", HELPERS);
    put(root, "project/private.py", "excluded");
    put(root,"pool/math/compute.md",&format!("---\nid: compute\nkind: step\ntitle: Example\nlang: python\nrequires: [sum]\nrealizes: [sum]\nevidence: [saved]\ncode: {{src: codebase, file: calc.py, lines: [2, 2], fp: '{}'}}\n---\n## 説明\nSee [[sum]].\n",fp("answer = add(1, 2)")));
    put(root,"pool/math/saved.md","---\nid: saved\nkind: run\ntitle: Saved\nsrc: codebase\ncommand: ['{python}', calc.py]\nfiles: [calc.py, helpers.py]\n---\n");
    let stdout = r#"{"result":[3,0.5],"seen":true}"#;
    let result = json!({"id":"saved","stdout":stdout,"stdout_fp":fp(stdout),"command":["{python}","calc.py"],"cwd":".","exit":0,"files":{"calc.py":fp(SOURCE),"helpers.py":fp(HELPERS)}});
    put(root, "runs/saved.json", &result.to_string());
    dir
}

#[test]
fn selected_ranges_and_pinned_workbook_are_distinct() {
    let tmp = sample();
    let root = tmp.path();
    let plan = report(root, &["excerpt", "--target", "compute", "--plan"]);
    let id = plan["plan_id"].as_str().unwrap();
    command(
        root,
        &["excerpt", "--target", "compute", "--bundle", id],
        true,
    );
    let out = root.join(format!("out/demo-workbook-{id}-pinned"));
    assert_eq!(
        fs::read_to_string(out.join("code/ranges/compute.txt")).unwrap(),
        "answer = add(1, 2)"
    );
    assert!(!out.join("code/sources").exists() && !out.join("code/expected").exists());
    let full = report(
        root,
        &["excerpt", "--target", "compute", "--plan", "--with-sources"],
    );
    assert_ne!(plan["plan_id"], full["plan_id"]);
    let pin = full["plan_id"].as_str().unwrap();
    let args = [
        "excerpt",
        "--target",
        "compute",
        "--bundle",
        pin,
        "--with-sources",
    ];
    command(root, &args, true);
    let edition = root.join(format!("out/demo-workbook-{pin}-pinned"));
    assert!(edition.join("code/sources/saved/helpers.py").exists());
    assert_eq!(
        fs::read_to_string(edition.join("code/sources/saved/calc.py")).unwrap(),
        SOURCE
    );
    assert!(!edition.join("code/sources/saved/private.py").exists());
    let compare = [
        &args[..],
        &["--check", "--compare-output", "saved=observed.json"],
    ]
    .concat();
    put(
        root,
        "observed.json",
        r#"{"seen":true,"result":[3,0.5000000000001]}"#,
    );
    assert_eq!(report(root, &compare)["compared"], true);
    put(root, "observed.json", r#"{"seen":1,"result":[3,0.5]}"#);
    command(root, &compare, false);
    put(root, "project/helpers.py", "changed\n");
    command(root, &args, false);
    assert!(!root.join("executed").exists());
    assert_eq!(
        fs::read_to_string(root.join("project/calc.py")).unwrap(),
        SOURCE
    );
}

#[test]
fn catalog_rechecks_parent_children_and_output_before_linking() {
    let tmp = sample();
    let root = tmp.path();
    let full = report(root, &["textbook", "--plan-pins"]);
    let parent = full["pin_id"].as_str().unwrap();
    command(root, &["textbook", "--pin-new", parent], true);
    let summary = report(
        root,
        &["excerpt", "--target", "sum", "--mode", "summary", "--plan"],
    );
    let id = summary["plan_id"].as_str().unwrap();
    command(
        root,
        &[
            "excerpt", "--target", "sum", "--mode", "summary", "--reader", id,
        ],
        true,
    );
    let code = report(
        root,
        &[
            "excerpt",
            "--target",
            "calc.py:2",
            "--plan",
            "--with-sources",
        ],
    );
    let pin = code["plan_id"].as_str().unwrap();
    command(
        root,
        &[
            "excerpt",
            "--target",
            "calc.py:2",
            "--bundle",
            pin,
            "--with-sources",
        ],
        true,
    );
    let workbook = format!("workbook:{pin}");
    let args = ["excerpt", "--catalog", parent, id, workbook.as_str()];
    let catalog = report(root, &args);
    let check = [&args[..], &["--check"]].concat();
    assert_eq!(report(root, &check)["verified"], true);
    let output = root.join(catalog["index"].as_str().unwrap());
    let html = fs::read_to_string(&output).unwrap();
    for s in [
        "Lesson &lt;script&gt;",
        "A &lt; B",
        "eq:addition",
        "calc.py:2",
        "code/README.md",
        parent,
        id,
        pin,
    ] {
        assert!(html.contains(s), "{s}");
    }
    assert!(!html.contains("<script>"));
    command(root, &args, false);
    command(root, &["excerpt", "--catalog", parent, id, id], false);
    command(root, &["excerpt", "--catalog", parent, "../escape"], false);
    let modpath = format!("out/demo-excerpt-{id}-pinned/index.html");
    let original = fs::read_to_string(root.join(&modpath)).unwrap();
    put(root, &modpath, "edited");
    command(root, &check, false);
    put(root, &modpath, &original);
    put(
        root,
        &format!("out/demo-textbook-{parent}-pinned/extra.txt"),
        "foreign",
    );
    command(root, &check, false);
    assert_eq!(fs::read_to_string(output).unwrap(), html);
}

#[test]
fn original_sources_stale_runs_and_links_are_rejected_before_staging() {
    let tmp = sample();
    let root = tmp.path();
    let plan = ["excerpt", "--target", "compute", "--plan", "--with-sources"];
    let source = fs::read_to_string(root.join("src/codebase.md")).unwrap();
    put(
        root,
        "src/codebase.md",
        &source.replace("code_root:", "origin: original\ncode_root:"),
    );
    command(root, &plan, false);
    put(root, "src/codebase.md", &source);
    let record = fs::read_to_string(root.join("runs/saved.json")).unwrap();
    put(root, "runs/saved.json", &record.replace("0.5", "0.4"));
    command(root, &plan, false);
    put(root, "runs/saved.json", &record);
    #[cfg(unix)]
    {
        fs::rename(root.join("project/helpers.py"), root.join("helpers.py")).unwrap();
        std::os::unix::fs::symlink("../helpers.py", root.join("project/helpers.py")).unwrap();
        command(root, &plan, false);
    }
    assert!(!root.join("out").exists());
}

#[test]
fn adopted_book_displays_keep_labels_and_consume_names_in_order() {
    let tmp = sample();
    let root = tmp.path().canonicalize().unwrap();
    put(&root, "fuzukue.toml", "");
    put(
        &root,
        "harness.toml",
        "[book_harnesses.math]\nroot='local/Book'\nroute='lesson'\n",
    );
    put(
        &root,
        "local/Book/route/lesson/route.yaml",
        "sections: [{items: [{card: add, proof: demo}]}]\n",
    );
    put(
        &root,
        "local/Book/pool/math/add.md",
        r"---
id: add
kind: A2
---
## 結論
\[1+1=2\]
\begin{equation}2=2\label{eq:equal}\end{equation}
",
    );
    put(
        &root,
        "local/Book/pool/math/demo.md",
        r"---
id: demo
kind: A3
proves: add
---
## Steps
\begin{equation}1+2=3\end{equation}
",
    );
    let version = fuzukue_cards::book_harness::RouteEvidence::default()
        .version(&root, &root.join("local/Book"), "lesson", "add")
        .unwrap();
    put(
        &root,
        "route/demo/route.yaml",
        "title: Addition\ntextbook: {prerequisites: true}\nsections: [{items: [sum]}]\n",
    );
    put(
        &root,
        "route/demo/prerequisites.yaml",
        "assumed: {numbers: Numbers}\nneeds: [{topic: Counting, use: sum, assume: numbers}]\n",
    );
    let contents = format!(
        r#"---
id: sum
kind: claim
form: theorem
title: Lesson
book_basis: {{ref: 'math:add', mode: inline, reason: Demo, version: '{version}'}}
book_displays: [two, three]
---
## 内容
{{{{book:statement}}}}
## 証明
{{{{book:proof}}}}
"#
    );
    let file = "pool/math/sum.md";
    put(&root, file, &contents);
    let args = ["textbook", "--prerequisites"];
    assert_eq!(
        report(&root, &args)["books"]["sum"]["equations"],
        json!(["two", "equal", "three"])
    );
    let excerpt = report(&root, &["excerpt", "--target", "eq:three", "--plan"]);
    assert_eq!(excerpt["cards"], json!(["sum"]));
    let html = command(&root, &["textbook", "--blind", "missing"], false);
    assert!(html.contains("calculation step"));
    command(&root, &["textbook"], true);
    let printed = fs::read_to_string(root.join("out/demo-textbook/index.html")).unwrap();
    for label in ["eq:two", "eq:equal", "eq:three"] {
        assert!(printed.contains(label), "{label}");
    }
    for labels in [
        "[two]",
        "[two, two]",
        "[two, equal]",
        "[two, three, four]",
        "[two, 'bad label']",
    ] {
        put(&root, file, &contents.replace("[two, three]", labels));
        command(&root, &args, false);
    }
}

#[test]
fn lecture_is_continuous_numbered_and_never_replaces_an_ordinary_textbook() {
    let tmp = sample();
    let root = tmp.path();
    command(root, &["textbook"], true);
    let ordinary = root.join("out/demo-textbook/index.html");
    let before = fs::read(&ordinary).unwrap();
    let lecture = ["textbook", "--lecture"];
    command(root, &lecture, true);
    let dest = root.join("out/demo-lecture/index.html");
    let text = fs::read_to_string(&dest).unwrap();
    for part in [
        "連続講義",
        "§1",
        "§2",
        "eq:addition",
        "href=\"#lecture-proof-sum\"",
        "id=\"lecture-proof-sum\"",
        "answer = add(1, 2)",
        "保存済みの検算",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains("open('executed'"));
    assert_eq!(
        report(root, &["textbook", "--lecture", "--plan-pins"])["kind"],
        "lecture"
    );
    command(
        root,
        &["textbook", "--lecture", "--blind", "compute"],
        false,
    );
    put(root, "project/helpers.py", "stale\n");
    command(root, &lecture, false);
    assert_eq!(fs::read_to_string(dest).unwrap(), text);
    assert_eq!(fs::read(ordinary).unwrap(), before);
    assert!(!root.join("executed").exists());
}
