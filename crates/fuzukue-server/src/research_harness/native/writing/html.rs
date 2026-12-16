use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use fuzukue_reading::html::escape;
use regex::{Captures, Regex};

use super::paper::{kind_name, reference_text, replace_bare, split_refs, Paper};
use super::structure::Structure;
use super::{check, locale, xref, yaml_display, Harness, WritingCard};
use crate::research_harness::native::method::json_tokens;

const READER: &str = include_str!("../../../../../../skills/writing-harness/assets/native-reader.html");
const VIEWER: &str = include_str!("../../../../../../skills/writing-harness/assets/native-viewer.html");
const MATHJAX_HTML: &str = "https://cdn.jsdelivr.net/npm/mathjax@3.2.2/es5/tex-svg-full.js";
const MATHJAX_READER: &str = "https://cdn.jsdelivr.net/npm/mathjax@3.2.2/es5/tex-chtml-full.js";

// Render just the in-memory draft, with the manuscript's numbering and
// cross-references. No script, external assets, stamps or file publication.
pub(super) fn draft(card: &WritingCard, cards: &[WritingCard], structure: &Structure) -> Result<String> {
    let paper = Paper::new(cards, structure);
    let labels = cards.iter().filter(|card| card.is_fact())
        .map(|card| (card.label(), card.id.as_str())).collect::<HashMap<_, _>>();
    let mut ids = paper.number_order.clone();
    ids.sort_by_key(|id| std::cmp::Reverse(id.len()));
    let convert = |body: &str| reader_markup(&paper, &labels, &ids, body);
    if card.kind == "explanation" {
        return Ok(format!("<section class=\"prose\">{}</section>", convert(&card.body)));
    }
    let number = paper.numbers.get(card.id.as_str()).map_or("", String::as_str);
    let mut out = format!(
        "<article class=\"card\"><header><b>{} {}</b> {}</header><div class=\"stmt\">{}</div>",
        escape(kind_name(&card.kind)), number, escape(card.text("title", "")), convert(card.section("Statement"))
    );
    if !card.section("Proof").trim().is_empty() {
        write!(out, "<div class=\"proof\"><i>Proof.</i> {}</div>", convert(&paper.fact_proof(card)))?;
    }
    for heading in card.body.lines().filter_map(|line| line.strip_prefix("## ").map(str::trim_end)) {
        let body = card.section(heading);
        if !matches!(heading, "Statement" | "Proof") && !body.trim().is_empty() {
            write!(out, "<h4>{}</h4>{}", escape(heading), convert(body))?;
        }
    }
    out.push_str("</article>");
    Ok(out)
}

