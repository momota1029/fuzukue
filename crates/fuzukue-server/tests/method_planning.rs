#![cfg(unix)]

//! Synthetic local evidence only. Both planning commands run without helpers.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn put(root: &Path, path: &str, data: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}
fn sha(data: &str) -> String {
    format!("{:x}", Sha256::digest(data.as_bytes()))
}
fn method(root: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .env("PATH", "")
        .env("HOME", root)
        .args(["research-harness", "method", "--root", "."])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if ok {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        assert!(output.stdout.is_empty());
        Value::Null
    }
}

#[test]
fn goals_form_a_route_ordered_plan_and_never_run_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(root, "harness.toml", "[reader]\n");
    put(
        root,
        "route/prep/route.yaml",
        "sections:\n- title: 前提\n  items: [base]\n",
    );
    put(root,"route/main/route.yaml","includes: [prep]\nsections:\n- id: solve\n  title: 計算\n  items: [claim, step, run, unrelated]\n");
    put(
        root,
        "route/main/excerpts.yaml",
        "topics:\n  例を解く: [claim, base]\n",
    );
    put(
        root,
        "pool/demo/base.md",
        "---\nid: base\nkind: term\ntitle: 定義\n---\n## 用語\nValue.\n",
    );
    let claim="---\nid: claim\nkind: claim\ntitle: 同名\nrequires: [base]\nsources: [{page: 2}]\n---\n## Statement\n$$a=b \\label{eq:one}$$\n## 証明\nProof.\n";
    put(root, "pool/demo/claim.md", claim);
    put(root,"pool/demo/step.md","---\nid: step\nkind: step\nrealizes: [claim]\ncode: {src: source, file: sum.rs, lines: [2, 3]}\n---\n");
    put(
        root,
        "pool/demo/run.md",
        "---\nid: run\nkind: run\ncommand: [/bin/sh, -c, 'touch called']\n---\n",
    );
    put(
        root,
        "pool/demo/unused.md",
        "---\nid: unrelated\nkind: claim\ntitle: 同名\n---\n",
    );
    put(
        root,
        "src/source.md",
        "---\nid: source\nkind: source\ncode_root: code\n---\n",
    );
    put(root, "code/sum.rs", "a\nb\nc\n");
    let query = |q, flag, ok| {
        method(
            root,
            &[
                "excerpt",
                "--route",
                "main",
                "--target",
                q,
                flag,
                "--max-cards",
                "2",
            ],
            ok,
        )
    };
    let first = query("例を解く", "--plan", true);
    assert_eq!(first["cards"], json!(["base", "claim", "step"]));
    assert_eq!(first["proofs"], json!(["claim"]));
    assert_eq!(first["over_limit"], true);
    assert_eq!(first["omitted"], json!(["run", "unrelated"]));
    assert_eq!(first["source_locations"]["claim"][0]["page"], 2);
    assert_eq!(
        query("同名", "--suggest", true)
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["kind"] == "card")
            .count(),
        2
    );
    query("同名", "--plan", false);
    query("sum.rs:4", "--plan", false);
    for target in ["sum.rs:2-3", "[[proof:claim]]", "eq:one", "claim"] {
        assert_eq!(query(target, "--plan", true)["cards"], first["cards"]);
    }
    assert_eq!(first, query("例を解く", "--plan", true));
    put(root, "code/sum.rs", "a\nb\nchanged\n");
    assert_ne!(
        first["plan_id"],
        query("例を解く", "--plan", true)["plan_id"]
    );
    assert_eq!(
        fs::read_to_string(root.join("pool/demo/claim.md")).unwrap(),
        claim
    );
    assert!(!root.join("out").exists() && !root.join("called").exists());
    #[cfg(unix)]
    {
        fs::rename(root.join("code/sum.rs"), root.join("saved")).unwrap();
        std::os::unix::fs::symlink("../saved", root.join("code/sum.rs")).unwrap();
        query("claim", "--plan", false);
    }
}

