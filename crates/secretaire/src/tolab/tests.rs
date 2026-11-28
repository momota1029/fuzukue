use std::fs as disk;
use std::os::unix::fs::symlink;

use super::*;
use crate::test_support::TestDir;

#[path = "review_tests.rs"]
mod review_tests;

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    disk::create_dir_all(path.parent().unwrap())?;
    disk::write(path, bytes)?;
    Ok(())
}

fn invoke(source: &Path, dest: &Path, id: Option<&str>) -> Result<String> {
    let mut output = Vec::new();
    run(source.into(), dest.into(), id.map(OsStr::new), Locale::supported("en").unwrap(), &mut output)?;
    Ok(String::from_utf8(output)?)
}

fn id(preview: &str) -> &str {
    preview.lines().find_map(|line| line.strip_prefix("Plan ID: ")).unwrap()
}

#[tokio::test]
async fn unicode_manuscript_survives_preview_apply_discovery_and_build() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("labo 原本");
    let dest = root.path().join("新しい lab");
    let title = "ガイド 原稿（試作）!";
    let nfd_title: String = title.nfd().collect();
    let name = "ガイド 主文 (案)";
    let nfd_name: String = name.nfd().collect();
    let original = source.join("writing").join(nfd_title);
    let main = original.join(format!("{nfd_name}.tex"));
    let tex = r"\documentclass{article}
\begin{document}
\input{節 資料/本文 (A).tex}
\end{document}
";
    write(&main, tex)?;
    write(&original.join("節 資料/本文 (A).tex"), "Synthetic section.\n")?;
    write(&source.join("output").join(format!("{name}.pdf")), b"%PDF-1.4\n")?;
    write(&source.join("skills/book-harness/SKILL.md"), "old contents")?;
    write(&source.join("skills/別のスキル/SKILL.md"), "manual")?;
    write(&source.join("threads/secret.tex"), "excluded")?;
    write(&source.join("references/資料/別.tex"), "unmapped")?;
    symlink(root.path(), original.join("outside"))?;
    symlink(&main, original.join("alias.tex"))?;

    let preview = invoke(&source, &dest, None)?;
    assert_eq!(preview, invoke(&source, &dest, None)?);
    assert!(preview.contains(title) && preview.contains("book-harness") && preview.contains("別のスキル"));
    assert!(preview.contains("Unmapped: \"threads\"") && !preview.contains("secret.tex"));
    assert!(!dest.exists());
    let plan_id = id(&preview);
    assert!(invoke(&source, &dest, Some("invalid")).is_err());
    assert!(!dest.exists());
    invoke(&source, &dest, Some(plan_id))?;
    assert!(invoke(&source, &dest, Some(plan_id))?.contains("Already applied"));
    let records = dest.join(".fuzukue/threads");
    write(&records.join("synthetic.md"), "workspace changed after conversion")?;
    assert!(invoke(&source, &dest, Some(plan_id)).is_err());
    disk::remove_dir_all(&records)?;

    let deck = format!("papers/{title}");
    let out = dest.join(&deck);
    assert_eq!(disk::read(&main)?, tex.as_bytes());
    assert!(!out.join("source/alias.tex").exists());
    assert!(!out.join("source/outside").exists());
    assert!(!dest.join("threads").exists());
    assert_eq!(workspace_layout::Layout::read(&dest)?, workspace_layout::Layout::Private);
    assert_eq!(disk::read_to_string(dest.join(".gitignore"))?, workspace_layout::IGNORE_RULES);
    assert!(dest.join("rule-packs/lab-equivalents/skills/book-harness/SKILL.md").is_file());
    assert!(!dest.join("rule-packs/lab-equivalents/skills/別のスキル").exists());
    let cfg = fuzukue_cards::DeckConfig::read(&out)?;
    assert_eq!(cfg.meta.title, title);
    let relative_pdf = format!("{deck}/build/{nfd_name}.pdf");
    let fuzukue_proto::ServerEvent::Artifacts { pdfs, .. } = crate::cards::artifacts(&dest) else {
        panic!("expected artifact snapshot");
    };
    assert_eq!(pdfs.iter().map(|s| nfc(s)).collect::<Vec<_>>(), [nfc(&relative_pdf)]);
    let tabs = crate::workspace::scan(&dest, &pdfs);
    assert_eq!(tabs.len(), 1);
    assert_eq!(nfc(tabs[0].deck.as_deref().unwrap()), deck);
    assert_eq!(tabs[0].title, title);
    assert_eq!(tabs[0].papers[0].pdfs.iter().map(|p| nfc(p)).collect::<Vec<_>>(), [nfc(&relative_pdf)]);
    let manifest: serde_json::Value = serde_json::from_slice(&disk::read(dest.join(MANIFEST))?)?;
    assert!(manifest["files"].as_array().unwrap().iter().any(|entry| {
        entry["path"].as_str().is_some_and(|path| nfc(path) == nfc(&relative_pdf))
            && entry["sha256"] == digest(b"%PDF-1.4\n")
    }));

    if crate::test_support::tex::ready("uplatex", &["latexmk", "dvipdfmx"])? {
        // Force a fresh PDF and exercise TeX's filename handling, including the
        // manuscript working directory, output directory and relative input.
        disk::remove_file(dest.join(&relative_pdf))?;
        let built = crate::build::build(&dest, &deck).await?;
        assert!(built.ok, "{}", built.log);
        assert_eq!(nfc(&built.pdf), nfc(&relative_pdf));
        assert!(disk::read(dest.join(built.pdf))?.starts_with(b"%PDF-"));
    }
    Ok(())
}

