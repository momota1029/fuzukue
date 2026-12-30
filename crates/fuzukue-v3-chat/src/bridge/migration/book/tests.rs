use super::{Book, Project, Result};
use std::fs;

fn root(tmp: &tempfile::TempDir) -> Project {
    Project {
        label: "test".into(),
        root: tmp.path().canonicalize().unwrap(),
        private: tmp.path().join(".private"),
        library: None,
    }
}

#[test]
fn standalone_chapter_owns_its_nested_text_but_not_the_rest_of_the_book() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = root(&tmp);
    let write = |name: &str, body: &str| fs::write(project.root.join(name), body);
    write(
        "main.tex",
        r"\documentclass{article}
\input{defs}
\begin{document}
\input{appendix}
\input{other}
\end{document}",
    )?;
    write("defs.tex", r"\newcommand{\Word}{Hello}")?;
    write("other.tex", r"Other chapter. \input{shared}")?;
    write("shared.tex", "Repeated in a sibling.")?;
    write("appendix.tex", r"\input{index} Appendix. \input{shared}")?;
    write("index.tex", r"\section{Index} \input{entry} End.")?;
    write("entry.tex", "One index entry.")?;

    let chapter = Book::read(&project, "appendix.tex")?;
    assert_eq!(chapter.parent.as_deref(), Some("main.tex"));
    assert!(chapter.tex.contains("One index entry."));
    assert!(!chapter.tex.contains("Other chapter."));
    let paths = chapter
        .leaves
        .iter()
        .map(|leaf| leaf.path.as_str())
        .collect::<Vec<_>>();
    assert!(paths.contains(&"entry.tex"));
    assert!(paths.contains(&"index.tex"));
    assert!(paths.contains(&"appendix.tex"));
    assert!(paths
        .iter()
        .all(|&path| matches!(path, "appendix.tex" | "index.tex" | "entry.tex")));
    let doc = Book::read(&project, "main.tex")?;
    assert!(doc.leaves.iter().any(|l| l.path == "other.tex"));
    assert!(doc.leaves.iter().any(|l| l.path == "shared.tex"));
    Ok(())
}

#[test]
fn engine_selection_preserves_exact_file_spans_and_ignores_hidden_inputs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = root(&tmp);
    let src = r"% !TeX program = uplatex
\RequirePackage{iftex}
\ifTUTeX
  \ifXeTeX \input{missing} \else \input{also-missing} \fi
\else
  \documentclass{jsarticle}
\fi
\begin{document}
\ifpTeX \ifupTeX 本文。\else 他。\fi \else 組版。\fi
\ifLuaTeX \input{not-used} \fi
\verb|\ifXeTeX example\fi|
% \ifXeTeX comment \fi
\end{document}
";
    fs::write(project.root.join("main.tex"), src)?;
    let book = Book::read(&project, "main.tex")?;
    assert!(book.tex.contains("本文。"));
    assert!(!book.tex.contains("他。") && !book.tex.contains("組版。"));
    assert!(book.tex.contains(r"\verb|\ifXeTeX example\fi|"));
    let visible: String = book.leaves.iter().map(|l| &src[l.start..l.end]).collect();
    assert_eq!(visible, book.tex);
    Ok(())
}

#[test]
fn embedded_bibliography_is_data_and_never_writes_a_database() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = root(&tmp);
    let entry = "main.tex";
    let src = r"\begin{filecontents*}[overwrite]{\jobname-local.bib}
% \input{missing}
@book{a, title={Inline}, year={2026}}
\end{filecontents*}
\begin{filecontents}{unused.bib}
@book{ignored, title={Unused}}
\end{filecontents}
\documentclass{article}
\addbibresource[location=local]{./main-local.bib}
\begin{document}
\cite{a}
\bibliography{\jobname-local}
\end{document}";
    fs::write(project.root.join(entry), src.replace('\n', "\r\n"))?;
    fs::write(project.root.join("main-local.bib"), "stale")?;
    let book = Book::read(&project, entry)?;
    assert!(!book.tex.contains("filecontents") && !book.tex.contains("Inline"));
    assert_eq!(book.bib.matches("Inline").count(), 1);
    assert!(!book.bib.contains("Unused") && !book.bib.contains("stale"));
    assert!(book.missing.is_empty() && book.waiting.paths.is_empty());
    assert_eq!(book.files.len(), 1);
    assert_eq!(
        fs::read_to_string(project.root.join("main-local.bib"))?,
        "stale"
    );
    assert!(!project.root.join("unused.bib").exists());
    Ok(())
}

#[test]
fn filecontents_respects_existing_files_and_nosearch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = root(&tmp);
    let entry = "article/main.tex";
    fs::create_dir(project.root.join("article"))?;
    let source = r"\documentclass{article}
% \begin{filecontents*}[force]{refs.bib}
\begin{filecontents}{refs.bib}
@book{b, title={Inline}}
\end{filecontents}
\begin{document}\cite{b}\bibliography{refs}\end{document}";
    fs::write(project.root.join(entry), source)?;
    let first = Book::read(&project, entry)?;
    assert!(first.bib.contains("Inline"));
    assert!(first.waiting.paths.contains("article/refs.bib"));
    assert!(!project.root.join("article/refs.bib").exists());
    fs::write(project.root.join("refs.bib"), "@book{b, title={Shared}}")?;
    assert!(Book::read(&project, entry)?.bib.contains("Shared"));
    let local = source.replace("{filecontents}{", "{filecontents}[nosearch]{");
    fs::write(project.root.join(entry), &local)?;
    assert!(Book::read(&project, entry)?.bib.contains("Inline"));
    fs::write(
        project.root.join("article/refs.bib"),
        "@book{b, title={Local}}",
    )?;
    assert!(Book::read(&project, entry)?.bib.contains("Local"));
    fs::write(
        project.root.join(entry),
        local.replace("[nosearch]", "[force,noheader]"),
    )?;
    assert!(Book::read(&project, entry)?.bib.contains("Inline"));
    assert!(fs::read_to_string(project.root.join("article/refs.bib"))?.contains("Local"));
    Ok(())
}

