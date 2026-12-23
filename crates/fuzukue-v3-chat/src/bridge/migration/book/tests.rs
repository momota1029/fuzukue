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