#[test]
fn changed_source_and_destination_are_rejected_without_replacing_anything() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("原本");
    let dest = root.path().join("nested/移行先");
    let main = source.join("原稿.tex");
    write(&main, "before")?;
    let preview = invoke(&source, &dest, None)?;
    assert!(!dest.parent().unwrap().exists());
    write(&main, "after")?;
    assert!(invoke(&source, &dest, Some(id(&preview))).is_err());
    assert!(!dest.parent().unwrap().exists());
    let preview = invoke(&source, &dest, None)?;
    assert!(invoke(&source, &root.path().join("別の保存先"), Some(id(&preview))).is_err());
    invoke(&source, &dest, Some(id(&preview)))?;
    let copied = dest.join("papers/原本/source/原稿.tex");
    write(&dest.join("手書き.txt"), "keep")?;
    assert!(invoke(&source, &dest, Some(id(&preview))).is_err());
    assert_eq!(disk::read_to_string(dest.join("手書き.txt"))?, "keep");
    disk::remove_file(dest.join("手書き.txt"))?;
    disk::remove_file(&copied)?;
    symlink(&main, &copied)?;
    assert!(invoke(&source, &dest, Some(id(&preview))).is_err());
    assert!(copied.is_symlink());
    assert_eq!(disk::read_to_string(main)?, "after");
    Ok(())
}

#[test]
fn rejects_symlink_ancestors_and_bounds_selected_files() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("原本");
    let pdf = source.join("読む.pdf");
    write(&pdf, "%PDF-1.4\n")?;
    let alias = root.path().join("別名");
    symlink(&source, &alias)?;
    assert!(invoke(&alias, &root.path().join("移行先"), None).is_err());
    assert!(invoke(&source, &alias.join("移行先"), None).is_err());
    assert!(invoke(&source, &source.join("移行先"), None).is_err());
    assert!(invoke(&source, root.path(), None).is_err());
    assert!(invoke(&source, &alias, None).is_err());
    assert!(argument_path(root.path().join("THREADS/private").into_os_string()).is_err());
    assert!(argument_path(root.path().join(".local/state/private").into_os_string()).is_err());
    let dest = root.path().join("新規");
    disk::OpenOptions::new().write(true).open(pdf)?.set_len(MAX_FILE + 1)?;
    let preview = invoke(&source, &dest, None)?;
    assert!(preview.contains("exceeds the 1 GiB per-file limit"), "{preview}");
    assert!(invoke(&source, &dest, Some(id(&preview))).is_err());
    assert!(!dest.exists());
    Ok(())
}

