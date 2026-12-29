//! A shared preamble by itself has no pages. Show each math command in
//! use, so the normal formula translator can also emit editable definitions.
//! Commands for text and drawings are documented without executing the example.
//! Decline the whole sheet as soon as we encounter any manuscript content.
use super::{command, declaration, group, opaque, option, skip_option, strip_comments};
use std::collections::BTreeMap;
use std::fmt::Write;

fn abstract_in(hook: &str) -> Option<&str> {
    let (_, text) = hook.split_once(r"\begin{abstract}")?;
    Some(text.split_once(r"\end{abstract}")?.0.trim())
}

fn text_body(body: &str) -> bool {
    [
        r"\tikz",
        r"\bfseries",
        r"\csname",
        r"\begingroup",
        r"\hyperref",
        r"\expandafter",
        r"\gdef",
        r"\edef",
        r"\fontsize",
        r"\includegraphics",
        r"\href",
        r"\fbox",
        r"\makebox",
    ]
    .iter()
    .any(|cmd| body.contains(cmd))
}

fn math_body(name: &str, body: &str) -> bool {
    !matches!(
        name,
        "maketitle" | "appendix" | "proofname" | "arraystretch"
    ) && !body.is_empty()
        && !body.contains(['$', '\n'])
        && body.is_ascii()
        && ![
            r"\textbf", r"\textit", r"\par ", r"\par\", r"\hfill", r"\begin", r"\input", r"\let",
            r"\def", r"\Alph", r"\arabic", r"\ref", r"\label",
        ]
        .iter()
        .any(|s| body.contains(s))
}