pub(super) fn reader(
    harness: &Harness, cards: &[WritingCard], structure: &Structure, source: &str,
) -> Result<()> {
    let paper = Paper::new(cards, structure);
    let labels = cards.iter().filter(|card| card.is_fact())
        .map(|card| (card.label(), card.id.as_str())).collect::<HashMap<_, _>>();
    let mut ids = paper.number_order.clone();
    ids.sort_by_key(|id| std::cmp::Reverse(id.len()));
    let convert = |text: &str| reader_markup(&paper, &labels, &ids, text);
    let heading = |title: &str| escape(&paper.plain_refs(title));
    let (mut body, mut nav) = (Vec::new(), String::new());
    let mut previous = None;
    let mut subsection = 0;
    for item in &structure.items {
        let card = paper.cards.get(item.id.as_str()).copied();
        let subtitle = item.heading();
        if card.is_none() && subtitle.is_none() {
            continue;
        }
        if previous != Some(item.section) {
            previous = Some(item.section);
            subsection = 0;
            let (anchor, title) = match item.section {
                Some(index) => {
                    let section = &structure.sections[index];
                    let number = if section.numbered || subtitle.is_some() {
                        format!("{}\u{3000}", index + 1)
                    } else { String::new() };
                    (format!("sec-{}", index + 1), format!("{number}{}", heading(&section.title)))
                }
                None => ("sec-A".to_owned(), "A\u{3000}{{appendix}}".to_owned()),
            };
            body.push(format!("<h2 id=\"{anchor}\">{title}</h2>"));
            write!(nav, "<a href=\"#{anchor}\">{title}</a>")?;
        }
        if let Some(subtitle) = subtitle {
            subsection += 1;
            let section = item.section.expect("subsections belong to sections") + 1;
            let title = format!("{section}.{subsection}\u{3000}{}", heading(subtitle));
            body.push(format!("<h3 id=\"sec-{section}-{subsection}\">{title}</h3>"));
            write!(nav, "<a href=\"#sec-{section}-{subsection}\">{title}</a>")?;
            continue;
        }
        let card = card.expect("present card");
        let id = &card.id;
        let number = paper.numbers.get(id.as_str()).map_or("", String::as_str);
        let name = kind_name(&card.kind);
        if item.proof_only {
            let proof = paper.author_proof(card).map_or_else(|| paper.fact_proof(card), str::to_owned);
            body.push(format!(concat!(
                "<article id=\"{id}-proof\" class=\"card k-proof\" data-card=\"{id}\"><header>",
                "<span class=\"kname\"><a href=\"#{id}\">{name} {number}</a></span>",
                "<span class=\"cid\">{id}</span></header>",
                "<details class=\"proof\" open><summary>{{proof}}</summary>{proof}</details></article>"
            ), id = id, name = name, number = number, proof = convert(&proof)));
        } else if card.kind == "explanation" {
            if card.text("role", "") != "proof" {
                body.push(format!(concat!(
                    "<section id=\"{id}\" class=\"prose\" data-card=\"{id}\">",
                    "<span class=\"cid\">{id}</span>{}</section>"
                ), convert(&card.body), id = id));
            }
        } else {
            let title = card.text("title", "");
            let title = if title.is_empty() { String::new() } else { format!("\u{ff08}{}\u{ff09}", escape(title)) };
            let mut parts = format!("<div class=\"stmt\">{}</div>", convert(card.section("Statement")));
            if card.is_proposition() && matches!(paper.proof_mode(item), "fact" | "author") {
                let author = (paper.proof_mode(item) == "author").then(|| paper.author_proof(card)).flatten();
                let proof = author.map_or_else(|| paper.fact_proof(card), str::to_owned);
                if !proof.trim().is_empty() {
                    write!(parts, "<details class=\"proof\"><summary>{{{{proof}}}}</summary>{}</details>", convert(&proof))?;
                }
            }
            body.push(format!(concat!(
                "<article id=\"{id}\" class=\"card k-{kind}\" data-card=\"{id}\">",
                "<header><span class=\"kname\">{name} {number}</span>{title}",
                "<span class=\"cid\">{id}</span></header>{parts}</article>"
            ), id = id, kind = escape(&card.kind), name = escape(name), number = number, title = title, parts = parts));
        }
    }

    let language = harness.language();
    let lang = if language == "ja" { "ja" } else { "en" };
    let mut page = READER.trim_end_matches('\n')
        .replace("%TITLE%", &escape(harness.title(Some(structure), "Draft")))
        .replace("%LANG%", &escape(language))
        .replace("%MATHJAX%", &escape(harness.setting("mathjax", MATHJAX_READER)))
        .replace("%MACROS%", &macros(harness)?)
        .replace("%NAV%", &nav)
        .replace("%BODY%", &body.join("\n"))
        .replace("%SIZE%", &reader_setting(harness, "reader_font_px", "21"))
        .replace("%WIDTH%", &reader_setting(harness, "reader_width_em", "34"))
        .replace("%COMMENTS%", "");
    page = fuzukue_reading::html::inject_comment_layer(&page, Some(lang));
    for (key, value) in locale(lang) {
        if key != "preamble" {
            if let Some(label) = value.as_str() {
                page = page.replace(&format!("{{{{{key}}}}}"), &escape(label));
            }
        }
    }
    let output = harness.path("html_out", "html").join("read.html");
    harness.publish(&output, "read", &page, source, None)
}

