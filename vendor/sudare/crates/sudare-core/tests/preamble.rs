use std::{collections::HashMap, fs, path::PathBuf};

use sudare_core::{
    FileProvider, FsProvider, Limits, PreambleProblem, preamble_directives, resolve_preamble,
};

#[test]
fn preview_directives_return_original_spans_outside_literals() {
    let source = r"\documentclass[11pt]{article}
% \input{comment}
\usepackage{amsmath}
\verb|\input{literal}|
\begin{verbatim}
\input{literal}
\end{verbatim}
\newcommand{\twice}[1]{#1+#1}
\input{defs}
\input{\dynamic}
$x$";
    let directives = preamble_directives(source);
    assert_eq!(
        directives.iter().map(|span| span.slice(source).unwrap()).collect::<Vec<_>>(),
        [r"\documentclass[11pt]{article}", r"\usepackage{amsmath}", r"\input{defs}"]
    );
}

#[derive(Default)]
struct Mem(HashMap<String, String>);
impl Mem {
    fn with(files: &[(&str, &str)]) -> Self {
        Self(
            files
                .iter()
                .map(|(p, t)| (p.to_string(), t.to_string()))
                .collect(),
        )
    }
}
impl FileProvider for Mem {
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
    fn tex_files(&self) -> Vec<String> {
        self.0
            .keys()
            .filter(|k| k.ends_with(".tex"))
            .cloned()
            .collect()
    }
}

fn run(m: &Mem, file: &str, before: usize) -> sudare_core::Preamble {
    let text = m.0[file].clone();
    resolve_preamble(m, file, &text, before.min(text.len()), &Limits::default())
}

#[test]
fn follows_input_include_and_local_packages_in_order() {
    let m = Mem::with(&[
        (
            "p/main.tex",
            "\\documentclass{article}\n\\usepackage{amsmath}\n\\usepackage{local}\n\\input{defs}\n\\include{more.tex}\n\\newcommand{\\own}{o}\n$x$",
        ),
        (
            "p/local.sty",
            "\\newcommand{\\fromsty}{s}\n\\RequirePackage{inner}",
        ),
        ("p/inner.sty", "\\def\\inner#1{[#1]}"),
        (
            "p/defs.tex",
            "\\newcommand{\\a}[1]{(#1)}\n\\DeclareMathOperator*{\\op}{Op}",
        ),
        (
            "p/more.tex",
            "\\DeclarePairedDelimiter{\\norm}{\\lVert}{\\rVert}",
        ),
    ]);
    let r = run(&m, "p/main.tex", usize::MAX);
    assert_eq!(
        r.source,
        "\\newcommand{\\fromsty}{s}\n\\def\\inner#1{[#1]}\n\\newcommand{\\a}[1]{(#1)}\n\\DeclareMathOperator*{\\op}{Op}\n\\DeclarePairedDelimiter{\\norm}{\\lVert}{\\rVert}\n"
    );
    assert_eq!(
        r.files,
        ["p/local.sty", "p/inner.sty", "p/defs.tex", "p/more.tex"]
    );
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    // The own file's definition is left to the caller, and `before` cuts includes.
    assert!(!r.source.contains("\\own"));
    let cut = m.0["p/main.tex"].find("\\input").unwrap();
    assert!(!run(&m, "p/main.tex", cut).source.contains("\\a"));
}

#[test]
fn search_order_and_workspace_relative_paths() {
    let m = Mem::with(&[
        ("w/main.tex", "\\documentclass{x}\\input{sec/a}"),
        (
            "w/sec/a.tex",
            "\\input{b}\\input{shared}\\input{w/abs}\\newcommand{\\a}{1}",
        ),
        ("w/b.tex", "\\newcommand{\\fromroot}{2}"),
        ("w/sec/b.tex", "\\newcommand{\\fromsec}{3}"),
        ("w/shared.tex", "\\newcommand{\\projectwins}{4}"),
        ("shared.tex", "\\newcommand{\\workspaceloses}{5}"),
        ("w/abs.tex", "\\newcommand{\\workspacerel}{6}"),
    ]);
    let r = run(&m, "w/main.tex", usize::MAX);
    // `b` is found next to the including file before the project root.
    assert!(r.source.contains("\\fromsec") && !r.source.contains("\\fromroot"));
    // The project root comes before the workspace root.
    assert!(r.source.contains("\\projectwins") && !r.source.contains("\\workspaceloses"));
    // A path written from the workspace root still resolves.
    assert!(r.source.contains("\\workspacerel"));
}

#[test]
fn part_file_gets_its_parents_definitions_before_the_input() {
    let m = Mem::with(&[
        (
            "p/main.tex",
            "\\documentclass{article}\n\\newcommand{\\early}{e}\n\\input{parts/one}\n\\newcommand{\\late}{l}",
        ),
        ("p/parts/one.tex", "$\\early$ \\newcommand{\\mine}{m}"),
        ("p/other/loose.tex", "\\newcommand{\\unrelated}{u}"),
    ]);
    let r = run(&m, "p/parts/one.tex", usize::MAX);
    assert!(r.source.contains("\\early"));
    assert!(!r.source.contains("\\late"), "defined after the input");
    assert!(!r.source.contains("\\unrelated"));
    assert!(!r.source.contains("\\mine"));
    assert_eq!(r.files, ["p/main.tex"]);
}

#[test]
fn chain_of_parents_comes_outermost_first() {
    let m = Mem::with(&[
        (
            "a/main.tex",
            "\\documentclass{x}\\newcommand{\\top}{1}\\input{mid}",
        ),
        ("a/mid.tex", "\\newcommand{\\middle}{2}\\input{leaf}"),
        ("a/leaf.tex", "text"),
    ]);
    let r = run(&m, "a/leaf.tex", usize::MAX);
    assert_eq!(
        r.source,
        "\\newcommand{\\top}{1}\n\\newcommand{\\middle}{2}\n"
    );
}

#[test]
fn ambiguous_parents_are_dropped_with_a_diagnostic() {
    let m = Mem::with(&[
        ("p/a.tex", "\\documentclass{x}\\input{part}"),
        ("p/b.tex", "\\documentclass{x}\\input{part}"),
        ("p/part.tex", "x"),
    ]);
    let r = run(&m, "p/part.tex", usize::MAX);
    assert_eq!(r.source, "");
    assert_eq!(r.diagnostics[0].problem, PreambleProblem::AmbiguousParent);
}

#[test]
fn cycles_missing_and_escaping_paths_fail_safely() {
    let m = Mem::with(&[
        (
            "main.tex",
            "\\documentclass{x}\\input{a}\\input{missing}\\input{../outside}\\usepackage{amsmath}",
        ),
        ("a.tex", "\\newcommand{\\a}{1}\\input{b}"),
        ("b.tex", "\\newcommand{\\b}{2}\\input{a}"),
    ]);
    let r = run(&m, "main.tex", usize::MAX);
    assert_eq!(r.source, "\\newcommand{\\a}{1}\n\\newcommand{\\b}{2}\n");
    let problems: Vec<_> = r
        .diagnostics
        .iter()
        .map(|d| (d.target.as_str(), d.problem))
        .collect();
    assert!(problems.contains(&("a", PreambleProblem::Cycle)));
    assert!(problems.contains(&("missing", PreambleProblem::NotFound)));
    assert!(problems.contains(&("../outside", PreambleProblem::NotFound)));
    // A standard package without a local file is not an error.
    assert!(!problems.iter().any(|p| p.0 == "amsmath"));
}

#[test]
fn depth_file_size_and_count_limits() {
    let mut files = vec![(
        "main.tex".to_string(),
        "\\documentclass{x}\\input{f0}".to_string(),
    )];
    for i in 0..12 {
        files.push((
            format!("f{i}.tex"),
            format!("\\newcommand{{\\m{i}}}{{}}\\input{{f{}}}", i + 1),
        ));
    }
    let m = Mem(files.into_iter().collect());
    let r = run(&m, "main.tex", usize::MAX);
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.problem == PreambleProblem::TooDeep)
    );
    assert!(r.source.contains("\\m0") && !r.source.contains("\\m11"));

    let big = Mem::with(&[
        ("main.tex", "\\documentclass{x}\\input{big}\\input{ok}"),
        ("big.tex", "\\newcommand{\\big}{xxxxxxxxxx}"),
        ("ok.tex", "\\newcommand{\\ok}{1}"),
    ]);
    let limits = Limits {
        max_file_bytes: 20,
        ..Limits::default()
    };
    let text = big.0["main.tex"].clone();
    let r = resolve_preamble(&big, "main.tex", &text, text.len(), &limits);
    assert_eq!(r.source, "\\newcommand{\\ok}{1}\n");
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.problem == PreambleProblem::TooLarge)
    );

    let many = Mem::with(&[
        ("main.tex", "\\documentclass{x}\\input{a}"),
        (
            "a.tex",
            "\\newcommand{\\a}{}\\newcommand{\\b}{}\\newcommand{\\c}{}",
        ),
    ]);
    let limits = Limits {
        max_definitions: 2,
        ..Limits::default()
    };
    let text = many.0["main.tex"].clone();
    let r = resolve_preamble(&many, "main.tex", &text, text.len(), &limits);
    assert_eq!(r.source.lines().count(), 2);
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.problem == PreambleProblem::LimitReached)
    );
}

