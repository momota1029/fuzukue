// Synthetic dependency chain used by the Toryo and GPUI citation fixtures.
fn install_review_cards(root: &std::path::Path, excerpt_line: usize) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    use std::fs;
    for dir in [
        "method/pool/toy",
        "method/runs",
        "writing/cards/expl",
        "book/pool/toy",
        "search",
    ] {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::write(root.join("search/spacing.yaml"),
        "count: 2\nids_file: search/spacing-ids.txt\ndecisions:\n  W1: {decision: exclude, reason: no comparison}\n  W2: {decision: include}\n")?;
    fs::write(root.join("search/spacing-ids.txt"), "W1\nW2\n")?;
    fs::write(root.join("method/pool/toy/compare.md"),
        "---\nid: compare\nkind: step\nrequires: [lit:recall]\nevidence: [trial]\n---\n## 内容\nCompare the two intervals.\n")?;
    fs::write(root.join("method/pool/toy/trial.md"),
        "---\nid: trial\nkind: run\ncommand: [never-execute, trial]\nfiles: [input.csv]\n---\n## 内容\nCompare the saved scores.\n")?;
    fs::write(
        root.join("method/runs/trial.json"),
        r#"{"id":"trial","command":["never-execute","trial"],"cwd":".","date":"2026-04-02","exit":0,"stdout_fp":"1234abcd","files":{"input.csv":"0123abcd"},"stdout":"private output","stderr":"private log"}"#,
    )?;
    fs::write(root.join("writing/cards/expl/summary.md"),
        "---\nid: summary\nkind: explanation\nevidence: [method:compare]\nevidence_anchors: {method:compare: abcdef01}\n---\nLonger intervals helped one group.\n")?;
    let sha = Sha256::digest(r"We follow \citet{cepeda2006} for the spacing schedule.");
    fs::write(root.join("book/pool/toy/lesson.md"), format!(
        "---\nid: lesson\nkind: claim\nreferences: [writing:summary]\nexcerpt:\n  path: chapter.tex\n  first_line: {excerpt_line}\n  last_line: {excerpt_line}\n  sha256: {sha:x}\n  citation: cepeda2006\n---\n## 本文\nWhich interval should we use?\n"))?;
    Ok(())
}
