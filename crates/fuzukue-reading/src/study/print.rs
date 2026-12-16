use super::{parse, Section};
use crate::html::escape;
use anyhow::Result;
use std::fmt::Write as _;

/// Render a validated v1 study as a private A4 handout without opening paths or URLs.
pub fn render_print(input: &str) -> Result<String> {
    let study = parse(input)?;
    let title = escape(&study.title);
    let css = include_str!("../assets/study-print.css");
    let mut html = format!(
        r#"<!doctype html>
<html lang="ja">
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}｜個人用講義資料</title>
<style>{css}</style>
<main>
<header class="cover"><p>個人用講義資料 · 非公開・配布不可</p><h1>{title}</h1></header>
"#
    );
    for section in &study.sections {
        render_section(&mut html, section);
    }
    if !study.terms.is_empty() {
        html.push_str("<section><h2>用語集</h2><dl class=\"terms\">\n");
        for term in &study.terms {
            write!(html, "<dt>{}", escape(&term.term)).unwrap();
            if !term.aliases.is_empty() {
                write!(
                    html,
                    " <span>（{}）</span>",
                    escape(&term.aliases.join("、"))
                )
                .unwrap();
            }
            writeln!(html, "</dt><dd>{}</dd>", escape(&term.definition)).unwrap();
        }
        html.push_str("</dl></section>\n");
    }
    html.push_str("</main>\n</html>\n");
    Ok(html)
}

fn render_section(html: &mut String, section: &Section) {
    let source = &section.source;
    writeln!(
        html,
        "<section class=\"lesson\">\n<header class=\"lesson-heading\"><p>{} · {}</p><h2>{}</h2></header>",
        escape(&section.chapter),
        escape(&section.id),
        escape(&section.title),
    )
    .unwrap();
    html.push_str("<dl class=\"source\">\n");
    field(html, "出典", &source.title);
    field(html, "参照箇所", &source.location);
    if let Some(page) = source.page {
        field(html, "ページ", &page.to_string());
    }
    field(html, "図表", &section.figure);
    field(html, "URL", &source.url);
    field(html, "利用条件", &source.rights);
    html.push_str("</dl>\n<div class=\"lecture\">\n");
    for paragraph in paragraphs(&section.lecture) {
        if section.id != "stage-05" || !comparison(html, paragraph) {
            lecture_paragraph(html, paragraph);
        }
    }
    html.push_str("</div>\n");
    if permits_excerpts(&source.rights) {
        excerpts(html, section);
    } else if [
        &source.original,
        &source.quote,
        &section.translation,
        &section.notes,
    ]
    .iter()
    .any(|text| !text.trim().is_empty())
    {
        html.push_str("<p class=\"notice\">原文・引用・対訳・注記は、収録許可の明示がないため印刷対象外です。</p>\n");
    }
    html.push_str("</section>\n");
}

fn field(html: &mut String, label: &str, text: &str) {
    if !text.is_empty() {
        writeln!(html, "<div><dt>{label}</dt><dd>{}</dd></div>", escape(text)).unwrap();
    }
}

pub(super) fn permits_excerpts(rights: &str) -> bool {
    const PERMITTED: &str = "原文・訳文の収録可";
    let rights = rights.trim();
    // Inhibitor v1 appends its rights basis in full-width parentheses.
    rights == PERMITTED
        || rights == "架空の教材。転載・改変可。"
        || rights
            .strip_prefix(PERMITTED)
            .and_then(|note| note.strip_prefix('（'))
            .and_then(|note| note.strip_suffix('）'))
            .is_some_and(|note| !note.trim().is_empty())
}

