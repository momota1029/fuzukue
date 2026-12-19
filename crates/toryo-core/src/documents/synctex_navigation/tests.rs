use super::*;

fn fixture(root: &Path, inputs: &[&str]) -> Build {
    Build {
        root: root.into(),
        pdf: root.join("build/main.pdf"),
        compiler: Default::default(),
        index: Index {
            pages: 1,
            inputs: inputs.iter().map(|p| root.join(p)).collect(),
        },
    }
}

#[test]
fn original_and_deck_locations_require_exact_hashes_and_lines() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let cards = root.join("book/cards/thm");
    fs::create_dir_all(&cards)?;
    fs::create_dir_all(root.join("build"))?;
    fs::write(
        root.join("book/deck.toml"),
        "manuscript_main = '../main.tex'",
    )?;
    fs::write(root.join("main.tex"), "Header\nText\r\nMore\r\n")?;
    fs::write(root.join("chapter.tex"), "Appendix\nProof\nEnd\n")?;
    let statement = cards.join("statement.tex");
    let proof = cards.join("proof.tex");
    fs::write(&statement, "Text\nMore\nAppendix\n")?;
    fs::write(&proof, "Proof\nEnd\n")?;
    let front = format!(
        "---
id: thm
source: main.tex:2-3
additional_sources:
- chapter.tex:1-1
proof_sources:
- chapter.tex:2-3
source_sha256:
  main.tex:2-3: {:x}
  chapter.tex:1-1: {:x}
  chapter.tex:2-3: {:x}
---
",
        Sha256::digest(b"Text\r\nMore\r\n"),
        Sha256::digest(b"Appendix\n"),
        Sha256::digest(b"Proof\nEnd\n")
    );
    fs::write(cards.join("card.md"), front)?;
    let build = fixture(root, &["main.tex", "chapter.tex"]);
    for (input, line, file, local, part) in [
        ("main.tex", 3, &statement, 2, "statement"),
        ("chapter.tex", 1, &statement, 3, "statement"),
        ("chapter.tex", 3, &proof, 2, "proof"),
    ] {
        let hit = build.source_hit(&root.join(input), line)?;
        assert_eq!(
            hit.card,
            Some(SourceCard {
                id: "thm".into(),
                part: part.into()
            })
        );
        assert_eq!((root.join(hit.file), hit.line), (file.clone(), local));
        assert_eq!(build.pdf_input(file, local)?, (root.join(input), line));
        let direct = build.source_hit(file, local)?;
        assert_eq!(direct.card.unwrap().part, part);
        assert_eq!(direct.line, local);
    }
    fs::write(&proof, "Proof\nEnd%\n")?;
    assert_eq!(build.pdf_input(&proof, 2)?, (root.join("chapter.tex"), 3));
    fs::write(&proof, "Edited\nProof\nEnd\n")?;
    let hit = build.source_hit(&root.join("chapter.tex"), 3)?;
    assert_eq!(hit.card.unwrap().part, "proof");
    assert_eq!((hit.file.as_str(), hit.line), ("chapter.tex", 3));
    assert_eq!(build.pdf_input(&proof, 2), Err(Error::NotFound));
    fs::write(root.join("chapter.tex"), "Appendix\nAltered\nEnd\n")?;
    assert!(build
        .source_hit(&root.join("chapter.tex"), 3)?
        .card
        .is_none());
    Ok(())
}

