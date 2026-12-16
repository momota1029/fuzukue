//! Course print edition. Cards and .aux files are data, never TeX programs.
//! Labels identify the complete rendered body so stale editions cannot match.
use super::{paths, read, Root};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write;

fn literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str(r"\textbackslash{}"),
            '^' => out.push_str(r"\textasciicircum{}"),
            '~' => out.push_str(r"\textasciitilde{}"),
            '{' | '}' | '$' | '#' | '_' | '%' | '&' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\n\n"),
            c if c.is_control() => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn course(
    root: &Root,
    route: &str,
    order: &[&str],
    tex: bool,
    aux: Option<&str>,
) -> Result<()> {
    let mut pages = BTreeMap::new();
    if let Some(name) = aux {
        ensure!(name.ends_with(".aux"), "expected a local .aux file");
        let file = paths::local(&root.path, &root.path, name)?;
        ensure!(
            file.is_file() && file.metadata()?.len() <= 4 * 1024 * 1024,
            "invalid .aux"
        );
        let label = regex::Regex::new(
            r"^\\newlabel\{(fz-[a-f0-9]{64})\}\{\{([0-9]+)\}\{([0-9]+)\}(?:\{\}\{section\.[0-9]+\}\{\})?\}$",
        )?;
        for line in read(&file)?
            .lines()
            .filter(|s| s.starts_with(r"\newlabel{fz-"))
        {
            let m = label.captures(line).context("malformed course label")?;
            let number = m[2].parse::<usize>()?;
            let page = m[3].parse::<usize>()?;
            ensure!(
                page > 0 && pages.insert(m[1].to_owned(), (number, page)).is_none(),
                "invalid or duplicate course label"
            );
        }
    }
    let mut source = String::from(
        r"\documentclass[a4paper,11pt]{ltjsarticle}
\usepackage[margin=24mm]{geometry}
\setlength{\emergencystretch}{3em}
\setlength{\parskip}{.35em}
\begin{document}
",
    );
    writeln!(source, r"\section*{{講義読本 \quad {route}}}")?;
    let mut rows = Vec::new();
    let mut last_page = 1;
    for (i, id) in order.iter().enumerate() {
        let card = root.card(id).context("missing print card")?;
        let mut body = String::new();
        writeln!(
            body,
            r"\noindent\texttt{{{id}}} \quad {}",
            literal(card.kind())
        )?;
        let deps = card.refs("requires");
        if !deps.is_empty() {
            writeln!(body, r"\par 前提 \quad {}", literal(&deps.join(", ")))?;
        }
        for (heading, text) in &card.sections {
            writeln!(
                body,
                r"\par\medskip\noindent\textbf{{{}}}\par",
                literal(&heading.replace(['\r', '\n'], " "))
            )?;
            writeln!(body, "{}\n", literal(text))?;
        }
        let title = literal(&card.text("title", id).replace(['\r', '\n'], " "));
        let key = format!(
            "fz-{}",
            super::super::hash(format!("{route}\n{i}\n{title}\n{body}"))
        );
        let mut page = None;
        if aux.is_some() {
            let (number, p) = pages
                .remove(&key)
                .with_context(|| format!("absent or stale label for {id}"))?;
            ensure!(
                number == i + 1 && p >= last_page,
                "course numbering mismatch for {id}"
            );
            last_page = p;
            page = Some(p);
        }
        writeln!(source, r"\section{{{title}}}\label{{{key}}}")?;
        source.push_str(&body);
        ensure!(
            source.len() <= 32 * 1024 * 1024,
            "course print edition too large"
        );
        rows.push(json!({"card":id,"kind":card.kind(),"number":i+1,"label":key,"page":page,"requires":deps,
            "sections":card.sections.iter().map(|(heading,_)| heading).collect::<Vec<_>>()}));
    }
    ensure!(pages.is_empty(), "unexpected course labels");
    if tex {
        println!("{source}\\end{{document}}");
    } else {
        println!(
            "{}",
            json!({"route":route,"cards":rows,"verified_aux":aux.is_some()})
        );
    }
    Ok(())
}