fn excerpts(html: &mut String, section: &Section) {
    let original = paragraphs(&section.source.original);
    let translation = paragraphs(&section.translation);
    if !original.is_empty() && original.len() == translation.len() {
        html.push_str("<h3>原文と対訳</h3>\n");
        for (index, (original, translation)) in original.iter().zip(&translation).enumerate() {
            writeln!(html, "<div class=\"pair\"><h4>段落 {}</h4>", index + 1).unwrap();
            passage(html, "原文", &[*original]);
            passage(html, "対訳", &[*translation]);
            html.push_str("</div>\n");
        }
    } else {
        passage(html, "原文", &original);
        passage(html, "対訳", &translation);
    }
    passage(html, "引用", &paragraphs(&section.source.quote));
    passage(html, "訳注・原稿注記", &paragraphs(&section.notes));
}

fn passage(html: &mut String, label: &str, paragraphs: &[&str]) {
    if paragraphs.is_empty() {
        return;
    }
    writeln!(
        html,
        "<div class=\"passage\"><div class=\"label\">{label}</div>"
    )
    .unwrap();
    for text in paragraphs {
        writeln!(html, "<p>{}</p>", escape(text)).unwrap();
    }
    html.push_str("</div>\n");
}

fn paragraphs(text: &str) -> Vec<&str> {
    let mut paragraphs = Vec::new();
    let mut rest = text;
    let mut len = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() {
            if len > 0 {
                paragraphs.push(rest[..len].trim_end_matches(['\r', '\n']));
            }
            rest = &rest[len + line.len()..];
            len = 0;
        } else {
            len += line.len();
        }
    }
    if len > 0 {
        paragraphs.push(rest[..len].trim_end_matches(['\r', '\n']));
    }
    paragraphs
}

fn lecture_paragraph(html: &mut String, text: &str) {
    html.push_str("<p>");
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            html.push('\n');
        }
        if let Some((label, value)) = line.split_once('：').filter(|(label, _)| {
            matches!(
                *label,
                "目的"
                    | "実験目的"
                    | "研究目的"
                    | "評価対象"
                    | "実験"
                    | "資料 ID"
                    | "補足"
                    | "パネル"
            )
        }) {
            write!(
                html,
                "<strong>{}：</strong>{}",
                escape(label),
                escape(value)
            )
            .unwrap();
        } else {
            html.push_str(&escape(line));
        }
    }
    html.push_str("</p>\n");
}

// Inhibitor v1 writes one experiment per paragraph. Only use the table for
// its recognized row syntax, retaining unrecognized paragraphs as text.
fn comparison(html: &mut String, text: &str) -> bool {
    let lines: Vec<_> = text.lines().collect();
    let Some(first) = lines.iter().position(|line| comparison_row(line).is_some()) else {
        return false;
    };
    let Some(rows) = lines[first..]
        .iter()
        .map(|line| comparison_row(line))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    if first > 0 {
        writeln!(html, "<h3 class=\"experiment\">{}</h3>", escape(lines[0])).unwrap();
        if first > 1 {
            lecture_paragraph(html, &lines[1..first].join("\n"));
        }
    }
    html.push_str(
        "<table class=\"comparison\"><thead><tr><th scope=\"col\">項目</th><th scope=\"col\">今回</th><th scope=\"col\">文献</th><th scope=\"col\">比較</th></tr></thead><tbody>\n",
    );
    for [label, current, reference, relation] in rows {
        writeln!(
            html,
            "<tr><th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(label),
            escape(current),
            escape(reference),
            escape(relation)
        )
        .unwrap();
    }
    html.push_str("</tbody></table>\n");
    true
}

fn comparison_row(line: &str) -> Option<[&str; 4]> {
    let (label, values) = line.split_once("：今回 ")?;
    let (current, reference) = values.split_once(" ／ 文献 ")?;
    if reference.contains(" ／ 文献 ") {
        return None;
    }
    if label == "刺激との前後関係" {
        return Some([label, current, reference, ""]);
    }
    let (reference, relation) = reference.strip_suffix('］')?.rsplit_once(" ［")?;
    matches!(relation, "共通" | "差あり" | "比較保留")
        .then_some([label, current, reference, relation])
}