#[test]
fn generated_maps_are_bidirectional_and_confined() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir_all(root.join("build/cards"))?;
    let generated = root.join("build/cards/one.deferred-proof.tex");
    let source = root.join("one.md");
    fs::write(&source, "A\nB\nC\nD\n")?;
    fs::write(&generated, "a\nb\n")?;
    let build = fixture(root, &["build/cards/one.deferred-proof.tex"]);
    let write_map = |path: &str| {
        fs::write(root.join("build/main.sources.json"),serde_json::json!({"cards/one.deferred-proof.tex":{"card":"other:one","path":path,"lines":[2,4]}}).to_string())
    };
    write_map("one.md")?;
    let hit = build.source_hit(&generated, 2)?;
    assert_eq!(
        hit.card,
        Some(SourceCard {
            id: "other:one".into(),
            part: "proof".into()
        })
    );
    assert_eq!((hit.file.as_str(), hit.line), ("one.md", 4));
    assert_eq!(build.pdf_input(&source, 4)?, (generated.clone(), 2));
    assert_eq!(build.source_hit(&generated, 3), Err(Error::NotFound));
    assert_eq!(build.pdf_input(&source, 3), Err(Error::NotFound));
    write_map("../one.md")?;
    assert_eq!(
        build.source_hit(&generated, 1),
        Err(Error::OutsideWorkspace)
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&source, root.join("link.md"))?;
        write_map("link.md")?;
        assert_eq!(
            build.source_hit(&generated, 1),
            Err(Error::OutsideWorkspace)
        );
    }
    Ok(())
}

#[test]
fn checks_the_pair_before_and_after_even_on_no_hit() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let core = ToryoCore::open(dir.path().join("state"))?;
    let actor = ActorId("fixture".into());
    let workspace = WorkspaceId(ENVIRONMENT_DOCUMENT_ROOT.into());
    let pdf = dir.path().join("test.pdf");
    let path = pdf.to_str().unwrap();
    let data =
        b"SyncTeX Version:1\nInput:1:main.tex\nContent:\n{1\n}1\nPostamble:\nPost scriptum:\n";
    let revision = PdfRevision::from_build(b"pdf", data);
    fs::write(&pdf, "pdf")?;
    let reverse = || {
        core.locate_pdf(
            &actor,
            &workspace,
            path,
            None,
            revision.clone(),
            (0, 0.2, 0.4),
        )
    };
    assert_eq!(reverse(), Err(Error::NotFound));
    let sidecar = pdf.with_extension("synctex");
    fs::write(&sidecar, data)?;
    let stale = core.with_build(
        &actor,
        &workspace,
        path,
        None,
        revision.clone(),
        true,
        |_| {
            fs::write(&sidecar, "changed")?;
            Err(Error::NotFound)
        },
    )?;
    assert!(stale && reverse()?.stale);
    fs::write(&sidecar, data)?;
    fs::write(&pdf, "new pdf")?;
    assert!(
        core.locate_source_in_pdf(
            &actor,
            &workspace,
            path,
            None,
            revision.clone(),
            ("main.tex", 1, None)
        )?
        .stale
    );
    assert!(core
        .read_file_chunk(&actor, &workspace, path, 0)?
        .pdf_revision
        .is_none());
    Ok(())
}

#[test]
fn split_inputs_ignore_output_and_workspace_shadows() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let paper = root.join("papers/one");
    fs::create_dir_all(paper.join("sections"))?;
    fs::create_dir_all(root.join("sections"))?;
    fs::write(root.join("sections/body.tex"), "Wrong workspace file")?;
    fs::write(paper.join("main.tex"), "\\input{sections/body}")?;
    let section = paper.join("sections/body.tex");
    fs::write(&section, "Title\nBody")?;
    for layout in ["", "output", "out", "build", "build/entries"] {
        let dir = paper.join(layout);
        if !layout.is_empty() {
            fs::create_dir_all(dir.join("sections"))?;
            fs::write(dir.join("sections/body.tex"), "Stale copy")?;
            fs::write(dir.join("sections/absent.tex"), "Stale copy")?;
        }
        let pdf = dir.join("main.pdf");
        assert_eq!(manuscript_base(&pdf), Some(paper.as_path()));
        for base in [root, paper.as_path()] {
            let mut build = fixture(base, &[]);
            build.pdf = pdf.clone();
            build.index.inputs = vec!["./main.tex".into(), "./sections/body.tex".into()];
            let input = build.input(&build.index.inputs[1])?;
            assert_eq!(input, section);
            let source = build.source_hit(&input, 2)?;
            assert_eq!(base.join(&source.file), section);
            assert_eq!(
                build.pdf_input(&section, source.line)?,
                (section.clone(), 2)
            );
            assert_eq!(
                build.input(Path::new("sections/absent.tex")),
                Err(Error::NotFound)
            );
            assert_eq!(
                build.input(Path::new("../../../outside.tex")),
                Err(Error::OutsideWorkspace)
            );
        }
    }
    Ok(())
}