#[test]
fn pending_round_pins_original_units_outputs_and_independent_reviews() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pending = |ok| method(root, &["rounds", "--job", "job"], ok);
    let sha256 = sha("%PDF-demo");
    put(root, "paper.pdf", "%PDF-demo");
    put(
        root,
        "job/source.json",
        &json!({"pdf":root.canonicalize().unwrap().join("paper.pdf"),"sha256":sha256,"pages":2})
            .to_string(),
    );
    assert_eq!(pending(true)["stage"], "plan");
    let mut unit = json!({"id":"intro","first":2,"last":2,"goal":"前提"});
    let plan = |unit: &Value| {
        put(
            root,
            "job/plan.json",
            &json!({"sha256":sha256,"units":[unit]}).to_string(),
        )
    };
    plan(&unit);
    pending(false);
    unit["first"] = json!(1);
    plan(&unit);
    let task = pending(true);
    assert_eq!(task["stage"], "write");
    // Python rounds.pending hashes sorted, space-separated ASCII JSON.
    assert_eq!(
        task["basis"],
        "1d42a55bcf8e98f06540eaa07aa26f545fb2a0516b89223f8d24b74b0e44f16a"
    );
    put(root, "notes.md", "review");
    put(root, "text.md", "chapter");
    let accept = |task: &Value, worker: &str| {
        let stage = task["stage"].as_str().unwrap();
        let id = task["unit"]["id"].as_str().unwrap();
        let mut receipt = json!({"stage":stage,"unit":id,"basis":task["basis"],"model":"gpt-6.2-sol","worker":worker,"result":"pass",
            "report":"notes.md","files":{"notes.md":sha("review"),"text.md":sha("chapter")}});
        if stage == "assemble" {
            for key in ["faithful", "reader", "appendices", "lecture", "checks"] {
                let name = format!("{key}.txt");
                put(root, &name, key);
                receipt[key] = json!(name);
                receipt["files"][name] = json!(sha(key));
            }
        }
        put(
            root,
            &format!("job/accepted/{id}/{stage}.json"),
            &receipt.to_string(),
        );
    };
    accept(&task, "author");
    let review = pending(true);
    assert_eq!(review["stage"], "review");
    accept(&review, "author");
    pending(false);
    accept(&review, "reader");
    assert_eq!(pending(true)["stage"], "assemble");
    accept(&pending(true), "editor");
    assert_eq!(pending(true)["stage"], "inspect");
    accept(&pending(true), "inspector");
    assert_eq!(pending(true)["stage"], "checked");
    put(root, "checks.txt", "modified");
    assert_eq!(pending(true)["stage"], "assemble");
    put(root, "text.md", "edited");
    assert_eq!(pending(true)["stage"], "write");
    put(root, "paper.pdf", "%PDF-new");
    pending(false);
    assert!(root.join("job/accepted/paper/inspect.json").is_file());
}

