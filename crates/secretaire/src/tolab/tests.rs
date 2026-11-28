use std::fs as disk;
use std::os::unix::fs::symlink;

use super::*;
use crate::test_support::TestDir;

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
    write(&source.join(".claude/skills/book-harness/SKILL.md"), "old contents")?;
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
    assert!(invoke(&source, &dest, None).is_err());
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
    assert!(preview.contains("曖昧") && preview.contains("cannot choose a single TeX root or PDF"));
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