#[test]
fn normalized_collisions_and_tex_restrictions_are_explained() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("原本");
    let dest = root.path().join("移行先");
    write(&source.join("papers/ガイド/原稿.tex"), "first")?;
    write(&source.join("writing/カ\u{3099}イド/原稿.tex"), "second")?;
    write(&source.join("papers/記号#と%/主%文.tex"), "restricted")?;
    write(&source.join("papers/記号#と%/主%文.pdf"), "%PDF-1.4")?;
    write(&source.join("papers/曖昧/一.tex"), "ambiguous")?;
    write(&source.join("papers/曖昧/二.tex"), "ambiguous")?;
    write(&source.join("papers/読む/保存.pdf"), "%PDF-1.4")?;
    let preview = invoke(&source, &dest, None)?;
    assert!(preview.contains("Unicode or case-insensitive deck-name collision"), "{preview}");
    assert!(preview.contains("title retained as \"記号#と%\""), "{preview}");
    assert!(preview.contains("latexmk rejects"), "{preview}");
    assert!(preview.contains("曖昧") && preview.contains("no standalone TeX, paper cards, or local manuscript PDF"));
    invoke(&source, &dest, Some(id(&preview)))?;
    let mut configs = Vec::new();
    for deck in fuzukue_cards::find_decks(&dest) {
        let cfg = fuzukue_cards::DeckConfig::read(&deck)?;
        if cfg.meta.title == "記号#と%" {
            assert!(deck.file_name().unwrap().to_str().unwrap().starts_with("paper-"));
            assert!(cfg.meta.outputs[0].to_string_lossy().starts_with("build/tolab-root-"));
        }
        configs.push(cfg.meta.title);
    }
    configs.sort();
    assert_eq!(configs, ["ガイド", "ガイド", "記号#と%", "読む"]);
    assert!(aliased_paths(&[Path::new("節/ガ.txt"), Path::new("節/カ\u{3099}.txt")]).is_some());
    assert!(aliased_paths(&[Path::new("ABC/甲.tex"), Path::new("abc/乙.tex")]).is_some());
    Ok(())
}

#[test]
fn legacy_research_notes_and_reference_files_use_unicode_paths() -> Result<()> {
    let root = TestDir::new();
    root.write("research/調査/plan.md", "See [manuscript](<writing/カ\u{3099}イド 草稿 (A)/本文.tex>) and lean/証明 集.");
    root.write("writing/ガイド 草稿 (A)/本文.tex", "fixture");
    root.write("lean/証明 集/Foo.lean", "-- fixture");
    let pdfs = vec!["output/カ\u{3099}イド 草稿 (A).pdf".to_owned()];
    let tabs = crate::workspace::scan(root.path(), &pdfs);
    assert_eq!(tabs.len(), 1);
    assert_eq!(nfc(&tabs[0].papers[0].name), "ガイド 草稿 (A)");
    assert_eq!(tabs[0].papers[0].pdfs, pdfs);
    assert_eq!(tabs[0].lean, ["証明 集"]);

    let key = "カ\u{3099}イド 資料 (A)";
    let file = "節/カ\u{3099}イド 本文.txt";
    root.write(&format!("references/{key}/{file}"), "Sample reference text.\n");
    crate::references::refresh(root.path())?;
    let listed = nfc(&crate::references::list(root.path())?.to_string());
    assert!(listed.contains(&nfc(key)) && listed.contains(&nfc(file)), "{listed}");
    let extracted = crate::references::read(root.path(), &nfc(key), Some(&nfc(file)), None)?;
    assert!(extracted.to_string().contains("Sample reference text."));
    Ok(())
}

#[test]
fn large_inventory_has_a_complete_read_only_preview() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("old");
    let dest = root.path().join("missing/new");
    write(&source.join("writing/draft/main.tex"), r"\documentclass{article}")?;
    for i in 0..4200 {
        write(&source.join(format!("unmapped/{i:04}.txt")), "")?;
    }
    for folder in ["vendor", ".cache", "threads", "memos", "diary"] {
        write(&source.join(folder).join("protected-fixture.tex"), "never selected")?;
    }
    let preview = invoke(&source, &dest, None)?;
    assert_eq!(preview.matches("Unmapped: \"unmapped/").count(), 4200);
    assert!(preview.contains("Copy: \"writing/draft/main.tex\""));
    assert!(preview.contains("Unmapped: \"vendor\"") && preview.contains("Unmapped: \"threads\""));
    assert!(!preview.contains("protected-fixture.tex"));
    assert!(!dest.parent().unwrap().exists());
    Ok(())
}