#[test]
fn legacy_lecture_names_resolve_to_replayable_addresses_in_reading_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(root, "harness.toml", "[reader]\n");
    let route = "textbook: {start: 7}\nsections:\n- id: sum\n  title: 級数\n  items: [base, bound]\n- id: next\n  title: 次章\n  items: [trick]\n";
    put(root, "route/main/route.yaml", route);
    put(
        root,
        "pool/demo/base.md",
        r#"---
id: base
kind: claim
form: definition
title: 和
terms: [[わ, 合計, Sum]]
equations: {a: 下界, z: 上界}
---
## 補足
$$x>0 \label{eq:a}$$
## 内容
$$x<1 \label{eq:z}$$
"#,
    );
    put(
        root,
        "pool/demo/bound.md",
        "---\nid: bound\nkind: claim\nform: theorem\ntitle: 収束\n---\n## 証明\nProof.\n",
    );
    put(root, "pool/demo/trick.md", "---\nid: trick\nkind: claim\nform: example\ntitle: 合計\nterms: [[べーす, 基礎, base]]\nequations: {c: 上界}\n---\n## 内容\n$$x=2 \\label{eq:c}$$\n");
    let query = |q, flag, ok| {
        method(
            root,
            &["excerpt", "--route", "main", "--target", q, flag],
            ok,
        )
    };
    for (alias, address) in [
        ("[[§ ７]]", "sec:sum"),
        ("第7小節", "sec:sum"),
        ("8下位節", "sec:next"),
        ("講義 定義 7.1", "base"),
        ("わ", "base"),
        ("ＳＵＭ", "base"),
        ("定理７．２（収束）", "bound"),
        ("定理 7.2 の証明", "proof:bound"),
        ("講義の式（７．１）", "eq:z"),
        ("下界", "eq:a"),
        ("(7.2)", "eq:a"),
        ("式(8.1)", "eq:c"),
    ] {
        let plan = query(alias, "--plan", true);
        assert_eq!(plan["target"]["focus"], address, "{alias}");
        assert_eq!(plan, query(address, "--plan", true));
    }
    for alias in ["合計", "上界"] {
        query(alias, "--plan", false);
        assert_eq!(query(alias, "--suggest", true).as_array().unwrap().len(), 2);
    }
    put(
        root,
        "route/main/route.yaml",
        &route.replace("start: 7", "start: 7, paper: source"),
    );
    query("定理7.2", "--plan", false);
    query("式(7.2)", "--plan", false);
    query("proof:bound", "--plan", true);
}

#[test]
fn code_selectors_disambiguate_sources_before_lines_and_validate_endpoints() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(root, "harness.toml", "[reader]\n");
    put(
        root,
        "route/main/route.yaml",
        "sections:\n- items: [step-a, step-b, step-c]\n",
    );
    for src in ["left", "right"] {
        put(
            root,
            &format!("src/{src}.md"),
            &format!("---\nid: {src}\nkind: source\ncode_root: {src}\n---\n"),
        );
        put(root, &format!("{src}/src/sum.rs"), "a\nb\n\nd\ne\nf\n");
    }
    for (id, src, first, last, notes) in [
        (
            "step-a",
            "left",
            1,
            5,
            "## 擬似コード\n1-4 | Initialize\n5 | End",
        ),
        (
            "step-b",
            "right",
            4,
            6,
            "## 行別解説\n計算 | Add | [[base]]\n4 | First\n6 | Last",
        ),
        ("step-c", "left", 2, 2, ""),
    ] {
        put(root, &format!("pool/demo/{id}.md"), &format!("---\nid: {id}\nkind: step\ncode: {{src: {src}, file: src/sum.rs, lines: [{first}, {last}]}}\n---\n{notes}\n"));
    }
    let query = |q, flag, ok| {
        method(
            root,
            &["excerpt", "--route", "main", "--target", q, flag],
            ok,
        )
    };
    for bad in [
        "sum.rs:1",
        "src/sum.rs:1",
        "left/src/sum.rs:1-5",
        "left/src/sum.rs:2",
        "right/src/sum.rs:5",
        "line-step-b-5",
        "line-step-a-3",
        "line-step-a-6",
        "left/src/sum.rs:3",
        "right/src/sum.rs:6-4",
        "../left/src/sum.rs:4",
        "LEFT/src/sum.rs:4",
    ] {
        query(bad, "--plan", false);
    }
    let plan = query("[[code:line-step-a-2]]", "--plan", true);
    assert_eq!(plan["target"]["ids"], json!(["step-a"]));
    assert_eq!(plan["target"]["lines"], json!([2, 2]));
    assert_eq!(plan, query("line-step-a-2", "--plan", true));
    let plan = query("./left/src/sum.rs： 4 – 5", "--plan", true);
    assert_eq!(plan["target"]["file"], "src/sum.rs");
    assert_eq!(plan, query("left/src/sum.rs:4-5", "--plan", true));
    assert_eq!(
        query("sum.rs", "--suggest", true).as_array().unwrap().len(),
        3
    );
}