pub(super) fn viewer(
    harness: &Harness, cards: &[WritingCard], errors: Vec<String>, structure: Option<&Structure>, source: &str,
) -> Result<()> {
    let diagnostics = check::check(harness, cards, errors, structure)?;
    let stale = diagnostics.warnings.iter().filter_map(|warning| {
        warning.strip_prefix("STALE ")?.split_whitespace().next().map(|id| id.trim_end_matches(':'))
    }).collect::<HashSet<_>>();
    let lookup = cards.iter().map(|card| (card.id.as_str(), card)).collect::<BTreeMap<_, _>>();
    let (mut used_by, mut explained_by) = (BTreeMap::<&str, Vec<&str>>::new(), BTreeMap::<&str, Vec<&str>>::new());
    let labels = cards.iter().filter_map(|card| {
        let label = card.text("label", "");
        (!label.is_empty()).then_some((label, card.id.as_str()))
    }).collect::<HashMap<_, _>>();
    for card in cards {
        for target in card.declared("requires") {
            used_by.entry(target).or_default().push(&card.id);
        }
        if card.kind == "explanation" {
            for target in card.declared("explains") {
                explained_by.entry(target).or_default().push(&card.id);
            }
        }
    }
    for sources in used_by.values_mut().chain(explained_by.values_mut()) {
        sources.sort_unstable();
    }

    let mut toc = Vec::<(&str, Vec<&str>)>::new();
    let mut seen = HashSet::new();
    if let Some(structure) = structure {
        for item in &structure.items {
            let id = item.id.as_str();
            if item.proof_only || !lookup.contains_key(id) || !seen.insert(id) {
                continue;
            }
            let title = item.section.map_or("Appendix", |index| structure.sections[index].title.as_str());
            if toc.last().is_none_or(|(previous, _)| *previous != title) {
                toc.push((title, Vec::new()));
            }
            toc.last_mut().unwrap().1.push(id);
        }
    }
    let others = lookup.keys().copied().filter(|id| !seen.contains(id)).collect::<Vec<_>>();
    if !others.is_empty() {
        toc.push(("Not in structure", others));
    }
    let mut ids = lookup.keys().copied().collect::<Vec<_>>();
    ids.sort_by_key(|id| std::cmp::Reverse(id.len()));
    let convert = |text: &str| viewer_markup(&lookup, &labels, &ids, text);
    let chip = |target: &str| {
        let status = lookup.get(target).map_or_else(|| "x".to_owned(), |card| metadata(card, "status", &card.kind));
        format!("<a class=\"chip s-{}\" href=\"#{}\">{}</a>", escape(&status), escape(target), escape(target))
    };

    let mut articles = Vec::new();
    let mut nav = String::new();
    let mut counts = BTreeMap::new();
    for (section, ids) in &toc {
        write!(nav, "<details open><summary>{}</summary>", escape(section))?;
        for id in ids {
            let card = lookup[id];
            let status = metadata(card, "status", "explanation");
            *counts.entry(status.clone()).or_insert(0) += 1;
            let status = escape(&status);
            let kind = escape(&card.kind);
            let title = card.text("title", "");
            let mut head = format!("<span class=\"kind\">{kind}</span> <span class=\"badge s-{status}\">{status}</span>");
            if stale.contains(id) {
                head.push_str(" <span class=\"badge stale\">STALE</span>");
            }
            let mut meta = Vec::new();
            if !card.text("label", "").is_empty() {
                meta.push(format!("label <code>{}</code>", escape(&card.label())));
            }
            if super::truthy(card.get("source")) {
                meta.push(format!("source <code>{}</code>", escape(&yaml_display(card.get("source")))));
            }
            let lean = card.declared("lean").map(|name| format!("<code>{}</code>", escape(name))).collect::<Vec<_>>();
            if !lean.is_empty() {
                meta.push(format!("lean {}", lean.join(" ")));
            }
            meta.push(format!("file <code>{}</code>", escape(&harness.relative(&card.path)?)));
            if card.is_fact() {
                meta.push(format!("fingerprint <code>{}</code>", card.fingerprint()));
            }

            let mut body = String::new();
            if card.kind == "explanation" {
                write!(body, "<div class=\"sec expl\">{}</div>", convert(&card.body))?;
            } else {
                for (section, class) in [("Statement", "stmt"), ("Proof", "proof"), ("Shortcuts", "shortcuts"), ("Notes", "notes")] {
                    let text = card.section(section);
                    if !text.is_empty() {
                        write!(body, "<div class=\"sec {class}\"><h4>{section}</h4>{}</div>", convert(text))?;
                    }
                }
            }
            if let Some(questions) = card.get("questions").as_sequence().filter(|items| !items.is_empty()) {
                body.push_str("<div class=\"sec questions\"><h4>Open questions</h4><ul>");
                for question in questions {
                    write!(body, "<li>{}</li>", escape(&yaml_display(question)))?;
                }
                body.push_str("</ul></div>");
            }
            let used = card.declared("requires").collect::<Vec<_>>();
            let explained = if card.kind == "explanation" { card.declared("explains").collect::<Vec<_>>() } else { Vec::new() };
            let related = [
                ("uses", used.as_slice()),
                ("used by", used_by.get(id).map_or(&[][..], Vec::as_slice)),
                ("explained in", explained_by.get(id).map_or(&[][..], Vec::as_slice)),
                ("explains", explained.as_slice()),
            ].into_iter().filter(|(_, ids)| !ids.is_empty()).map(|(label, ids)| {
                let chips = ids.iter().map(|id| chip(id)).collect::<Vec<_>>().join(" ");
                format!("{label}: {chips}")
            }).collect::<Vec<_>>().join("<br>");
            let search = escape(&format!("{id} {title} {}", card.body).to_lowercase());
            articles.push(format!(concat!(
                "<article id=\"{id}\" class=\"card\" data-search=\"{search}\">",
                "<header><h3>{id}</h3><div class=\"title\">{title}</div><div>{head}</div></header>",
                "<div class=\"meta\">{meta}</div>{body}<div class=\"rel\">{related}</div></article>"
            ), id = id, search = search, title = escape(title), head = head, meta = meta.join(" \u{b7} "), body = body, related = related));
            write!(nav, "<a class=\"nav s-{status}\" href=\"#{id}\">{id}</a>")?;
        }
        nav.push_str("</details>");
    }

    let summary = counts.into_iter().map(|(status, count)| {
        let status = escape(&status);
        format!("<span class=\"badge s-{status}\">{status} {count}</span>")
    }).collect::<Vec<_>>().join(" ");
    let warnings = diagnostics.errors.iter().chain(&diagnostics.warnings)
        .map(|warning| format!("<li>{}</li>", escape(warning))).collect::<String>();
    let warnings = if warnings.is_empty() { warnings } else { format!("<ul class=\"warn\">{warnings}</ul>") };
    let links = links(harness.cfg.get("html_links")).join(" \u{b7} ");
    let links = if links.is_empty() { links } else { format!("<p>{links}</p>") };
    let page = VIEWER.trim_end_matches('\n')
        .replace("%TITLE%", &escape(harness.title(structure, "Cards")))
        .replace("%LANG%", &escape(harness.language()))
        .replace("%MATHJAX%", &escape(harness.setting("mathjax", MATHJAX_HTML)))
        .replace("%MACROS%", &macros(harness)?)
        .replace("%LINKS%", &links)
        .replace("%NAV%", &nav)
        .replace("%CARDS%", &articles.join("\n"))
        .replace("%SUMMARY%", &summary)
        .replace("%WARN%", &warnings);
    let path = harness.path("html_out", "html").join("index.html");
    harness.publish(&path, "html", &page, source, None)?;
    if let Some(index) = harness.cfg.get("html_index") {
        write_index(harness, &path, index)?;
    }
    Ok(())
}