#[tokio::test]
async fn multiple_manuscripts_build_independently_and_preserve_related_pdfs() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("old");
    let dest = root.path().join("new");
    write(&source.join("writing/draft/main.tex"), r"\documentclass{article}
\begin{document}
\input{chapters/intro}
\end{document}
")?;
    write(&source.join("writing/draft/chapters/intro.tex"), r"\iffalse\documentclass{article}\fi A fixture.")?;
    write(&source.join("writing/draft/chapters/fragment.tex"), "% \\documentclass{article}\nFragment.")?;
    write(&source.join("writing/draft/en/main.tex"), r"\documentclass{article}
\begin{document}English fixture.\end{document}
")?;
    for pdf in ["writing/draft/main.pdf", "writing/draft/en/main.pdf", "output/draft-cards.pdf",
        "output/draft-en-full.pdf", "output/draft-supplement.pdf", "output/draftsperson.pdf"]
    {
        write(&source.join(pdf), b"%PDF-1.4\n")?;
    }
    let preview = invoke(&source, &dest, None)?;
    assert!(!dest.exists());
    invoke(&source, &dest, Some(id(&preview)))?;
    let deck = "papers/draft";
    let cfg = fuzukue_cards::DeckConfig::read(&dest.join(deck))?;
    let entries = &cfg.meta.build.unwrap().entries;
    assert_eq!(entries.iter().map(|entry| entry.tex_root.as_path()).collect::<Vec<_>>(),
        [Path::new("source/main.tex"), Path::new("source/en/main.tex")]);
    assert!(dest.join(deck).join("source/chapters/intro.tex").is_file());
    let fuzukue_proto::ServerEvent::Artifacts { pdfs, .. } = crate::cards::artifacts(&dest) else {
        panic!("expected artifacts");
    };
    let tabs = crate::workspace::scan(&dest, &pdfs);
    assert_eq!(tabs[0].papers[0].tex_entries.len(), 2);
    assert_eq!(tabs[0].papers[0].pdfs.len(), 5);
    assert!(pdfs.contains(&format!("{deck}/build/draft-en-full.pdf")));
    assert!(pdfs.contains(&format!("{deck}/build/draft-cards.pdf")));
    assert!(pdfs.contains(&format!("{deck}/build/draft-supplement.pdf")));
    assert!(preview.contains("Unmapped: \"output/draftsperson.pdf\""));

    let cancel = crate::cancellation::Cancellation::default();
    assert!(crate::build::build_entry(&dest, deck, Some(Path::new("source/unconfigured.tex")), &cancel).await.is_err());
    if crate::test_support::tex::ready("pdflatex", &["latexmk"])? {
        let pdf_paths: Vec<_> = entries.iter().map(|entry| dest.join(deck).join(entry.pdf())).collect();
        for pdf in &pdf_paths {
            disk::remove_file(pdf)?;
        }
        for (entry, pdf) in entries.iter().zip(&pdf_paths) {
            let result = crate::build::build_entry(&dest, deck, Some(&entry.tex_root), &cancel).await?;
            assert!(result.ok, "{}", result.log);
            assert_eq!(dest.join(result.pdf), *pdf);
            assert!(disk::metadata(pdf)?.len() > 100);
            let located = crate::synctex::resolve_source(&dest, pdf, "./main.tex", 1).await?;
            assert_eq!(located.file, format!("{deck}/{}", entry.tex_root.display()));
        }
        assert_ne!(disk::read(&pdf_paths[0])?, disk::read(&pdf_paths[1])?);
    }
    Ok(())
}

#[test]
fn card_only_harnesses_and_reading_material_open_after_relocation() -> Result<()> {
    let root = TestDir::new();
    let source = root.path().join("old");
    let dest = root.path().join("new");
    for (paper, variant, id) in [
        ("card-paper", "harness", "local"),
        ("card-paper", "harness-en", "english"),
        ("other", "harness", "external"),
    ] {
        let base = source.join("writing").join(paper).join(variant);
        let mut config = "cards_dir = 'cards'\n".to_string();
        if variant == "harness-en" {
            config.push_str("path_base = 'workspace'\nlanguage = 'en'\n[external_harnesses]\nother = 'writing/other/harness'\n");
        }
        write(&base.join("harness.toml"), config)?;
        write(&base.join("structure.yaml"), format!("sections:\n- title: Fixture\n  items: [{{card: {id}}}]\n"))?;
        write(&base.join("dependencies.yaml"), "{}")?;
        write(&base.join("planned.md"), "# Synthetic plan")?;
        write(&base.join(format!("cards/def/{id}.md")), format!("---\nid: {id}\nkind: definition\ntitle: Fixture\n---\n## Statement\nFixture body."))?;
    }
    write(&source.join("output/card-paper-cards.pdf"), "%PDF-1.4\n")?;
    write(&source.join("output/card-paper-en.pdf"), "%PDF-1.4\n")?;
    write(&source.join("reference/citation/ref.toml"), "title = 'Synthetic Citation'\nbib_key = 'citation'\n")?;
    write(&source.join("reference/citation/citation.txt"), "Synthetic reference text.")?;
    write(&source.join("reference/_template/reference.md"), "# Reference template")?;
    write(&source.join("reference/flat.txt"), "Synthetic flat reference.")?;
    write(&source.join("reference/flat.reference.md"), "# Synthetic Flat")?;
    write(&source.join("reading/citation/reference.md"), "# Synthetic Reading")?;
    write(&source.join("reading/citation/sections/intro.md"), "Synthetic reading text.")?;
    write(&source.join("index.bib"), "@article{citation, title={Synthetic Citation}}")?;

    let preview = invoke(&source, &dest, None)?;
    assert!(preview.contains("Unmapped: \"reference/_template/reference.md\""));
    invoke(&source, &dest, Some(id(&preview)))?;
    for (variant, id) in [("harness", "local"), ("harness-en", "english")] {
        let deck = dest.join("papers/card-paper/source").join(variant);
        let cfg = fuzukue_cards::DeckConfig::read(&deck)?;
        assert!(cfg.harness);
        assert!(deck.join("legacy-harness.toml").is_file());
        assert!(deck.join("dependencies.yaml").is_file() && deck.join("planned.md").is_file());
        assert_eq!(cfg.meta.outputs.len(), 1);
        assert!(deck.join(&cfg.meta.outputs[0]).is_file());
        let graph = fuzukue_cards::Graph::load_deck(&deck, &cfg, &dest)?;
        assert!(graph.cards.contains_key(id));
        if variant == "harness-en" {
            assert_eq!(cfg.meta.language.as_deref(), Some("en"));
            assert!(graph.cards.contains_key("other:external"));
        }
        let (_, sections) = crate::cards::read_structure(&deck)?;
        assert!(matches!(&sections[0].items[0], fuzukue_proto::DocItem::Card { id: card } if card == id));
    }
    assert!(dest.join("references/index.bib").is_file());
    crate::references::refresh(&dest)?;
    let references = crate::references::list(&dest)?.to_string();
    assert!(references.contains("Synthetic Citation") && references.contains("Synthetic Reading")
        && references.contains("Synthetic Flat"), "{references}");
    assert!(crate::references::read(&dest, "reading-citation", Some("sections/intro.md"), None)?
        .to_string().contains("Synthetic reading text."));
    Ok(())
}

#[test]
fn lab_trees_preserve_layout_card_links_templates_and_site_sources() -> Result<()> {
    let home = TestDir::new();
    let source = home.path().join("labo");
    let dest = home.path().join("lab");
    let toolchain = "leanprover/lean4:v4.30.0\n";
    let lean = "name = 'proof-kit'\n[[lean_lib]]\nname = 'ProofKit'\n";
    let dep = "name = 'local-app'\n[[require]]\nname = 'proof-kit'\npath = '../proof-kit'\n";
    let lock = r#"{"packages":[{"type":"path","name":"proof-kit","dir":"../proof-kit"}]}"#;
    let card = "---\nid: first\nkind: claim\ntitle: First\nlean: [ProofKit.result]\n---\nSee [[second]].\n";
    let outline = "# A manuscript in preparation\n";
    let private_page = "<!doctype html><title>Private fixture</title>";
    let script = source.join("lean/proof-kit/check.sh");
    for (path, data) in [
        ("lean/proof-kit/lean-toolchain", toolchain),
        ("lean/proof-kit/lakefile.toml", lean),
        ("lean/proof-kit/ProofKit.lean", "namespace ProofKit\nend ProofKit\n"),
        ("lean/proof-kit/check.sh", "#!/bin/sh\nexit 0\n"),
        ("lean/proof-kit/.lake/packages/cache/secret.lean", "excluded"),
        ("lean/proof-kit/build/cache.olean", "excluded"),
        ("lean/local-app/lean-toolchain", toolchain),
        ("lean/local-app/lakefile.toml", dep),
        ("lean/local-app/lake-manifest.json", lock),
        ("research/program/exploration/first.md", card),
        ("research/program/exploration/second.md", "---\nid: second\nkind: idea\ntitle: Second\n---\n"),
        ("research/program/plan.md", "# Legacy note\n"),
        ("research/program/reviews/snapshot/lakefile.toml", lean),
        ("research/program/threads/record.md", "excluded"),
        ("research/program/figure.synctex.gz", "excluded"),
        ("research/migration-fixture.md", "| [Program](program/plan.md) | [Paper](../writing/draft/) |\n"),
        ("research/_template/deck.toml", "kind = 'research'\n"),
        ("writing/_template/main.tex", "\\documentclass{article}\n"),
        ("writing/_template/harness/harness.toml", "kind = 'paper'\n"),
        ("writing/draft/OUTLINE.md", outline),
        ("writing/draft/meta.toml", "status = 'outline'\n"),
        ("writing/draft/review/response.md", "Synthetic response.\n"),
        ("website/.gitignore", "/existing-cache/\n"),
        (".gitignore", "/website/generator/target/\n"),
        ("website/generator/Cargo.toml", "[package]\nname = 'paper-site'\n"),
        ("website/content/public/approved.toml", "expositions = []\n"),
        ("website/content/private/input.md", "fixture"),
        ("website/private/index.html", private_page),
        ("website/private/threads/record.md", "excluded"),
        ("website/public/generated.html", "excluded"),
        ("website/.temp/target/cache", "excluded"),
    ] {
        write(&source.join(path), data)?;
    }
    disk::set_permissions(&script, disk::Permissions::from_mode(0o755))?;
    let preview = invoke(&source, &dest, None)?;
    assert_eq!(preview, invoke(&source, &dest, None)?);
    assert!(!preview.contains("record.md"));
    assert!(!preview.contains("generated.html"));
    assert!(!dest.exists());
    let plan_id = id(&preview);
    disk::set_permissions(&script, disk::Permissions::from_mode(0o644))?;
    assert!(invoke(&source, &dest, Some(plan_id)).is_err());
    disk::set_permissions(&script, disk::Permissions::from_mode(0o755))?;
    invoke(&source, &dest, Some(plan_id))?;
    assert!(invoke(&source, &dest, Some(plan_id))?.contains("Already applied"));

    let config: toml::Table = disk::read_to_string(dest.join("fuzukue.toml"))?.parse()?;
    assert_eq!(config["lean"]["packages"]["ProofKit"].as_str(), Some("lean/proof-kit"));
    assert!(crate::lean::referenced_decls(&dest).contains("ProofKit.result"));
    assert_eq!(disk::read_to_string(dest.join("lean/local-app/lakefile.toml"))?, dep);
    assert_eq!(disk::read_to_string(dest.join("lean/local-app/lake-manifest.json"))?, lock);
    assert_eq!(disk::read_to_string(dest.join("lean/local-app/lean-toolchain"))?, toolchain);
    assert_eq!(disk::metadata(dest.join("lean/proof-kit/check.sh"))?.permissions().mode() & 0o777, 0o700);

    let research = dest.join("research/program");
    let graph = fuzukue_cards::Graph::open_local_in_workspace(&research, &dest)?;
    assert_eq!(graph.cards["first"].links[0].to, "second");
    assert_eq!(disk::read_to_string(research.join("plan.md"))?, "# Legacy note\n");
    let tabs = crate::workspace::scan(&dest, &[]);
    assert_eq!(tabs.len(), 2);
    let tab = tabs.iter().find(|tab| tab.deck.as_deref() == Some("research/program")).unwrap();
    assert_eq!(tab.kind, "research");
    assert!(tab.papers.iter().any(|paper| paper.decks.iter().any(|deck| deck == "papers/draft")));
    let tab = tabs.iter().find(|tab| tab.deck.as_deref() == Some("papers/draft")).unwrap();
    assert_eq!(tab.status, "outline");
    assert!(tab.papers[0].tex_entries.is_empty());
    assert_eq!(disk::read_to_string(dest.join("papers/draft/source/OUTLINE.md"))?, outline);
    assert!(dest.join("papers/draft/source/meta.toml").is_file());
    let draft = dest.join("papers/draft");
    let config = fuzukue_cards::DeckConfig::read(&draft)?;
    assert_eq!(config.meta.review_materials, ["source/review/response.md"]);
    assert_eq!(disk::read_to_string(draft.join("source/review/response.md"))?, "Synthetic response.\n");
    assert!(dest.join("templates/manuscript/harness/harness.toml").is_file());
    assert!(dest.join("templates/research/deck.toml").is_file());
    assert_eq!(disk::read_to_string(dest.join("website/private/index.html"))?, private_page);
    assert!(dest.join("website/content/private/input.md").is_file());
    assert_eq!(disk::read_to_string(dest.join("website/.gitignore"))?, "/existing-cache/\n");
    let ignore = disk::read_to_string(dest.join(".gitignore"))?;
    assert!(ignore.contains("/website/generator/target/") && !ignore.contains("private"));
    assert!(dest.join("website/recipes.server.toml").is_file());
    assert!(dest.join("website/scripts/fuzukue-local.sh").is_file());
    for excluded in ["lean/proof-kit/.lake", "lean/proof-kit/build", "research/program/threads",
        "research/program/figure.synctex.gz", "website/public", "website/.temp", "website/private/threads"]
    {
        assert!(!dest.join(excluded).exists(), "{excluded}");
    }
    assert!(source.join("website/public/generated.html").is_file());
    Ok(())
}

#[test]
fn cache_only_lean_dependency_is_restored_from_its_owners_pin() -> Result<()> {
    let home = TestDir::new();
    let source = home.path().join("labo");
    let dest = home.path().join("lab");
    let url = "https://example.invalid/library.git";
    let rev = "0123456789abcdef0123456789abcdef01234567";
    let manifest = serde_json::json!({"packages": [{
        "type": "git", "name": "library", "url": url, "rev": rev, "subDir": null, "inherited": true,
    }]});
    let lake = "name = 'app'\n[[require]]\nname = 'library'\npath = '../base/.lake/packages/library'\n";
    let lock = r#"{"packages":[{"type":"path","name":"library","dir":"../base/.lake/packages/library","inherited":false}]}"#;
    write(&source.join("lean/base/lake-manifest.json"), manifest.to_string())?;
    write(&source.join("lean/app/lakefile.toml"), lake)?;
    write(&source.join("lean/app/lake-manifest.json"), lock)?;
    let preview = invoke(&source, &dest, None)?;
    invoke(&source, &dest, Some(id(&preview)))?;

    let app = dest.join("lean/app");
    let lake_config: toml::Table = disk::read_to_string(app.join("lakefile.toml"))?.parse()?;
    let dependency = &lake_config["require"][0];
    assert_eq!(dependency["git"].as_str(), Some(url));
    assert_eq!(dependency["rev"].as_str(), Some(rev));
    assert!(dependency.get("path").is_none());
    let locked: serde_json::Value = serde_json::from_str(&disk::read_to_string(app.join("lake-manifest.json"))?)?;
    assert_eq!(locked["packages"][0]["rev"], rev);
    assert_eq!(locked["packages"][0]["inherited"], false);
    assert_eq!(disk::read_to_string(app.join("legacy-lakefile.toml"))?, lake);
    assert_eq!(disk::read_to_string(app.join("legacy-lake-manifest.json"))?, lock);
    Ok(())
}
