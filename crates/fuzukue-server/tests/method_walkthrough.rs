#![cfg(unix)]

//! Synthetic fixtures for both Method walkthrough wire formats.
use std::{fs, path::Path, process::Command};

fn put(root: &Path, path: &str, value: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, value).unwrap();
}

// Both pins were computed independently using sorted, UTF-8 Python JSON.
const SHORT: &str = "      bridge: Short proof.\n      fingerprint: 'e0261411'";
const STRUCTURED: &str = r#"      purpose: 'Check <input>.'
      reading: {increase: Read the premise.}
      bridge:
      - {id: finish, line: 3, text: Last line., math: increase}
      - {id: start, line: 1, through: 2, text: First lines.}
      fingerprint: '93113084'"#;

fn reader(walk: &str) -> (String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(
        root,
        "harness.toml",
        "[reader]\nclaim_readings='claims.yaml'\nrequire_code_walkthroughs=true\n",
    );
    put(
        root,
        "route/sample/route.yaml",
        "sections:\n- items: [add]\n",
    );
    put(root, "code/add.txt", "input\nx + 1\noutput\n");
    put(
        root,
        "src/program.md",
        "---\nid: program\nkind: source\ncode_root: code\n---\n",
    );
    put(root, "pool/test/add.md", "---\nid: add\nkind: step\ntitle: Add\ncode: {src: program, file: add.txt, lines: [1, 3]}\n---\n## 説明\nIncrement.\n");
    put(
        root,
        "claims.yaml",
        r#"sample-step:
- id: increase
  kind: math
  title: Increase
  statement: Increasing.
  reason: Order.
  formula: 'x:\mathbb{R} :: @x<@x+1'
- id: compute
  kind: code
  title: Compute
  basis: [increment]
  statement: Increment.
  reason: Add one.
  formula: 'x:\mathbb{R} :: \op{ReturnedValue}(@x)=@x+1'
"#,
    );
    let text = format!(
        r#"---
id: map-test
kind: map
title: Test
passages:
- id: sample-step
  at: {{section: "1", paragraph: 1}}
  summary: Add
  links:
  - role: code
    card: add
    key: increment
    line: 1
    through: 3
    text: Add
    walkthrough:
      claim: compute
      math: [increase]
{walk}
  reading: [{{ref: increment}}]
---
## 対応
Example.
"#
    );
    let map = "route/sample/map/map-test.md";
    put(root, map, &text);
    let result = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .env("HOME", root)
        .env("PATH", "")
        .current_dir(root)
        .args([
            "research-harness",
            "method",
            "--root",
            ".",
            "reader",
            "--route",
            "sample",
        ])
        .output()
        .unwrap();
    let diagnostics = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{diagnostics}");
    assert_eq!(fs::read_to_string(root.join(map)).unwrap(), text);
    (
        diagnostics,
        fs::read_to_string(root.join("out/sample-route-only/index.html")).unwrap(),
    )
}

#[test]
fn both_formats_retain_their_original_pins_and_explanations() {
    for walk in [SHORT, STRUCTURED] {
        let (diagnostics, html) = reader(walk);
        assert!(
            !diagnostics.contains("CLAIM-READING")
                && !diagnostics.contains("STALE-PASSAGE")
                && !diagnostics.contains("READER-WALKTHROUGH"),
            "{diagnostics}"
        );
        if walk == SHORT {
            assert!(html.contains("Short proof."));
        } else {
            assert!(html.contains("Check &lt;input&gt;.") && html.contains("Read the premise."));
            assert!(html.contains("code.html#c-add-L3"));
            assert!(html.find("Last line.").unwrap() < html.find("First lines.").unwrap());
        }
    }
}

#[test]
fn changed_purpose_reading_or_bridge_requires_new_review() {
    for old in ["Check <input>.", "Read the premise.", "Last line."] {
        let (diagnostics, _) = reader(&STRUCTURED.replace(old, "Revised."));
        assert!(
            diagnostics.contains("STALE-PASSAGE") && !diagnostics.contains("CLAIM-READING"),
            "{diagnostics}"
        );
    }
}

#[test]
fn unrelated_references_duplicate_ids_bad_spans_and_mixed_schemas_are_rejected() {
    for bad in [
        STRUCTURED.replace("purpose:", "other:"),
        STRUCTURED.replace("increase: Read", "missing: Read"),
        STRUCTURED.replace("math: increase", "math: compute"),
        STRUCTURED.replace("math: increase", "book: increment"),
        STRUCTURED.replace("id: finish", "id: start"),
        STRUCTURED.replace("line: 3", "line: 4"),
        STRUCTURED.replace("through: 2", "through: 3"),
        STRUCTURED.replace("text: Last line.", "text: ''"),
        STRUCTURED.replace("id: finish", "extra: true, id: finish"),
        format!("{SHORT}\n      purpose: Mixed"),
    ] {
        let (diagnostics, html) = reader(&bad);
        assert!(
            diagnostics.contains("CLAIM-READING"),
            "{bad}\n{diagnostics}"
        );
        assert!(!html.contains("class=\"method-step\""));
    }
}