#[test]
fn embedded_files_do_not_expand_inclusions_or_escape_the_project() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = root(&tmp);
    let src = r"\begin{filecontents*}[force]{../outside.bib}
\input{missing}
\end{filecontents*}
\documentclass{article}
\begin{document}Body.\end{document}";
    fs::write(project.root.join("main.tex"), src)?;
    let book = Book::read(&project, "main.tex")?;
    assert!(book.bib.is_empty() && book.embedded.is_empty());
    fs::write(
        project.root.join("main.tex"),
        src.replace("Body.", r"\bibliography{../outside}"),
    )?;
    assert!(Book::read(&project, "main.tex").is_err());
    Ok(())
}

#[test]
fn explicit_listings_and_figures_can_live_under_a_papers_local_reference() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut p = root(&temp);
    let entry = "papers/a/main.tex";
    let dir = "papers/a/literature/reference";
    let code = format!("{dir}/data.txt");
    fs::create_dir_all(p.root.join(dir))?;
    fs::write(p.root.join(&code), "first\nsecond\n")?;
    fs::write(p.root.join(dir).join("plot.png"), b"\x89PNG\r\n\x1a\nA")?;
    fs::create_dir_all(p.root.join("reference"))?;
    fs::write(p.root.join("reference/data.txt"), "not a dependency")?;
    fs::write(
        p.root.join(entry),
        r"\documentclass{beamer}
\begin{document}
\begin{frame}{Program}
\lstinputlisting[firstline=2]{literature/reference/data.txt}
\end{frame}
\begin{frame}{Graph}
\includegraphics{literature/reference/plot.png}
\end{frame}
\end{document}",
    )?;
    let read = |project: &Project| -> Result<Book> {
        let mut book = Book::read(project, entry)?;
        book.load_media(project, entry, false, &[])?;
        Ok(book)
    };
    let book = read(&p)?;
    assert!(book.document(false)?.pending.is_empty());
    assert!(book.manifest(entry)["inputs"][&code].is_string());
    assert!(book.media.files.contains_key("figure-1.png"));
    assert!(p.resolve(&code).is_err());
    assert!(p.attachment("reference/data.txt").is_err());
    fs::write(p.root.join(&code), "first\nthird\n")?;
    assert_ne!(book.manifest(entry), read(&p)?.manifest(entry));
    p.library = Some(p.root.join(dir));
    assert!(p.attachment(&code).is_err());
    let denied = read(&p)?;
    assert!(denied.media.files.is_empty() && denied.listings.is_empty());
    assert_eq!(denied.document(false)?.pending.len(), 2);
    Ok(())
}

#[test]
fn a_shared_style_can_be_above_the_paper_but_stays_inside_the_project() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    for sub in ["talk", "common", "reference", ".private"] {
        fs::create_dir_all(project.root.join(sub))?;
    }
    fs::write(
        project.root.join("talk/main.tex"),
        r"\documentclass{article}
\usepackage{../common/paper,../common/./paper}
\IfFileExists{../common/labels.def}{\input{../common/labels.def}}{}
\usepackage{../../private,../.private/private,../reference/private}
\begin{document}\captionword\end{document}",
    )?;
    fs::write(
        project.root.join("common/paper.sty"),
        r"\RequirePackage{../common/paper}
\newcommand{\papername}{Seminar}",
    )?;
    fs::write(
        project.root.join("common/labels.def"),
        r"\newcommand{\captionword}{Slide}",
    )?;
    for name in [
        "private.sty",
        ".private/private.sty",
        "reference/private.sty",
    ] {
        fs::write(project.root.join(name), r"\newcommand{\outside}{Ignored}")?;
    }
    let book = Book::read(&project, "talk/main.tex")?;
    assert_eq!(book.tex.matches(r"\newcommand{\papername}").count(), 1);
    assert!(book.tex.contains(r"\newcommand{\captionword}"));
    assert!(!book.tex.contains("Ignored"));
    assert_eq!(
        book.manifest("talk/main.tex")["styles"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    Ok(())
}

#[test]
fn class_theme_and_direct_style_load_from_the_entry_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let base = project.root.join("lecture");
    fs::create_dir_all(base.join("style"))?;
    fs::write(
        base.join("paper.tex"),
        r"\documentclass[a4paper]{handout}
\IfFileExists{style/palette.sty}{%
 \def\input@path{{style/}}%
 \graphicspath{{style/}}}{\graphicspath{{wrong/}}}
\usetheme{Letter}
\input{symbols.sty}
\begin{document}$\field$.\end{document}",
    )?;
    fs::write(
        base.join("handout.cls"),
        r"\LoadClass[11pt]{amsart}
\RequirePackage[margin=22mm]{geometry}",
    )?;
    fs::write(
        base.join("style/beamerthemeLetter.sty"),
        r"\RequirePackage{palette}
\setbeamertemplate{footline}{\insertframenumber}",
    )?;
    fs::write(
        base.join("style/palette.sty"),
        r"\setbeamercolor{frametitle}{fg=black}
\IfFileExists{numbers.def}{\input numbers.def}{\newcommand{\numberword}{Missing}}",
    )?;
    fs::write(
        base.join("style/numbers.def"),
        r"\newcommand{\numberword}{One}",
    )?;
    fs::write(
        base.join("style/symbols.sty"),
        r"\newcommand{\field}{\mathbb{F}}",
    )?;
    let book = Book::read(&project, "lecture/paper.tex")?;
    for s in [
        r"\documentclass[11pt,a4paper]{amsart}",
        r"\usepackage[margin=22mm]{geometry}",
        r"\graphicspath{{style/}}",
        r"\setbeamercolor{frametitle}{fg=black}",
        r"\setbeamertemplate{footline}{\insertframenumber}",
        r"\newcommand{\numberword}{One}",
        r"\mathbb{F}",
    ] {
        assert!(book.tex.contains(s), "{s} missing: {}", book.tex);
    }
    assert!(!book.tex.contains("wrong/") && !book.tex.contains("Missing"));
    assert_eq!(book.styles.loaded.len(), 5);
    let doc = book.document(false)?;
    assert!(doc.text.contains(r"\mathbb{F}"), "{}", doc.text);
    Ok(())
}

