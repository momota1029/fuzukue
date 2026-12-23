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