fn write_index(harness: &Harness, viewer: &std::path::Path, config: &toml::Value) -> Result<()> {
    let site = viewer.parent().and_then(std::path::Path::parent).context("viewer has no site directory")?;
    let title = escape(config.get("title").and_then(toml::Value::as_str).unwrap_or("Card harness"));
    let mut directories = Vec::new();
    for entry in fs::read_dir(site)? {
        let entry = entry?;
        if entry.path().is_dir() && entry.path().join("index.html").exists() {
            directories.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    directories.sort_unstable();
    let items = directories.iter().map(|directory| {
        let name = escape(directory);
        format!("<li><a href=\"{name}/\">{name}</a></li>")
    }).collect::<String>();
    let back = links(config.get("links")).into_iter().map(|link| format!("<p>{link}</p>")).collect::<String>();
    let output = site.join("index.html");
    let language = escape(harness.language());
    fs::write(&output, format!(concat!(
        "<!doctype html><html lang=\"{language}\"><meta charset=\"utf-8\">",
        "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
        "<title>{title}</title><style>body{{font:16px/1.6 system-ui,sans-serif;max-width:700px;",
        "margin:40px auto;padding:0 16px}}</style><h1>{title}</h1><ul>{items}</ul>{back}"
    ), language = language, title = title, items = items, back = back))?;
    println!("-> {} ({} viewers)", harness.relative(&output)?, directories.len());
    Ok(())
}

fn links(config: Option<&toml::Value>) -> Vec<String> {
    config.and_then(toml::Value::as_array).into_iter().flatten().map(|link| {
        let href = escape(link.get("href").and_then(toml::Value::as_str).unwrap_or(""));
        let name = escape(link.get("text").and_then(toml::Value::as_str).unwrap_or(""));
        format!("<a href=\"{href}\">{name}</a>")
    }).collect()
}

fn metadata(card: &WritingCard, name: &str, default: &str) -> String {
    card.meta.get(name).map_or_else(|| default.to_owned(), yaml_display)
}

fn reader_setting(harness: &Harness, key: &str, default: &str) -> String {
    match harness.cfg.get(key) {
        Some(toml::Value::Integer(number)) => number.to_string(),
        Some(toml::Value::Float(number)) if number.is_finite() => number.to_string(),
        _ => default.to_owned(),
    }
}

fn macros(harness: &Harness) -> Result<String> {
    let macros = harness.cfg.get("mathjax_macros").and_then(toml::Value::as_table);
    let json = macros.map(serde_json::to_value).transpose()?.unwrap_or_else(|| serde_json::json!({}));
    Ok(json_tokens(&json, true).replace('<', "\\u003c"))
}

fn viewer_markup(
    cards: &BTreeMap<&str, &WritingCard>, labels: &HashMap<&str, &str>, ids: &[&str], text: &str,
) -> String {
    let text = text_escape(text.trim());
    let text = xref::LABEL.replace_all(&text, "");
    let text = xref::REFERENCE.replace_all(&text, |reference: &Captures<'_>| {
        let label = &reference[2];
        let id = labels.get(label).copied().or_else(|| cards.contains_key(label).then_some(label));
        id.map_or_else(|| format!("<code>{label}</code>"), |id| format!("<a href=\"#{id}\">{label}</a>"))
    });
    let text = lists(&text, false);
    let mut text = emphasis(&text).replace('~', " ");
    for id in ids {
        text = replace_bare(&text, id, "A-Za-z0-9_#\\-", "A-Za-z0-9_\\-", &format!("<a href=\"#{id}\">{id}</a>"));
    }
    paragraphs(&text)
}

fn reader_markup(paper: &Paper<'_>, labels: &HashMap<String, &str>, ids: &[&str], text: &str) -> String {
    static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\paragraph\{([^{}]*)\}").unwrap());
    static LOCATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\cite\[([^\]]*)\]\{([^}]*)\}").unwrap());
    static CITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\cite\{([^}]*)\}").unwrap());
    static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\((\d+)\) ").unwrap());
    let text = paper.tag_displays(&paper.external_steps(text), false);
    let text = text_escape(text.trim());
    let text = PARAGRAPH.replace_all(&text, "<strong class=\"para\">$1</strong>");
    let text = split_refs(&emphasis(&text));
    let text = xref::REFERENCE.replace_all(&text, |reference: &Captures<'_>| {
        let label = &reference[2];
        let id = labels.get(label).copied().unwrap_or(label);
        if let Some(number) = paper.numbers.get(id) {
            return format!("<a class=\"ref\" href=\"#{id}\">{} {number}</a>", kind_name(&paper.cards[id].kind));
        }
        if let Some(target) = paper.targets.get(label) {
            return format!("<a class=\"ref\" href=\"#{}\">{}</a>", escape(&target.anchor), escape(&reference_text(&reference[1], target.kind, &target.number)));
        }
        reference[0].to_owned()
    });
    let text = LOCATOR.replace_all(&text, "<span class=\"cite\">[$2, $1]</span>");
    let text = CITE.replace_all(&text, "<span class=\"cite\">[$1]</span>");
    let mut text = lists(&text, true).replace('~', " ");
    for id in ids {
        let name = kind_name(&paper.cards[id].kind);
        let number = &paper.numbers[id];
        text = replace_bare(&text, id, "A-Za-z0-9_#/\\-", "A-Za-z0-9_\\-", &format!("<a class=\"ref\" href=\"#{id}\">{name} {number}</a>"));
    }
    paragraphs(&STEP.replace_all(&text, "\n\n($1) "))
}