#[test]
fn project_styles_supply_declarations_in_order_without_running_setup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let base = project.root.join("slides");
    fs::create_dir_all(base.join("theme"))?;
    fs::write(
        base.join("main.tex"),
        r"\documentclass{local}
\IfFileExists{./theme/notes.sty}{\def\input@path{{./theme/}}}{}
\usepackage[ready]{notes,other}
\begin{document}Before \intro. $\R$. \end{document}",
    )?;
    fs::write(
        base.join("local.cls"),
        r"\LoadClass{article}\newcommand{\fromclass}{A}",
    )?;
    fs::write(
        base.join("theme/notes.sty"),
        r"\ProvidesPackage{notes}
\RequirePackage{inner}
\newcommand{\intro}{Public}
\newtheorem{lem}{Lemma}[section]
\immediate\write18{DO NOT IMPORT}
\endinput
\newcommand{\after}{Ignored}",
    )?;
    let inner = base.join("theme/inner.sty");
    fs::write(&inner, r"\RequirePackage{notes}\newcommand{\R}{\mathbb{R}}")?;
    fs::write(
        base.join("other.sty"),
        r"\RequirePackage{../../outside}\newcommand{\last}{Z}",
    )?;
    fs::write(
        project.root.join("outside.sty"),
        r"\newcommand{\outside}{Unrelated}",
    )?;
    let book = Book::read(&project, "slides/main.tex")?;
    let map = book.manifest("slides/main.tex");
    assert_eq!(map["styles"].as_array().unwrap().len(), 4, "{map}");
    assert_eq!(
        book.tex.matches(r"\newcommand{\intro}").count(),
        1,
        "{}",
        book.tex
    );
    assert!(book.tex.find(r"\fromclass").unwrap() < book.tex.find(r"\mathbb{R}").unwrap());
    assert_eq!(
        book.tex
            .matches(r"\newtheorem{lem}{Lemma}[section]")
            .count(),
        1
    );
    for word in ["Ignored", "Unrelated", "DO NOT IMPORT"] {
        assert!(!book.tex.contains(word))
    }
    assert!(book.document(false)?.text.contains("Public"));
    fs::write(&inner, r"\newcommand{\R}{\mathbf{R}}")?;
    let next = Book::read(&project, "slides/main.tex")?.manifest("slides/main.tex");
    assert_ne!(
        map["inputs"]["slides/theme/inner.sty"],
        next["inputs"]["slides/theme/inner.sty"]
    );
    Ok(())
}

#[test]
fn consecutive_parts_need_a_unique_ordered_label_inventory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let first = r"\section{One}\label{a}\subsection{B}\label{b}\subsection{C}\label{c} Current $\X$. See \ref{f}.";
    let last = r"\section{Two}\label{d}\subsection{E}\label{e}\subsection{F}\label{f}";
    let full = format!("\\documentclass{{jsarticle}}\\newcommand{{\\X}}{{\\mathfrak X}}\\begin{{document}}{}{last}\\end{{document}}",first.replace("Current","Old"));
    fs::create_dir(dir.path().join("archive"))?;
    let put = |name: &str, text: &str| fs::write(dir.path().join(name), text);
    let path = "part-01.tex";
    put(path, first)?;
    put("part-02.tex", last)?;
    put("archive/full.tex", &full)?;
    let book = Book::read(&project, path)?;
    assert_eq!(book.manifest(path)["definitions_from"], "archive/full.tex");
    assert!(book.tex.contains("Current") && !book.tex.contains("Old") && !book.tex.contains("Two"));
    assert_eq!(book.manifest(path)["inputs"].as_object().unwrap().len(), 3);
    assert!(book
        .document(false)?
        .markers
        .iter()
        .any(|m| m.contains("external_ref") && m.contains("2.2")));
    put("archive/other.tex", &full)?;
    assert!(Book::read(&project, path)?.definitions.is_none());
    put("archive/other.tex", "")?;
    put("part-02.tex", &last.replace("{e}", "{a}"))?;
    assert!(Book::read(&project, path)?.definitions.is_none());
    Ok(())
}

#[test]
fn only_a_single_matching_card_edition_can_supply_companion_references() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let put = |name: &str, text: &str| fs::write(dir.path().join(name), text);
    fs::create_dir(dir.path().join("bridges"))?;
    let path = "bridges/A.tex";
    put(path, r"Part A $\X$. See \ref{a}.")?;
    put("bridges/B.tex", r"Part B. See \cref{b,c,d,e,f}.")?;
    let root = r"\documentclass{jsarticle}
\newcommand{\X}{\mathfrak X}
\begin{document}
% card a
\section{Heading}\label{a}
% card b
\section{Heading}\label{b}
\section{Heading}\label{c}
\section{Heading}\label{d}
\section{Heading}\label{e}
\section{Heading}\label{f}
\end{document}";
    put("edition.tex", root)?;
    let book = Book::read(&project, path)?;
    let manifest = book.manifest(path);
    assert_eq!(manifest["card_context"], "edition.tex");
    assert!(manifest.get("parent").is_none());
    assert!(manifest["inputs"]["bridges/B.tex"].is_string());
    assert!(!book.tex.contains("Part B") && !book.tex.contains("Heading"));
    let mut dirty = std::collections::BTreeMap::from([
        (path.to_owned(), r"最新 $\X$. See \ref{a}.".to_owned()),
        ("edition.tex".to_owned(), root.replace("mathfrak", "mathbb")),
    ]);
    let (entry, current) = Book::preview(&project, path.into(), &dirty)?;
    assert_eq!(entry, path);
    assert_eq!(current.companion.as_deref(), Some("edition.tex"));
    assert!(current.tex.contains("最新") && current.tex.contains(r"\mathbb X"));
    let [leaf] = current.leaves.as_slice() else {
        panic!("expected only the current card")
    };
    assert_eq!(leaf.path, path);
    assert_eq!(leaf.start..leaf.end, 0..dirty[path].len());
    dirty.insert("bridges/B.tex".into(), r"See \cref{b,c,d,e,f,g}.".into());
    assert!(Book::preview(&project, path.into(), &dirty)?
        .1
        .companion
        .is_none());
    put("other.tex", root)?;
    assert!(Book::read(&project, path)?.companion.is_none());
    put("other.tex", "")?;
    put("bridges/B.tex", r"See \cref{b,c,d,e,f,g}.")?;
    assert!(Book::read(&project, path)?.companion.is_none());
    Ok(())
}

