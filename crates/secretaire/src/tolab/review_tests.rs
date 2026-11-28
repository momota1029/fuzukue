use super::*;

#[test]
fn imports_paper_metadata_and_review_originals_without_creating_submissions() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("labo");
    let dest = root.path().join("lab");
    let paper = source.join("writing/synthetic");
    let metadata = r#"
title = "A synthetic manuscript"
type = "paper"
status = "revision"
summary = "Synthetic summary"
next = "Address referee comments"
journal = "Sample Journal"
journal_targets = ["Sample Journal", "Another Journal"]
arxiv = "0000.00000"
arxiv_submission_date = "2026-01-01"
doi = "10.0000/example"
bibkey = "example"
depends_on = ["nonexistent"]
diff_baseline = "a-revision"
"#;
    write(&paper.join("meta.toml"), metadata)?;
    write(&paper.join("main.tex"), "\\documentclass{article}\n")?;
    write(&paper.join("build/main.pdf"), b"%PDF-1.4\n")?;
    let originals: &[(&str, &[u8])] = &[
        ("review/referee.pdf", b"%PDF-1.4\nSynthetic attachment\n"),
        ("review/round-2/response.tex", b"Synthetic TeX response.\n"),
        ("revision-notes.md", b"Synthetic notes.\n"),
        ("review/unsupported.zip", b"opaque fixture"),
    ];
    for (path, bytes) in originals {
        write(&paper.join(path), bytes)?;
    }
    let other = source.join("writing/metadata-only");
    write(&other.join("meta.toml"), b"broken = [")?;
    symlink(root.path(), paper.join("review/symlink.pdf"))?;

    let preview = invoke(&source, &dest, None)?;
    assert!(preview.contains("depends_on") && preview.contains("diff_baseline"));
    assert!(preview.contains("unsupported.zip") && preview.contains("no review material link"));
    assert!(preview.contains("metadata-only/meta.toml") && preview.contains("not readable TOML"));
    assert!(preview.contains("Unmapped: \"writing/synthetic/review/symlink.pdf\""));
    invoke(&source, &dest, Some(id(&preview)))?;

    let deck = dest.join("papers/synthetic");
    assert_eq!(disk::read_to_string(deck.join("source/meta.toml"))?, metadata);
    assert_eq!(disk::read_to_string(dest.join("papers/metadata-only/source/meta.toml"))?, "broken = [");
    for (path, bytes) in originals {
        assert_eq!(disk::read(deck.join("source").join(path))?.as_slice(), *bytes);
    }
    assert!(!deck.join("submissions").exists());
    let cfg = fuzukue_cards::DeckConfig::read(&deck)?;
    assert_eq!(cfg.meta.title, "A synthetic manuscript");
    assert_eq!(cfg.meta.status, "revision");
    assert_eq!(cfg.meta.outputs, [PathBuf::from("build/main.pdf")]);
    assert_eq!(cfg.meta.publication.journal_targets, ["Sample Journal", "Another Journal"]);
    assert_eq!(cfg.meta.publication.arxiv_submission_date, "2026-01-01");
    assert_eq!(cfg.meta.publication.doi, "10.0000/example");

    let fuzukue_proto::ServerEvent::Document { title, paper: Some(info), .. } =
        crate::cards::document_for_deck(&deck, None)
    else {
        panic!("expected paper details");
    };
    assert_eq!(title, cfg.meta.title);
    assert_eq!(info.status, cfg.meta.status);
    assert_eq!(info.summary, "Synthetic summary");
    assert_eq!(info.next, "Address referee comments");
    assert_eq!(info.publication, cfg.meta.publication);
    assert_eq!(info.review_materials, [
        "source/review/referee.pdf",
        "source/review/round-2/response.tex",
        "source/revision-notes.md",
    ]);

    let mut deck_toml: toml::Table = toml::from_str(&disk::read_to_string(deck.join("deck.toml"))?)?;
    symlink(&source, deck.join("external-review"))?;
    deck_toml.insert("review_materials".into(), toml::Value::try_from([
        "source/revision-notes.md",
        "source/revision-notes.md",
        "../metadata-only/source/meta.toml",
        "external-review/writing/synthetic/revision-notes.md",
        "source/review",
        "missing.md",
    ])?);
    write(&deck.join("deck.toml"), toml::to_string(&deck_toml)?)?;
    let fuzukue_proto::ServerEvent::Document { paper: Some(info), .. } =
        crate::cards::document_for_deck(&deck, None)
    else {
        panic!("expected paper details");
    };
    assert_eq!(info.review_materials, ["source/revision-notes.md"]);
    Ok(())
}
