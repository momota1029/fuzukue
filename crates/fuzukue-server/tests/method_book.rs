#![cfg(unix)]

//! Legacy Method links must use the exact proof and version chosen by the Book route.
use fuzukue_cards::book_harness::RouteEvidence;
use std::{fs, process::Command};

#[test]
fn method_routes_use_selected_proof_and_reject_missing_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let write = |name: &str, text: &str| {
        let p = root.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    };
    fs::create_dir(root.join(".agents")).unwrap();
    write(
        "reading/Method/harness.toml",
        "[book_harnesses.math]\nroot='local/Book'\nroute='course'\n",
    );
    let map = "reading/Method/route/paper/map/outline.md";
    write(
        map,
        r#"---
id: outline
kind: map
passages:
- id: sample
  at: {section: "1", paragraph: 1}
  summary: Example
  links:
  - {role: book, card: 'math:claim', key: fact, text: Theorem}
  reading: [{ref: fact}]
---
## 対応
Keep this note.
"#,
    );
    let course = "local/Book/route/course/route.yaml";
    write(
        course,
        "sections: [{items: [{card: claim, proof: demo}]}]\n",
    );
    write(
        "local/Book/pool/math/claim.md",
        "---\nid: claim\nkind: A2\n---\n## 結論\nCorrect.\n## 備考\nNot for publication.\n",
    );
    write(
        "local/Book/pool/math/other.md",
        "---\nid: other\nkind: A3\nproves: claim\nowner: true\n---\n## Steps\nAlternate.\n",
    );
    let demo = "local/Book/pool/math/demo.md";
    let proof = "---\nid: demo\nkind: A3\nproves: claim\n---\n## Steps\nSelected.\n";
    write(demo, proof);
    let anchor = || {
        Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .args(["research-harness", "method", "--root"])
            .arg(root.join("reading/Method"))
            .args(["anchor", "outline"])
            .env("PATH", "")
            .output()
            .unwrap()
    };
    let result = anchor();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let pinned = fs::read_to_string(root.join(map)).unwrap();
    // Independent SHA-256 of compact JSON [route, [[card, full fingerprint, pins], ...]].
    let expected = "sha256:7a4f83b82225c3d4223ae45d727a80b151457571e03c02cf5fc0180ed2d1c35a";
    assert!(pinned.contains(expected) && pinned.contains("Keep this note."));
    let path = root.join("local/Book");
    let mut versions = RouteEvidence::default();
    assert_eq!(
        versions.version(&root, &path, "course", "claim").unwrap(),
        expected
    );
    let excerpt = versions.excerpt(&path, "course", "claim").unwrap();
    assert_eq!(excerpt["proof_id"], "demo");
    assert_eq!(excerpt["proof"], "Selected.");
    assert_eq!(excerpt["statement"], "Correct.");
    write(demo, &proof.replace("Selected.", "Modified."));
    assert!(versions.excerpt(&path, "course", "claim").is_err());
    assert_ne!(
        RouteEvidence::default()
            .version(&root, &path, "course", "claim")
            .unwrap(),
        expected
    );
    write(
        course,
        "sections: [{items: [{card: claim, proof: omit}]}]\n",
    );
    assert!(!anchor().status.success());
    assert_eq!(fs::read_to_string(root.join(map)).unwrap(), pinned);
}