#[test]
fn real_pdftex_round_trip_and_compressed_revision() -> anyhow::Result<()> {
    if ["pdftex", "synctex", "pdfinfo", "gzip"]
        .iter()
        .any(|cmd| Command::new(cmd).arg("--version").output().is_err())
    {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    let paper = project.join("paper");
    fs::create_dir_all(&paper)?;
    let root = paper.as_path();
    // A split manuscript built outside the input tree, without a format or fonts.
    fs::create_dir(root.join("output"))?;
    fs::create_dir(root.join("sections"))?;
    fs::write(
        root.join("main.tex"),
        r"\catcode`\{=1 \catcode`\}=2
\pdfpagewidth=612pt \pdfpageheight=792pt
\input sections/body.tex
\end
",
    )?;
    fs::write(
        root.join("sections/body.tex"),
        "\n\n\\shipout\\vbox{\\hbox{\\vrule width 84pt height 8pt depth 2pt}}\n",
    )?;
    let output = Command::new("pdftex")
        .args([
            "-ini",
            "-output-format=pdf",
            "-interaction=nonstopmode",
            "-halt-on-error",
            "-synctex=1",
            "-output-directory=output",
            "main.tex",
        ])
        .env("TEXINPUTS", ".")
        .current_dir(root)
        .output()?;
    assert!(
        output.status.success(),
        "pdftex exited with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let core = ToryoCore::open(dir.path().join("state"))?;
    let actor = ActorId("fixture".into());
    let workspace = WorkspaceId(ENVIRONMENT_DOCUMENT_ROOT.into());
    let pdf = root.join("output/main.pdf");
    let path = pdf.to_str().unwrap();
    let sync = pdf.with_extension("synctex.gz");
    let revision = PdfRevision::from_build(&fs::read(&pdf)?, &fs::read(&sync)?);
    let chunk = core.read_file_chunk(&actor, &workspace, path, 0)?;
    assert_eq!(chunk.pdf_revision.as_ref(), Some(&revision));
    let forward = |file: &str| {
        core.locate_source_in_pdf(
            &actor,
            &workspace,
            path,
            None,
            revision.clone(),
            (file, 3, Some(1)),
        )
    };
    let hit = forward("sections/body.tex")?;
    assert_eq!(hit.page, 0);
    assert!(!hit.stale && hit.height.is_some());
    let point = (
        hit.page,
        f32::from(hit.x) + 0.05,
        f32::from(hit.y) + f32::from(hit.height.unwrap()) / 2.,
    );
    let source = core.locate_pdf(&actor, &workspace, path, None, revision.clone(), point)?;
    assert_eq!(
        (source.file.as_str(), source.line, source.stale),
        ("sections/body.tex", 3, false)
    );
    if Command::new("git").arg("--version").output().is_ok() {
        assert!(Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(&project)
            .status()?
            .success());
        let registered = core
            .register_workspace(
                &actor,
                &crate::RequestId("register-paper".into()),
                &project,
                crate::RunSettings::default(),
            )?
            .accepted;
        let relative = "paper/output/main.pdf";
        let section = "paper/sections/body.tex";
        let from_project = core.locate_source_in_pdf(
            &actor,
            &registered.id,
            relative,
            None,
            revision.clone(),
            (section, 3, Some(1)),
        )?;
        assert_eq!(from_project, hit);
        let reverse = core.locate_pdf(
            &actor,
            &registered.id,
            relative,
            None,
            revision.clone(),
            point,
        )?;
        assert_eq!((reverse.file.as_str(), reverse.line), (section, 3));
        assert_eq!(
            core.locate_pdf(
                &ActorId("other".into()),
                &registered.id,
                relative,
                None,
                revision.clone(),
                point
            ),
            Err(Error::Forbidden)
        );
    }
    let custom = root.join("release/print/main.pdf");
    fs::create_dir_all(custom.parent().unwrap())?;
    fs::copy(&pdf, &custom)?;
    fs::copy(&sync, custom.with_extension("synctex.gz"))?;
    let custom = custom.to_str().unwrap();
    let main = root.join("main.tex");
    let from_custom = core.locate_source_in_pdf(
        &actor,
        &workspace,
        custom,
        main.to_str(),
        revision.clone(),
        ("sections/body.tex", 3, Some(1)),
    )?;
    assert_eq!(from_custom, hit);
    assert_eq!(
        core.locate_pdf(
            &actor,
            &workspace,
            custom,
            main.to_str(),
            revision.clone(),
            point
        )?,
        source
    );
    let sibling = project.join("other/main.tex");
    fs::create_dir_all(sibling.parent().unwrap())?;
    fs::write(&sibling, "Unrelated")?;
    assert_eq!(
        core.locate_pdf(
            &actor,
            &workspace,
            custom,
            sibling.to_str(),
            revision.clone(),
            point
        ),
        Err(Error::OutsideWorkspace)
    );
    assert_eq!(forward("../main.tex"), Err(Error::OutsideWorkspace));
    fs::write(root.join("unmapped.tex"), "a\nb\nc\n")?;
    assert_eq!(forward("unmapped.tex"), Err(Error::NotFound));
    assert_eq!(
        core.locate_pdf(
            &actor,
            &workspace,
            custom,
            root.join("unmapped.tex").to_str(),
            revision.clone(),
            point
        ),
        Err(Error::NotFound)
    );
    let log = pdf.with_extension("log");
    let log_bytes = fs::read_to_string(&log)?;
    fs::write(&log, log_bytes.replace("**main.tex", "**unrelated.tex"))?;
    assert!(core
        .read_file_chunk(&actor, &workspace, path, 0)?
        .pdf_revision
        .is_none());
    fs::write(&log, log_bytes)?;
    fs::write(sync, "changed only the sidecar")?;
    assert!(forward("main.tex")?.stale);
    assert!(
        core.locate_pdf(&actor, &workspace, path, None, revision.clone(), point)?
            .stale
    );
    Ok(())
}

#[test]
fn direct_cards_include_the_compiling_deck_namespace() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("external/cards/lemma");
    fs::create_dir_all(&dir)?;
    fs::write(root.join("deck.toml"), "[external]\nref = 'external'\n")?;
    fs::write(dir.join("card.md"), "---\nid: lemma\n---\n")?;
    let path = dir.join("statement.tex");
    fs::write(&path, "Claim\n")?;
    let build = fixture(root, &["external/cards/lemma/statement.tex"]);
    assert_eq!(
        build.source_hit(&path, 1)?.card,
        Some(SourceCard {
            id: "ref:lemma".into(),
            part: "statement".into()
        })
    );
    assert_eq!(build.source_hit(&path, 2), Err(Error::NotFound));
    Ok(())
}

#[test]
fn relative_inputs_use_the_configured_manuscript_directory() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir_all(root.join("build/entries/chapters"))?;
    fs::create_dir(root.join("chapters"))?;
    fs::write(root.join("deck.toml"),
        "[build]\ntex_root = 'chapters/main.tex'\n[[build.entries]]\ntex_root = 'chapters/main.tex'\n")?;
    fs::write(root.join("chapters/main.tex"), "Manuscript\n")?;
    fs::write(root.join("chapters/body.tex"), "Included\n")?;
    fs::write(root.join("body.tex"), "Unrelated\n")?;
    for output in ["build/main.pdf", "build/entries/chapters/main.pdf"] {
        let mut build = fixture(root, &[]);
        build.index.inputs = vec!["./main.tex".into(), "./body.tex".into()];
        build.pdf = root.join(output);
        assert_eq!(
            build.input(Path::new("./body.tex"))?,
            root.join("chapters/body.tex")
        );
    }
    Ok(())
}