#[test]
fn definitions_inside_groups_and_unterminated_ones_are_skipped() {
    let m = Mem::with(&[
        ("main.tex", "\\documentclass{x}\\input{a}"),
        (
            "a.tex",
            "{\\newcommand{\\local}{1}}\\newcommand{\\broken}{1\n\\newcommand{\\after}{2}",
        ),
    ]);
    let r = run(&m, "main.tex", usize::MAX);
    assert!(!r.source.contains("\\local"));
    assert!(!r.source.contains("\\after") || !r.source.contains("\\broken"));
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sudare-preamble-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn fs_provider_resolves_a_real_directory_tree() {
    let t = TempDir::new("tree");
    fs::create_dir_all(t.0.join("proj/parts")).unwrap();
    fs::write(
        t.0.join("proj/main.tex"),
        "\\documentclass{x}\n\\usepackage{mine}\n\\newcommand{\\early}{e}\n\\input{parts/one}",
    )
    .unwrap();
    fs::write(t.0.join("proj/mine.sty"), "\\newcommand{\\pkg}{p}").unwrap();
    fs::write(t.0.join("proj/parts/one.tex"), "$\\early$").unwrap();
    let provider = FsProvider::new(&t.0);
    let text = fs::read_to_string(t.0.join("proj/parts/one.tex")).unwrap();
    let r = resolve_preamble(
        &provider,
        "proj/parts/one.tex",
        &text,
        text.len(),
        &Limits::default(),
    );
    assert_eq!(
        r.source,
        "\\newcommand{\\pkg}{p}\n\\newcommand{\\early}{e}\n"
    );
    assert!(provider.read("../x").is_none());
    assert!(provider.read("proj/missing.tex").is_none());
}

#[cfg(unix)]
#[test]
fn fs_provider_does_not_follow_links_or_read_large_files() {
    let t = TempDir::new("links");
    fs::write(t.0.join("secret.tex"), "\\newcommand{\\s}{1}").unwrap();
    fs::create_dir_all(t.0.join("p")).unwrap();
    std::os::unix::fs::symlink(t.0.join("secret.tex"), t.0.join("p/link.tex")).unwrap();
    std::os::unix::fs::symlink(&t.0, t.0.join("p/dirlink")).unwrap();
    fs::write(t.0.join("p/big.tex"), "x".repeat(100)).unwrap();
    let provider = FsProvider::new(&t.0).with_max_bytes(50);
    assert!(provider.read("p/link.tex").is_none());
    assert!(provider.read("p/dirlink/secret.tex").is_none());
    assert!(provider.read("p/big.tex").is_none());
    assert!(provider.read("secret.tex").is_some());
    assert!(!provider.tex_files().iter().any(|p| p.contains("link")));
}