pub(in super::super) fn definitions_sheet(source: &str) -> Option<String> {
    let mut s = source.trim_start_matches('\u{feff}').trim_start();
    let mut calls = BTreeMap::new();
    let mut examples = BTreeMap::new();
    let mut theorem = BTreeMap::new();
    let mut title = false;
    let mut summary = None;
    while !s.is_empty() {
        if s.starts_with('%') {
            s = opaque(s)?.trim_start();
            continue;
        }
        if let Some(d) = declaration(s) {
            if d.name == "maketitle" {
                summary = abstract_in(d.body).or(summary);
            } else if d.count <= 9
                && d.name.len() <= 96
                && d.name.bytes().all(|b| b.is_ascii_alphabetic())
            {
                let body = strip_comments(d.body);
                let n = d.count.checked_sub(usize::from(d.default.is_some()))?;
                if text_body(&body) {
                    examples.insert(d.name, n);
                    calls.remove(d.name);
                } else if math_body(d.name, body.trim()) {
                    calls.insert(d.name, n);
                    examples.remove(d.name);
                }
            }
            s = d.tail.trim_start();
        } else {
            let (cmd, tail) = command(s)?;
            let args = tail.strip_prefix('*').unwrap_or(tail);
            s = match cmd {
                "let" => {
                    command(
                        command(tail.trim_start())?
                            .1
                            .trim_start()
                            .trim_start_matches('=')
                            .trim_start(),
                    )?
                    .1
                }
                "newtheoremstyle" => super::statements::design::fields(args)?.1,
                "newtheorem" => {
                    let (name, t) = group(args)?;
                    let (caption, t) = group(skip_option(t))?;
                    if name.bytes().all(|b| b.is_ascii_alphabetic())
                        && !caption.contains(['\\', '{', '}', '$', '%', '#'])
                    {
                        theorem.insert(name, caption);
                    }
                    skip_option(t)
                }
                "DeclareMathOperator" => {
                    let (name, t) = group(args)?;
                    let name = name.strip_prefix('\\')?;
                    if name.len() <= 96 && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        calls.insert(name, 0);
                    }
                    group(t)?.1
                }
                "AtBeginDocument" => {
                    let (body, t) = group(args)?;
                    summary = abstract_in(body).or(summary);
                    t
                }
                "title" => {
                    title = true;
                    group(skip_option(args))?.1
                }
                "raggedbottom" | "flushbottom" | "makeatletter" | "makeatother"
                | "allowdisplaybreaks" | "sloppy" | "fussy" => skip_option(args),
                _ if super::super::registers::register(cmd).is_some() => {
                    super::parameters::layout_assignment(cmd, args)?
                }
                _ if matches!(cmd, "parindent" | "normalparindent" | "emergencystretch")
                    || super::super::registers::caption_length(cmd).is_some() =>
                {
                    super::parameters::layout_assignment(cmd, args)?
                }
                "linespread" | "aliascntresetthe" => group(args)?.1,
                "crefname" | "Crefname" => group(group(group(args)?.1)?.1)?.1,
                "creflabelformat" | "setlength" | "numberwithin" | "setbeamercolor"
                | "setbeamerfont" | "newaliascnt" => group(group(args)?.1)?.1,
                "setbeamertemplate" => {
                    let rest = group(args)?.1;
                    group(rest).or_else(|| option(rest))?.1
                }
                "documentclass" | "usepackage" | "theoremstyle" | "setlist" | "author" | "date"
                | "AtEndDocument" | "usetheme" | "usecolortheme" | "usefonttheme"
                | "setbeamersize" => group(skip_option(args))?.1,
                _ => return None,
            }
            .trim_start();
        }
        if calls.len() + examples.len() + theorem.len() > 512 {
            return None;
        }
    }
    if calls.is_empty() && examples.is_empty() && theorem.is_empty() {
        return None;
    }
    let mut body = String::new();
    if title {
        body.push_str("\\maketitle\n\n");
    }
    if let Some(text) = summary {
        writeln!(body, "\\begin{{abstract}}\n{text}\n\\end{{abstract}}\n").ok()?;
    }
    if !calls.is_empty() {
        body.push_str("\\section*{数式コマンドの用例}\n\n");
        for (name, n) in calls {
            let args = "xyzuvwpqr"
                .chars()
                .take(n)
                .map(|c| format!("{{{c}}}"))
                .collect::<String>();
            writeln!(body, "\\texttt{{{name}}}　$\\{name}{args}$\n").ok()?;
        }
    }
    if !theorem.is_empty() {
        body.push_str("\\section*{定理環境}\n\n");
        for (name, label) in theorem {
            writeln!(body, "\\texttt{{{name}}}　{label}\n").ok()?;
        }
    }
    if !examples.is_empty() {
        body.push_str("\\section*{本文・図のコマンド例}\n\n");
        for (name, n) in examples {
            let args = (1..=n).map(|i| format!("{{{i}}}")).collect::<String>();
            writeln!(body, "\\verb|\\{name}{args}|\n").ok()?;
        }
    }
    Some(body)
}

#[test]
fn text_commands_are_never_tested_as_formulas() {
    let sheet = definitions_sheet(
        r"\newcommand{\heading}[1]{{\bfseries #1}}
        \newcommand{\pointer}{\tikz \draw (0,0)--(1,1);}
        \newcommand{\tablevalue}[1]{\csname row@#1\endcsname}
        \newcommand{\detail}[1]{\hyperref[detail:#1]{#1}}",
    )
    .unwrap();
    for name in ["heading", "pointer", "tablevalue", "detail"] {
        assert!(sheet.contains(&format!(r"\verb|\{name}")));
    }
    assert!(!sheet.contains('$'));
}

#[test]
fn only_declarations_become_examples() {
    let p = r"\newcommand{\Gm}[1]{\Gamma_{#1}}
        \DeclareMathOperator{\Lip}{Lip}
        \newtheorem{lemma}{補題}
        \AtBeginDocument{\begin{abstract}Summary.\end{abstract}}";
    let sheet = definitions_sheet(p).unwrap();
    for part in [r"$\Gm{x}$", r"$\Lip$", "補題", "Summary."] {
        assert!(sheet.contains(part));
    }
    for suffix in [
        r"\begin{document}",
        r"\section{Part}",
        "A paragraph",
        r"\usepackage{amsmath}{Body}",
        r"\Gm{z}",
        "$x$",
    ] {
        assert!(definitions_sheet(&format!("{p}\n{suffix}")).is_none());
    }
}