fn text_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn emphasis(text: &str) -> String {
    static EMPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\emph\{([^{}]*)\}").unwrap());
    static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\textbf\{([^{}]*)\}").unwrap());
    BOLD.replace_all(&EMPH.replace_all(text, "<em>$1</em>"), "<strong>$1</strong>").into_owned()
}

fn lists(text: &str, labels: bool) -> String {
    static ENUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\begin\{enumerate\}(\[[^\]]*\])?").unwrap());
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\begin\{itemize\}(\[[^\]]*\])?").unwrap());
    static FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(ol|ul)>\s*\\item").unwrap());
    static NEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\item\b").unwrap());
    static FIRST_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(ol|ul)>\s*\\item(?:\[([^\]]*)\])?").unwrap());
    static NEXT_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\item(?:\[([^\]]*)\])?").unwrap());
    let text = ENUM.replace_all(text, "<ol>").replace(r"\end{enumerate}", "</li></ol>");
    let text = BULLET.replace_all(&text, "<ul>").replace(r"\end{itemize}", "</li></ul>");
    if !labels {
        return NEXT.replace_all(&FIRST.replace_all(&text, "<$1><li>"), "</li><li>").into_owned();
    }
    let item = |label: Option<regex::Match<'_>>| {
        label.map_or_else(|| "<li>".to_owned(), |label| format!("<li class=\"lab\"><b>{}</b> ", label.as_str()))
    };
    let text = FIRST_LABEL.replace_all(&text, |first: &Captures<'_>| format!("<{}>{}", &first[1], item(first.get(2))));
    NEXT_LABEL.replace_all(&text, |next: &Captures<'_>| format!("</li>{}", item(next.get(1)))).into_owned()
}

fn paragraphs(text: &str) -> String {
    static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").unwrap());
    BREAK.split(text).map(str::trim).filter(|part| !part.is_empty()).map(|part| format!("<p>{part}</p>")).collect()
}
