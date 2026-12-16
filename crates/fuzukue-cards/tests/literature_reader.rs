use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn corpus() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    fs::create_dir_all(p.join("pool/records")).unwrap();
    fs::write(p.join("harness.toml"), "name='Geometry'\n").unwrap();
    fs::write(
        p.join("pool/items.yaml"),
        "- id: arc\n- id: chord\n- id: angle\n",
    )
    .unwrap();
    fs::write(p.join("pool/records/broken.yaml"), "[[").unwrap();
    tmp
}
fn invoke(p: &Path, args: &[&str], success: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .current_dir(p)
        .env("PATH", "")
        .args(["--root", ".", "literature"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{out:?}");
    if success {
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        assert!(out.stdout.is_empty());
        Value::Null
    }
}
#[test]
fn excerpt_order_is_revision_guarded_and_never_replaces_original_yaml() {
    let tmp = corpus();
    let p = tmp.path();
    let original = p.join("pool/excerpts.yaml");
    let old="# editor's annotation\n- id: sections\n  label: Geometry\n  from: {level: [intro]}\n  items: [angle, arc]\n  dropped: [chord]\n  note: preserve me\n";
    fs::write(&original, old).unwrap();
    let before = invoke(p, &["excerpt", "show", "sections"], true);
    let rev = before["revision"].as_str().unwrap();
    invoke(
        p,
        &[
            "excerpt",
            "add",
            "sections",
            "--expected",
            rev,
            "chord",
            "missing",
        ],
        false,
    );
    let after = invoke(
        p,
        &[
            "excerpt",
            "add",
            "sections",
            "--expected",
            rev,
            "chord",
            "arc",
        ],
        true,
    );
    assert_eq!(after["excerpt"]["items"], json!(["angle", "arc", "chord"]));
    assert_eq!(after["excerpt"]["dropped"], json!([]));
    invoke(
        p,
        &["excerpt", "drop", "sections", "--expected", rev, "angle"],
        false,
    );
    let rev = after["revision"].as_str().unwrap();
    let path = fs::read_dir(p.join("pool/fuzukue-excerpts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved = fs::read(&path).unwrap();
    let repeat = invoke(
        p,
        &["excerpt", "add", "sections", "--expected", rev, "chord"],
        true,
    );
    assert_eq!(repeat["changed"], false);
    assert_eq!(fs::read(&path).unwrap(), saved);
    let dropped = invoke(
        p,
        &[
            "excerpt",
            "drop",
            "sections",
            "--expected",
            rev,
            "angle",
            "arc",
        ],
        true,
    );
    assert_eq!(dropped["excerpt"]["dropped"], json!(["angle", "arc"]));
    assert_eq!(dropped["excerpt"]["items"], json!(["chord"]));
    assert_eq!(fs::read_to_string(&original).unwrap(), old);
    invoke(p, &["excerpt", "create", "new", "arc"], true);
    invoke(p, &["excerpt", "create", "new"], false);
    assert_eq!(
        invoke(p, &["excerpt"], true)["excerpts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    fs::write(&original, old.replace("Geometry", "Edited")).unwrap();
    invoke(p, &["excerpt", "show", "sections"], false);
}
#[test]
fn comments_are_idempotent_and_daily_files_are_read_only() {
    let tmp = corpus();
    let p = tmp.path();
    let notes = p.join("reviews/comments");
    fs::create_dir_all(&notes).unwrap();
    let legacy = "## 17:12:00\n\nKeep this\n";
    fs::write(notes.join("2025-10-06.md"), legacy).unwrap();
    assert_eq!(
        invoke(p, &["comments", "--read", "2025-10-06.md"], true)["text"],
        legacy
    );
    fs::write(p.join("draft.md"), "**A** $x$\n").unwrap();
    let args = ["comments", "--save", "draft.md"];
    let new = invoke(p, &args, true);
    assert_eq!(new["created"], true);
    assert_eq!(invoke(p, &args, true)["created"], false);
    let name = new["file"].as_str().unwrap();
    assert_eq!(
        invoke(p, &["comments", "--read", name], true)["text"],
        "**A** $x$\n"
    );
    assert_eq!(
        invoke(p, &["comments"], true)["files"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    fs::write(notes.join(name), "user edit").unwrap();
    invoke(p, &args, false);
    assert_eq!(fs::read_to_string(notes.join(name)).unwrap(), "user edit");
    assert_eq!(
        fs::read_to_string(notes.join("2025-10-06.md")).unwrap(),
        legacy
    );
    invoke(p, &["comments", "--read", "../../draft.md"], false);
    fs::write(p.join("draft.md"), "   ").unwrap();
    invoke(p, &args, false);
}
#[cfg(unix)]
#[test]
fn writes_cannot_follow_symlinks() {
    let tmp = corpus();
    let p = tmp.path();
    let dest = tempfile::tempdir().unwrap();
    for k in ["reviews", "pool/fuzukue-excerpts"] {
        std::os::unix::fs::symlink(dest.path(), p.join(k)).unwrap();
    }
    fs::write(p.join("draft.md"), "A").unwrap();
    invoke(p, &["comments", "--save", "draft.md"], false);
    invoke(p, &["excerpt", "create", "new", "arc"], false);
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
}

#[test]
fn citation_screen_distinguishes_support_from_counterevidence_and_does_not_echo_text() {
    let tmp = corpus();
    let p = tmp.path();
    for dir in ["src", "pool/claims"] {
        fs::create_dir_all(p.join(dir)).unwrap();
    }
    fs::write(p.join("src/geometry.md"), "---\nid: geometry\n---\n").unwrap();
    fs::write(p.join("pool/records/broken.yaml"),"- id: first\n  src: geometry\n  finding: 'ABC 3 cm'\n  note: 35%\n- id: second\n  src: geometry\n  finding: '35% 4cm'\n").unwrap();
    fs::write(p.join("pool/claims/angle.md"),"---\nid: angle\nsupports: [first]\nagainst: [second]\n---\nABC 3cm, 35%, 4cm [[X123]]. Private text.").unwrap();
    let check = invoke(p, &["grounding", "angle"], true);
    let row = &check["claims"][0];
    assert_eq!(row["unmatched"], 2);
    assert_eq!(row["counterevidence"], 1);
    assert_eq!(row["byte_offsets"], json!([9, 14]));
    assert_eq!(check["review_required"], true);
    assert!(!check.to_string().contains("Private"));
    assert!(!p.join("pool/reviews.yaml").exists());
}
