use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}
fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    write(
        tmp.path(),
        "slides/deck.toml",
        "kind = 'slides'\ntitle = 'Test'\n[slides]\ntheme = 'Madrid'\n",
    );
    write(tmp.path(), "slides/structure.yaml", "sections:\n- title: First\n  frames:\n  - b\n  - {frame: Mixed, cards: [a], tex: extra.tex}\n- title: Second\n  frames:\n  - c\n");
    write(tmp.path(), "slides/extra.tex", "Extra fragment.\n");
    for id in ["a", "b", "c"] {
        write(
            tmp.path(),
            &format!("slides/cards/def/{id}/card.md"),
            &format!("---\nid: {id}\nkind: definition\ntitle: {id}\n---\n"),
        );
        write(
            tmp.path(),
            &format!("slides/cards/def/{id}/statement.tex"),
            &format!("Content {id}.\n"),
        );
    }
    tmp
}
fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .env("PATH", "")
        .arg("--root")
        .arg(root)
        .arg("slide")
        .args(args)
        .output()
        .unwrap()
}
fn output(result: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    )
}
#[test]
fn anchors_order_and_overwrite() {
    let tmp = fixture();
    let root = tmp.path();
    assert!(!cli(root, &["check", "slides"]).status.success());
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    assert!(cli(root, &["check", "slides"]).status.success());
    let out = cli(root, &["export", "slides", "--out", "deck.tex"]);
    assert!(out.status.success(), "{}", output(&out));
    let tex = fs::read_to_string(root.join("deck.tex")).unwrap();
    let positions: Vec<_> = ["slide-id: b", "slide-id: a", "slide-id: c"]
        .iter()
        .map(|s| tex.find(s).unwrap())
        .collect();
    assert!(positions[0] < positions[1] && positions[1] < positions[2]);
    assert!(tex.contains("Extra fragment."));
    assert!(!cli(root, &["export", "slides", "--out", "deck.tex"])
        .status
        .success());
    assert_eq!(tex, fs::read_to_string(root.join("deck.tex")).unwrap());
}
#[test]
fn stale_and_invalid_paths() {
    let tmp = fixture();
    let root = tmp.path();
    assert!(!cli(root, &["anchor", "slides", "missing"]).status.success());
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    write(root, "slides/cards/def/a/statement.tex", "Changed.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(!check.status.success());
    assert!(output(&check).contains("stale or unanchored a"));
    assert!(!cli(root, &["export", "slides", "--out", "stale.tex"])
        .status
        .success());
    assert!(cli(root, &["anchor", "slides", "a"]).status.success());
    assert!(!cli(root, &["export", "slides", "--out", "../escape.tex"])
        .status
        .success());
    write(
        root,
        "slides/structure.yaml",
        "sections:\n- title: Bad\n  frames:\n  - {frame: Bad, tex: ../../escape.tex}\n",
    );
    assert!(!cli(root, &["check", "slides"]).status.success());
}

#[test]
fn source_ranges_and_fragment_revisions() {
    let tmp = fixture();
    let root = tmp.path();
    write(root, "slides/source.txt", "Original source.\n");
    write(
        root,
        "slides/cards/def/b/card.md",
        "---\nid: b\nkind: definition\ntitle: b\nsource: source.txt:1-1\n---\n",
    );
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    write(root, "slides/source.txt", "Changed source.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(!check.status.success());
    assert!(output(&check).contains("stale or unanchored b"));
    write(root, "slides/extra.tex", "Changed fragment.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(output(&check).contains("stale or unanchored tex:extra.tex"));
    fs::remove_file(root.join("slides/source.txt")).unwrap();
    let check = cli(root, &["check", "slides"]);
    assert!(output(&check).contains("missing source"));
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let destination = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}

#[test]
fn levy_sample_namespaced_cards() {
    let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lab");
    copy_tree(&sample, tmp.path());
    let root = tmp.path();
    let anchored = cli(root, &["anchor", "slides/levy-talk", "--all"]);
    assert!(anchored.status.success(), "{}", output(&anchored));
    let exported = cli(root, &["export", "slides/levy-talk", "--out", "slides.tex"]);
    assert!(exported.status.success(), "{}", output(&exported));
    let tex = fs::read_to_string(root.join("slides.tex")).unwrap();
    assert!(tex.contains("slide-id: lf:def-mm-space"));
    assert!(tex.contains("slide-id: tex:motivation.tex"));
    assert!(tex.contains("\\section{球面での例}"));
    assert!(tex.contains("\\end{document}"));
}