#[test]
fn title_inputs_are_part_of_revision_and_context_only_when_used() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let put = |name: &str, text: &str| fs::write(dir.path().join(name), text);
    let root = r"\documentclass{article}
\newcommand{\X}{\mathfrak X}\title{A}
\let\orig\maketitle
\renewcommand{\maketitle}{\orig\input{intro}}
\AtEndDocument{\input{refs}}
\begin{document}\maketitle Main.\end{document}";
    put("intro.tex", r"Introduction $\X$.")?;
    put(
        "refs.tex",
        r"\begin{thebibliography}{9}\bibitem{x} Book.\end{thebibliography}",
    )?;
    put("main.tex", root)?;
    let book = Book::read(&project, "main.tex")?;
    assert!(book.hooks);
    assert_eq!(book.files.len(), 3);
    assert!(book.tex.find("Introduction") < book.tex.find("Main."));
    let intro = Book::read(&project, "intro.tex")?;
    assert_eq!(intro.parent.as_deref(), Some("main.tex"));
    assert!(!intro.tex.contains("Main.") && !intro.tex.contains("Book."));
    put("main.tex", &root.replace(r"\maketitle Main.", "Main."))?;
    assert!(Book::read(&project, "intro.tex")?.parent.is_none());
    Ok(())
}

#[test]
fn repeated_switches_must_distinguish_each_inclusion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    fs::write(dir.path().join("frames.tex"), r"\ifsecond B\else A\fi")?;
    let main = r"\documentclass{beamer}\newif\ifsecond
\begin{document}\input{frames}\secondtrue\input{frames}\end{document}";
    fs::write(dir.path().join("main.tex"), main)?;
    let book = Book::read(&project, "frames.tex")?;
    assert_eq!(book.parent.as_deref(), Some("main.tex"));
    let body = book.document(false)?.text;
    assert!(body.contains('A') && body.contains('B'));
    fs::write(
        dir.path().join("main.tex"),
        main.replace(r"\secondtrue", ""),
    )?;
    assert!(Book::read(&project, "frames.tex")?.parent.is_none());
    Ok(())
}

#[test]
fn repeated_frame_spans_follow_the_active_branch_in_presentation_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let slides = r"\iflate\ifthird 三番目\else 二番目\fi\else 最初の式 $x\iff y$\fi";
    let main = r"\documentclass{beamer}\newif\iflate\newif\ifthird
\begin{document}
\input{frames}\latetrue\input{frames}\thirdtrue\input{frames}
\end{document}";
    fs::write(dir.path().join("frames.tex"), slides)?;
    fs::write(dir.path().join("main.tex"), main)?;
    for entry in ["main.tex", "frames.tex"] {
        let book = Book::read(&project, entry)?;
        let leaves: Vec<_> = book
            .leaves
            .iter()
            .filter(|v| v.path == "frames.tex")
            .map(|v| slides[v.start..v.end].trim())
            .collect();
        assert_eq!(leaves, [r"最初の式 $x\iff y$", "二番目", "三番目"]);
    }
    // The same offsets must apply to a live buffer with changed byte lengths.
    let edited = slides.replace("三番目", "三番目の説明");
    let (_, book) = Book::preview(
        &project,
        "frames.tex".into(),
        &std::collections::BTreeMap::from([("frames.tex".into(), edited.clone())]),
    )?;
    let last = book
        .leaves
        .iter()
        .rev()
        .find(|v| v.path == "frames.tex")
        .unwrap();
    assert_eq!(edited[last.start..last.end].trim(), "三番目の説明");
    // A missing switch definition or a mutation in the included file
    // prevents interpreting it as a set of disjoint slices.
    for extra in [r"\ifunknown other\fi", r"\latetrue", r"\iflate", r"\else"] {
        let unknown = format!("{slides}{extra}");
        fs::write(dir.path().join("frames.tex"), &unknown)?;
        let book = Book::read(&project, "main.tex")?;
        let leaves: Vec<_> = book
            .leaves
            .iter()
            .filter(|v| v.path == "frames.tex")
            .map(|v| &unknown[v.start..v.end])
            .collect();
        assert_eq!(leaves, [&unknown; 3]);
    }
    Ok(())
}

#[test]
fn xr_version_comments_give_locations_without_reassigning_labels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let root = dir.path();
    fs::create_dir_all(root.join("other"))?;
    fs::write(
        root.join("other/paper.tex"),
        r"\documentclass{amsart}
\begin{document}\input{chapter}\end{document}",
    )?;
    let chapter = root.join("other/chapter.tex");
    let text = r"\section{Current}\label{sec:live}
  % v2: lem:old（former name）; prop:old(ii); sec:live
% v2: lem:another
\begin{lemma}[A {nested [reference]}]\label{lem:new}Other text.\end{lemma}
% v3: lem:old
An argument in prose.
\label{lem:unrelated}
% v12: sec:prev
\section[Short]{Second}\label{sec:new}
Text % v2: lem:inline
\label{sec:unrelated}
\% v2: lem:escaped
\begin{verbatim}
% v2: lem:literal
\end{verbatim}
% v2: lem:unused
% old: lem:bad
";
    fs::write(&chapter, text.replace('\n', "\r\n"))?;
    fs::write(
        root.join("main.tex"),
        r"\documentclass{amsart}
\externaldocument[X-]{other/paper}
\begin{document}
% v2: lem:local
See \ref{X-lem:old}, \ref{X-lem:old}, \ref{X-prop:old}, \ref{X-sec:live},
\ref{X-sec:prev}, \ref{X-lem:inline}, \ref{X-lem:escaped}, \ref{X-lem:literal},
\ref{X-lem:bad}, \ref{X-lem:local}.
\end{document}",
    )?;
    let read = || Book::read(&project, "main.tex")?.document(false);
    let doc = read()?;
    let mut manifest = serde_json::json!({});
    doc.record_manifest(&mut manifest);
    let hints = &manifest["external_reference_hints"];
    assert_eq!(hints.as_object().unwrap().len(), 4, "{hints}");
    assert_eq!(
        hints["X-lem:inline"],
        serde_json::json!([{"path":"other/chapter.tex","line":10,"version":"v2"}])
    );
    assert_eq!(
        hints["X-lem:old"],
        serde_json::json!([
            {"path":"other/chapter.tex","line":2,"version":"v2","nearby_label":"lem:new"},
            {"path":"other/chapter.tex","line":5,"version":"v3"}
        ])
    );
    assert_eq!(hints["X-prop:old"][0], hints["X-lem:old"][0]);
    assert_eq!(hints["X-sec:prev"][0]["nearby_label"], "sec:new");
    assert!(doc
        .markers
        .iter()
        .any(|s| s == r#"\external_ref("X-lem:old","??")"#));
    assert!(doc.pending.iter().any(|s| s == "外部参照: X-lem:old"));
    assert!(doc
        .markers
        .iter()
        .any(|s| s == r#"\external_ref("X-sec:live","1")"#));
    assert!(!manifest.to_string().contains("Other text."));
    fs::write(chapter, r"\section{Updated}\label{lem:old}")?;
    let mut updated = serde_json::json!({});
    read()?.record_manifest(&mut updated);
    assert!(updated.get("external_reference_hints").is_none());
    Ok(())
}

#[test]
fn xr_expands_the_other_papers_inputs_without_adding_edit_targets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let root = dir.path();
    fs::create_dir_all(root.join("other/parts"))?;
    fs::create_dir_all(root.join("other/output"))?;
    fs::write(
        root.join("other/output/paper.aux"),
        r"\newlabel{thm}{{44}{12}}",
    )?;
    fs::write(
        root.join("other/defs.tex"),
        r"\newtheorem{theorem}{Theorem}[section]",
    )?;
    fs::write(
        root.join("other/parts/first.tex"),
        r"\section{First}\label{first}\begin{theorem}\label{thm}Private text.\end{theorem}",
    )?;
    fs::write(
        root.join("other/paper.tex"),
        r"\documentclass{amsart}
        \externaldocument[skip:]{unrelated}
        \input{defs}
        \begin{document}
        \input{parts/first}
        \include{parts/later}
        \section{Last}\label{last}
        \bibliography{unrelated}
        \end{document}",
    )?;
    fs::write(
        root.join("main.tex"),
        r"\documentclass{amsart}
        \externaldocument[P:]{other/output/paper.aux}
        \begin{document}
        See \ref{P:first}, \ref{P:thm} and \ref{P:last}.
        \end{document}",
    )?;
    let read = || Book::read(&project, "main.tex");
    let book = read()?;
    let doc = book.document(false)?;
    assert!(
        doc.markers
            .iter()
            .any(|s| s == r#"\external_ref("P:thm","1.1")"#),
        "{:?}",
        doc.markers
    );
    assert!(doc.pending.iter().any(|s| s.contains("P:last")));
    assert!(book.waiting.paths.contains("other/parts/later.tex"));
    fs::write(root.join("other/parts/later.tex"), r"\section{Second}")?;
    let book = read()?;
    let doc = book.document(false)?;
    assert!(doc.pending.is_empty(), "{:?}", doc.pending);
    assert!(doc
        .markers
        .iter()
        .any(|s| s == r#"\external_ref("P:last","3")"#));
    assert!(!book.tex.contains("Private text"));
    assert!(book.leaves.iter().all(|l| l.path == "main.tex"));
    assert!(book.files.contains_key("other/parts/later.tex"));
    assert!(book.files.contains_key("other/defs.tex"));
    assert!(book.files.keys().all(|key| key.ends_with(".tex")));
    assert!(book.waiting.paths.is_empty(), "{:?}", book.waiting.paths);
    fs::write(root.join("other/parts/later.tex"), r"\input{paper}")?;
    assert!(read()?
        .document(false)?
        .pending
        .iter()
        .any(|s| s.contains("P:last")));
    for parent in ["output", "out", "build", ".temp"] {
        assert_eq!(super::xr::source(&format!("{parent}/paper")), "paper");
    }
    fs::write(
        root.join("other/output/paper.tex"),
        r"\documentclass{article}
        \begin{document}\section{Short edition}\label{last}\end{document}",
    )?;
    let explicit = read()?;
    assert!(explicit.files.contains_key("other/output/paper.tex"));
    assert!(!explicit.files.contains_key("other/paper.tex"));
    assert!(explicit
        .document(false)?
        .markers
        .iter()
        .any(|s| s == r#"\external_ref("P:last","1")"#));
    Ok(())
}

#[test]
fn relative_reference_is_paper_local_and_never_the_top_level_library() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let p = root(&dir);
    for folder in ["reading/reference", "reference"] {
        fs::create_dir_all(p.root.join(folder))?;
    }
    let source = r"\documentclass{article}\begin{document}
        \lstinputlisting{reference/code.py}\includegraphics{reference/plot.png}
        \end{document}";
    for name in ["main.tex", "reading/main.tex"] {
        fs::write(p.root.join(name), source)?;
    }
    fs::write(p.root.join("reference/code.py"), "reserved")?;
    fs::write(p.root.join("reference/plot.png"), b"\x89PNG\r\n\x1a\nA")?;
    let read = |name: &str| -> Result<Book> {
        let mut b = Book::read(&p, name)?;
        b.load_media(&p, name, false, &[])?;
        Ok(b)
    };
    let root = read("main.tex")?;
    assert!(
        root.listings.is_empty() && root.media.files.is_empty() && root.waiting.paths.is_empty()
    );
    let book = read("reading/main.tex")?;
    assert!(book.waiting.paths.contains("reading/reference/code.py"));
    assert!(book.waiting.paths.contains("reading/reference/plot.png"));
    fs::write(p.root.join("reading/reference/code.py"), "print(42)")?;
    fs::write(
        p.root.join("reading/reference/plot.png"),
        b"\x89PNG\r\n\x1a\nB",
    )?;
    let book = read("reading/main.tex")?;
    assert_eq!(book.listings["reference/code.py"], "print(42)");
    assert!(book.media.files.contains_key("figure-1.png"));
    Ok(())
}

#[test]
fn archived_external_names_require_a_unique_sibling_and_all_referenced_labels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    for folder in ["papers/series-1", "papers/series-2/send"] {
        fs::create_dir_all(dir.path().join(folder))?;
    }
    let entry = "papers/series-2/send/old.tex";
    let target = "papers/series-1/series-1_en.tex";
    let referenced = r"\documentclass{article}\begin{document}\section{Alpha}\label{a}\section{Beta}\label{b}\section{Gamma}\label{c}\end{document}";
    fs::write(
        dir.path().join(entry),
        r"\documentclass{article}\externaldocument[P:]{series1}
        \begin{document}\Cref{P:a,P:b,P:c}\end{document}",
    )?;
    fs::write(dir.path().join(target), referenced)?;
    let load = || Book::read_with_options(&project, entry, true);
    let book = load()?;
    assert!(book.files.contains_key(target));
    assert!(book.document(false)?.pending.is_empty());
    fs::write(
        dir.path().join(target),
        referenced.replace("{c}", "{other}"),
    )?;
    assert!(!load()?.files.contains_key(target));
    fs::write(dir.path().join(target), referenced)?;
    fs::write(
        dir.path().join("papers/series-1/series-1_ja.tex"),
        referenced,
    )?;
    assert!(!load()?.files.contains_key(target));
    Ok(())
}

#[test]
fn missing_submission_bibliographies_require_all_keys_and_one_database() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let d = dir.path().join("papers/study");
    fs::create_dir_all(d.join("variants"))?;
    let name = "papers/study/variants/old.tex";
    let tex = r"\documentclass{article}\begin{document}\cite[1]{a, b}\bibliography{submitted/study/old}\end{document}";
    fs::write(dir.path().join(name), tex)?;
    let bib = "@book{a,title={First}}\n@book{b,title={Second}}";
    let db = d.join("study_en.bib");
    fs::write(&db, bib)?;
    let read = || Book::read_with_options(&project, name, true);
    let got = read()?;
    assert_eq!(got.bib, bib);
    assert!(got.files.contains_key("papers/study/study_en.bib"));
    assert_eq!(
        got.relocated.values().next().unwrap(),
        "papers/study/study_en.bib"
    );
    fs::write(&db, "@book{a,title={First}}")?;
    assert!(read()?.bib.is_empty());
    fs::write(&db, bib)?;
    fs::write(dir.path().join(name), tex.replace("a, b", "a"))?;
    assert!(read()?.bib.is_empty());
    fs::write(dir.path().join(name), tex)?;
    fs::write(d.join("study_ja.bib"), bib)?;
    assert!(read()?.bib.is_empty());
    Ok(())
}

#[test]
fn local_slides_keep_labels_crops_and_optional_slot_in_source_units() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    fs::write(
        project.root.join("meeting.tex"),
        r"\documentclass{beamer}
\usepackage{deck,broken}
\begin{document}
\begin{frame}[plain]
\begin{gdpage}
\GDrect{0}{2}{200}{80}{F8F9FA}
\GDtext{10}{55.5}{180}{r}{15}{0140FF}{\textbf{A   B \#1}}
\GDphoto{10}{100}{240}{80}{photo.png}{First}{Second}
\GDpanel{20}{30}{70}{50}{800}{600}{40bp 60bp 80bp 120bp}{fig.jpg}
\end{gdpage}
\note{For speakers only.\par A second note.}
\end{frame}
\end{document}",
    )?;
    fs::write(project.root.join("broken.sty"), [255, 254, 0, 0])?;
    fs::write(
        project.root.join("deck.sty"),
        r"\setbeamercolor{normal text}{fg=black,bg=white}
\setbeamertemplate{footline}{}
\newenvironment{gdpage}{\setlength{\unitlength}{0.2mm}\begin{picture}(800,450)}{\end{picture}}
\newcommand{\GDphoto}[7]{\IfFileExists{./#5}{}{\GDrect{#1}{#2}{#3}{#4}{0000FF}
\GDtext{#1}{\fpeval{#2+#4/2-12}}{#3}{c}{20}{111111}{#6}}}",
    )?;
    let mut book = Book::read(&project, "meeting.tex")?;
    let doc = book.document(false)?;
    assert!(doc.notes.iter().any(|s| s.contains("broken.sty")));
    assert_eq!(doc.pending.len(), 1, "{:?}", doc.pending);
    assert!(doc.pending[0].starts_with(r"\GDpanel"));
    assert_eq!(doc.media_requests.len(), 2);
    book.media.names.insert(
        r"\includegraphics{fig.jpg}".into(),
        "meeting-figure-1.jpg".into(),
    );
    let doc = book.document(false)?;
    assert!(doc.pending.is_empty());
    let text = doc.markers.join("\n");
    for s in [
        r"\rect_at(0, 0.4, 40, 16, ink(248, 249, 250))",
        r#"\text_box(align = "right", bold = true, 2, 11.1, 36, 3, ink(1, 64, 255))[A B "#,
        r"\rect_at(2, 20, 48, 16, ink(0, 0, 255))",
        r#"\text_box(align = "center", 2, 25.6, 48, 4, ink(17, 17, 17))[First]"#,
        r#"\image_at(trim = crop(0.05, 0.2, 0.1, 0.1), 4, 6, 14, 10, "meeting-figure-1.jpg")"#,
        "\\speaker_notes{\n\nFor speakers only.\n\nA second note.\n\n}",
    ] {
        assert!(text.contains(s), "missing {s} in {text}");
    }
    assert!(doc.placed_images.contains("meeting-figure-1.jpg"));
    assert!(!text.contains(r"\GD"));
    Ok(())
}

#[test]
fn a_missing_style_does_not_hide_unknown_or_malformed_picture_commands() -> Result<()> {
    let doc = super::super::normalize::Document::parse(
        r"\documentclass{beamer}
\begin{document}\begin{frame}\begin{gdpage}
\GDtext{12}{22}{100}{c}{22}{FF0000}{Editable}
\GDrect{1}{0}{0}{70}{123456}
\Unknown{unresolved}
\GDtext{12}{22}{20}{l}{15}{FF0000}{Last}
\end{gdpage}\end{frame}\end{document}",
        false,
    )?;
    assert_eq!(doc.pending.len(), 2);
    assert!(doc.markers.iter().any(|m| m.ends_with("[Editable]")));
    assert!(doc.markers.iter().any(|m| m.ends_with("[Last]")));
    assert!(doc.notes.iter().any(|m| m.contains("gdbeamer.sty")));
    Ok(())
}

#[test]
fn editor_root_selects_a_verified_sibling_edition_for_import_and_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    fs::create_dir(project.root.join("editions"))?;
    fs::create_dir(project.root.join("paper"))?;
    let master = "editions/new draft.tex";
    let child = "paper/intro.tex";
    let text = concat!(
        "\u{feff}% !TeX program = lualatex\n",
        "  %!TEX   Root = \"../editions/new draft.tex\"\n",
        "Intro $\\Sphere$."
    );
    let parent = r"\documentclass{article}
\newcommand{\Sphere}{\mathbb{S}}
\begin{document}New edition.\input{../paper/intro}\end{document}";
    fs::write(project.root.join(master), parent)?;
    fs::write(project.root.join(child), text)?;
    fs::write(
        project.root.join("paper/old.tex"),
        r"\documentclass{article}\begin{document}Old edition.\input{intro}\end{document}",
    )?;
    let part = Book::read(&project, child)?;
    assert_eq!(part.parent.as_deref(), Some(master));
    assert!(part.tex.contains(r"\newcommand{\Sphere}"));
    assert!(!part.tex.contains("New edition"));
    assert!(!part.files.contains_key("paper/old.tex"));
    let buffers = [(child.to_owned(), text.replace("Intro", "Edited"))].into();
    let (name, preview) = Book::preview(&project, child.into(), &buffers)?;
    assert_eq!(name, master);
    assert!(preview.tex.contains("Edited"));
    assert!(preview.tex.contains("New edition"));

    // A master that has stopped including this file isn't a match.
    fs::write(
        project.root.join(master),
        parent.replace(r"\input{../paper/intro}", ""),
    )?;
    let stale = Book::read(&project, child)?;
    assert!(stale.parent.is_none());
    assert!(stale
        .styles
        .warnings
        .iter()
        .any(|s| s.contains("!TeX root")));
    fs::remove_file(project.root.join(master))?;
    let missing = Book::read(&project, child)?;
    assert!(missing.parent.is_none());
    assert!(missing.waiting.paths.contains(master));
    fs::write(project.root.join(child), "Intro\n% !TeX root = missing.tex")?;
    assert_eq!(
        Book::read(&project, child)?.parent.as_deref(),
        Some("paper/old.tex")
    );
    Ok(())
}

#[test]
fn editor_roots_stay_inside_the_project_and_cannot_choose_between_conflicting_hints() {
    use super::paths::{root, Root};
    let child = "text/intro.tex";
    for invalid in [
        "../..//elsewhere.tex",
        "../../elsewhere.tex",
        "/outside.tex",
        "../reference/doc.tex",
        r"C:\private\doc.tex",
        "../build/generated.tex",
        "./intro.tex",
        "input.bib",
        "a.tex\n% !TeX root = b.tex",
    ] {
        let source = format!("% !TeX root = {invalid}\nSection");
        assert!(matches!(root(child, &source), Root::Invalid), "{invalid}");
    }
    assert!(matches!(root(child, "% !TeX root = ..\\main.tex"), Root::Named(s) if s == "main.tex"));
    assert!(matches!(
        root(child, "\\begin{verbatim}\n% !TeX root = main.tex"),
        Root::Discover
    ));
}

#[test]
fn directory_constants_link_sections_and_reject_nonliteral_reassignments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let p = root(&dir);
    fs::create_dir(p.root.join("sections"))?;
    let parent = r"\documentclass{article}
\newcommand{\pieces}{sections}
\input{\pieces/defs}
\begin{document}
\input{\pieces{}/topic}
\end{document}";
    fs::write(p.root.join("main.tex"), parent)?;
    fs::write(
        p.root.join("sections/defs.tex"),
        r"\newcommand{\U}{\mathcal{U}}",
    )?;
    fs::write(p.root.join("sections/topic.tex"), r"Chapter $x\in\U$")?;
    let part = Book::read(&p, "sections/topic.tex")?;
    assert_eq!(part.parent.as_deref(), Some("main.tex"));
    assert!(part.tex.contains(r"\newcommand{\U}"));
    let mut names = super::paths::Names::default();
    names.observe(r"\def\prefix{sections}", "def");
    assert_eq!(names.expand(r"\prefix/a").as_deref(), Some("sections/a"));
    names.observe(r"\def\prefix{\unknown}", "def");
    assert!(names.expand(r"\prefix/a").is_none());
    names.observe(r"\def\prefix{../outside}", "def");
    assert!(names.expand(r"\prefix/a").is_none());
    Ok(())
}

#[test]
fn local_packages_can_initialize_named_font_sizes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    fs::write(
        project.root.join("layout.sty"),
        r"\newcommand{\store}[3]{\expandafter\def\csname label@#1\endcsname{\fontsize{#2}{#3}\selectfont}}
        \newcommand{\face}[1]{\csname label@#1\endcsname}
        \store{credit}{7}{8.5}\store{big}{14}{16}",
    )?;
    fs::write(
        project.root.join("file.tex"),
        r"\documentclass{beamer}\usepackage{layout}
        \begin{document}\begin{frame}{Title}
        {\face{credit}Data} {\face{big}Text}
        \end{frame}\end{document}",
    )?;
    let book = Book::read(&project, "file.tex")?;
    let doc = book.document(false)?;
    assert!(book.tex.contains(r"\store{credit}{7}{8.5}"));
    assert!(!doc
        .text
        .split_once(r"\begin{document}")
        .unwrap()
        .1
        .contains(r"\face"));
    Ok(())
}

#[test]
fn style_options_select_the_same_branch_in_dependencies_and_in_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = root(&dir);
    let styles = ".agents/skills/lectures/assets/slides";
    let assets = project.root.join(styles);
    fs::create_dir_all(&assets)?;
    fs::create_dir_all(project.root.join("chapters"))?;
    let path = "chapters/intro.tex";
    fs::write(
        assets.join("bundle.sty"),
        r"\newif\ifnative\nativefalse
\DeclareOption{local}{\nativetrue}
\DeclareOption{other}{\nativefalse}
\ProcessOptions\relax
\ifnative\RequirePackage[ja]{language}\else\RequirePackage[en]{language}\fi",
    )?;
    fs::write(
        assets.join("language.sty"),
        r"\newif\ifjapanese
\DeclareOption{ja}{\japanesetrue}
\DeclareOption{en}{\japanesefalse}
\ProcessOptions*
\newcommand{\alternative}[2]{\ifjapanese#2\else#1\fi}
\ifjapanese\newcommand{\which}{LOCAL}\else\newcommand{\which}{OTHER}\fi",
    )?;
    for (opt, yes, no, tag) in [
        ("local", "円", "circle", "LOCAL"),
        ("other", "circle", "円", "OTHER"),
    ] {
        fs::write(
            project.root.join(path),
            format!(
                r"\documentclass{{beamer}}
\usepackage[{opt}]{{../{styles}/bundle}}
\begin{{document}}
\begin{{frame}}{{\alternative{{English}}{{日本語}}}}
\which\ \alternative{{circle $a$}}{{円 $b$}}
\end{{frame}}
\end{{document}}"
            ),
        )?;
        let book = Book::read(&project, path)?;
        assert_eq!(
            book.manifest(path)["styles"].as_array().unwrap().len(),
            2,
            "{}",
            book.tex
        );
        let doc = book.document(false)?;
        // The scanner intentionally retains the original declaration for
        // math conversion. Every call in the visible body must be resolved.
        let body = doc.text.split_once(r"\begin{document}").unwrap().1;
        let (title, math) = if opt == "local" {
            ("日本語", "$b$")
        } else {
            ("English", "$a$")
        };
        assert!(
            body.contains(yes)
                && !body.contains(no)
                && body.contains(tag)
                && body.contains(title)
                && body.contains(math)
                && !body.contains(r"\alternative"),
            "{}\n{}",
            book.tex,
            doc.text
        );
    }
    for denied in [
        "SKILL.md",
        "assets/example.tex",
        "assets/.hidden/file.sty",
        "secret.sty",
        "assets/../other.sty",
    ] {
        let rel = format!(".agents/skills/lectures/{denied}");
        let path = project.root.join(&rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, "private")?;
        assert!(project
            .resolve_input(&rel, crate::bridge::InputKind::Style)
            .is_err());
    }
    assert!(project
        .read_bytes(&format!("{styles}/bundle.sty"), false)
        .is_err());
    Ok(())
}

#[test]
fn shared_sections_keep_only_common_definitions_and_both_language_arguments() -> Result<()> {
    let root_dir = tempfile::tempdir()?;
    let p = root(&root_dir);
    fs::create_dir(p.root.join("pieces"))?;
    for (name, flag, font) in [
        ("one", "firsttrue", "mathcal"),
        ("two", "firstfalse", "mathbb"),
    ] {
        fs::write(
            p.root.join(format!("{name}.tex")),
            format!(
                r"\documentclass{{article}}
\newif\iffirst\{flag}
\newcommand{{\lang}}[2]{{\iffirst#2\else#1\fi}}
\newcommand{{\Space}}{{\mathbb{{R}}}}
\newcommand{{\Different}}{{\{font}{{N}}}}
\begin{{document}}
\input{{pieces/a}}
\end{{document}}"
            ),
        )?;
    }
    let path = "pieces/a.tex";
    fs::write(
        p.root.join(path),
        r"\section{\lang{Title}{表題}}
\lang{English $A \in \Space$}{日本語 $B \in \Space$}",
    )?;
    let shared = Book::read(&p, path)?;
    assert!(shared.parent.is_none());
    assert_eq!(shared.shared_parents, ["one.tex", "two.tex"]);
    assert!(shared.tex.contains(r"\newcommand{\Space}"));
    assert!(!shared.tex.contains(r"\Different"));
    let doc = shared.document(false)?;
    assert!(
        doc.text.contains("English") && doc.text.contains("日本語"),
        "{}",
        doc.text
    );
    if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_some() {
        let (folder, text, map) = p.document_draft(path)?;
        for word in [
            "English",
            "日本語",
            "bb(R)",
            r"\alternate_text[",
            "my second_version = false",
        ] {
            assert!(text.contains(word), "{text}");
        }
        assert!(!text.contains(r"\literal("), "{text}");
        p.verify_migration(&folder, &text, &map)?;
        fs::write(
            p.root.join("two.tex"),
            r"\documentclass{article}\begin{document}\input{pieces/a}\end{document}",
        )?;
        assert!(p.verify_migration(&folder, &text, &map).is_err());
    }
    Ok(())
}
