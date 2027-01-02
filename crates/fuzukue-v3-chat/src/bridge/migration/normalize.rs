//! Reduce wrappers to the structural TeX understood by yumark_canvas. The
//! substitutions below produce data or fixed syntax, never executable TeX.
use super::syntax::*;
use anyhow::{ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};

mod alignment;
mod blocks;
mod callout;
mod changes;
mod citations;
mod commands;
mod cover;
mod credits;
pub(super) use credits::author_line;
mod crossrefs;
mod definitions;
mod pipeline;
mod shared;
pub(super) use definitions::definitions_sheet;
pub(super) use shared::Common;
mod external;
pub(super) use external::Catalog;
mod ams;
mod board;
mod diagram;
mod environments;
mod finish;
mod floats;
mod formula;
mod graphics;
mod headings;
pub(super) use graphics::PdfPage;
mod frame_rules;
mod hooks;
mod hyperref;
pub(super) use hooks::{document_hooks, hook_credits};
mod jsclasses;
mod layout;
pub(super) use layout::points as length_bp;
mod lists;
mod manual;
mod minipage;
mod numbering;
pub(super) use numbering::math_link_targets;
mod paper;
mod parameters;
mod plot;
pub(super) use plot::{Coordinates, Curve};
mod qr;
mod scene;
mod slide_columns;
mod slide_spacing;
mod statements;
mod tables;
mod talk;
mod theme;
mod verbatim;

// In-memory separators inserted by the card reader between complete
// environments. They are consumed before line breaking and never printed.
pub(super) const CARD_BOUNDARY: &str = "%\u{e002}\n";

// These strings also identify unresolved and measured folios in existing maps.
pub(super) const PENDING_PAGE: &str = "外部ページ参照: ";
pub(super) const FIXED_PAGES: &str =
    "分割原稿のページ参照は親原稿を組版した結果で固定。ページが変わったら再変換";

pub(super) fn pending_pages(manifest: &serde_json::Value) -> BTreeSet<&str> {
    manifest["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|item| item.starts_with(PENDING_PAGE))
        .collect()
}

#[derive(Default)]
pub(super) struct Resources {
    pub alternatives: BTreeSet<String>,
    pub images: BTreeMap<String, String>,
    pub listings: BTreeMap<String, String>,
    pub snippets: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct Document {
    alternatives: BTreeSet<String>,
    alternatives_used: bool,
    difference: bool,
    contents_depth: u8,
    pub card_offsets: Option<Vec<usize>>,
    pub text: String,
    pub notes: BTreeSet<String>,
    pub pending: Vec<String>,
    pub(super) media_requests: BTreeSet<String>,
    // Display-only provenance. These are not project inputs or paths
    // to read, watch, execute, or include in the generated PDFs.
    attachments: BTreeSet<String>,
    external: Catalog,
    missing_inputs: bool,
    pane: Option<f64>,
    local_labels: BTreeSet<String>,
    qr: qr::Codes,
    bib_keys: BTreeMap<String, Option<String>>,
    bib_fields: BTreeSet<String>,
    bib_style: Option<&'static str>,
    macros: BTreeMap<String, (usize, String)>,
    defaults: BTreeMap<String, String>,
    named_values: BTreeMap<String, String>,
    scopes: Vec<BTreeMap<String, commands::Binding>>,
    expanding: BTreeSet<String>,
    inline_definitions: BTreeSet<String>,
    operators: BTreeMap<String, (String, String)>,
    outline: Vec<String>,
    evaluations: BTreeSet<String>,
    theorems: BTreeMap<String, String>,
    theorem_switches: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
    metadata: BTreeMap<String, String>,
    credits: credits::Credits,
    pub(super) day: Option<chrono::NaiveDate>,
    pub markers: Vec<String>,
    stacks: BTreeMap<String, String>,
    local_styles: BTreeMap<String, String>,
    stack_macro: Option<String>,
    numbering: numbering::Numbers,
    manual: manual::Items,
    reference_list: bool,
    statements: statements::Statements,
    bib_heading: Option<(String, String)>,
    table: tables::Format,
    box_styles: BTreeMap<String, String>,
    box_names: BTreeMap<String, String>,
    body_face: (u8, Option<i32>),
    extensions: environments::Definitions,
    crossrefs: crossrefs::CrossRefs,
    claims: usize,
    claim_numbers: BTreeMap<String, usize>,
    breakable_gaps: BTreeSet<usize>,
    list_boundaries: BTreeSet<usize>,
    list_defaults: lists::Defaults,
    list_depth: usize,
    table_ends: BTreeSet<usize>,
    pub highlight_used: bool,
    flatten_highlights: bool,
    switches: BTreeMap<String, bool>,
    lists: Vec<bool>,
    slide_lists: Vec<Option<SlideCounter>>,
    slide_spacing: slide_spacing::Spacing,
    pub(super) slides: bool,
    images: BTreeMap<String, String>,
    listings: BTreeMap<String, String>,
    listing_defaults: std::sync::Arc<BTreeMap<String, String>>,
    caption_package: Option<jsclasses::CaptionStyle>,
    snippets: BTreeMap<String, String>,
    pub(super) requested_inputs: BTreeSet<String>,
    pub(super) requested_listings: BTreeSet<String>,
    snippet_bytes: usize,
    listing_bytes: usize,
    pub(super) placed_images: BTreeSet<String>,
    attached: bool,
    frame_number: usize,
    balance_depth: usize,
    overlay_step: usize,
    relative_step: usize,
    frame_pictures: Option<scene::FramePictures>,
    picture_width: Option<f64>,
    picture: scene::picture::Settings,
    talkstyle: bool,
    in_source: bool,
    running_title: Option<String>,
    ams_manual: bool,
    captions: floats::Captions,
    caption_env: Option<bool>,
    preamble_end: usize,
    layout: layout::Layout,
    title: bool,
    in_titlepage: bool,
    title_abstract: Option<String>,
    centered: bool,
    chapters: bool,
    unnumbered_chapters: bool,
    steps: usize,
}

fn standalone_document(source: &str) -> Option<String> {
    let rest = source.trim_start().strip_prefix(r"\ifdefined")?;
    let (_, rest) = command(rest.trim_start())?;
    let (yes, no, after) = branch(rest, &BTreeMap::new())?;
    if !strip_comments(yes).trim().is_empty()
        || !no.contains(r"\documentclass")
        || !no.contains(r"\begin{document}")
    {
        return None;
    }
    Some(format!("{no}\n{after}"))
}

// An inline size span cannot enclose a display. TeX permits a whole
// display (and the text around it) to fit on one source line.
fn display_edges(content: &str) -> Option<(bool, bool)> {
    let mut s = content;
    let mut first = false;
    let mut last = None;
    while let Some(i) = s.find(['\\', '$', '%']) {
        s = &s[i..];
        if let Some(tail) = opaque(s) {
            s = tail;
        } else if let Some((left, _, _, tail)) = math(s) {
            if !matches!(left, "$" | r"\(" | r"\begin{math}") {
                first |= s.len() == content.len();
                last = Some(tail.is_empty());
            }
            s = tail;
        } else {
            s = command(s).map_or(&s[1..], |(_, tail)| tail);
        }
    }
    last.map(|ends| (first, ends))
}

// A length following \\ belongs to that line, not to a new paragraph.
// Keep relative units until the renderer knows the size at the break.
fn spaced_break(tail: &str, before_graphic: bool) -> Option<(String, &str)> {
    let (length, rest) = option(tail)?;
    let s = length.trim();
    let unit = ["pt", "bp", "mm", "cm", "in", "ex", "em"]
        .into_iter()
        .find(|&u| s.ends_with(u))?;
    let n: f64 = s.strip_suffix(unit)?.trim().parse().ok()?;
    if !n.is_finite() || n.abs() > 10000. {
        return None;
    }
    if before_graphic {
        // A resized TikZ picture can be narrower than its column. A
        // vertical skip alone would let it share the heading's line.
        let (new, next) = jsclasses::after_block(rest);
        if new
            || !(next.starts_with(r"\begin{tikzpicture}")
                || matches!(command(next), Some(("resizebox" | "includegraphics", _))))
        {
            return None;
        }
    } else if !jsclasses::continues_text(rest) {
        return None;
    }
    let value = theme::native::number(n);
    let code = if n == 0.0 {
        r"\newline()".into()
    } else if unit == "pt" {
        format!(r"\linebreak({value})")
    } else {
        format!(r#"\linebreak(unit="{unit}", {value})"#)
    };
    Some((code, rest))
}

// A bracketed title note can contain a measured break, but an arbitrary
// pair of brackets in its text could close the Yumark argument early.
fn inline_thanks(mut body: &str) -> bool {
    if body.contains('$') || !inline_color_body(body, true) {
        return false;
    }
    while let Some(i) = body.find(['\\', '[', ']']) {
        let Some((name, tail)) = command(&body[i..]) else {
            return false;
        };
        body = if name == "\\" && tail.trim_start().starts_with('[') {
            let Some((_, rest)) = spaced_break(tail, false) else {
                return false;
            };
            rest
        } else {
            tail
        };
    }
    true
}

fn inline_color_body(mut body: &str, breaks: bool) -> bool {
    // Look at the entire control word. In particular, \partial and
    // \parallel inside inline math do not start a new paragraph.
    if body.trim().is_empty() || body.contains("$$") || body.contains("\n\n") {
        return false;
    }
    while let Some(i) = body.find('\\') {
        let Some((cmd, tail)) = command(&body[i..]) else {
            return false;
        };
        match cmd {
            "begin" | "par" | "parbox" | "paragraph" | "parskip" | "parindent" | "[" => {
                return false;
            }
            "\\" if !breaks
                || (tail.trim_start().starts_with(['*', '['])
                    && spaced_break(tail, false).is_none())
                || !jsclasses::continues_text(tail) =>
            {
                return false;
            }
            _ => body = tail,
        }
    }
    true
}

fn after_paragraph(before: &str) -> bool {
    let previous = before.trim_end_matches([' ', '\t', '\r', '\n']);
    previous.ends_with(r"\par")
        || before[previous.len()..]
            .bytes()
            .filter(|c| *c == b'\n')
            .count()
            >= 2
}

#[test]
fn ams_display_groups_restore_one_word_space_only_before_continuing_text() {
    for (body, spaces) in [
        ("{First. \\[x\\]}\nNext.", 1),
        ("{\\small \\[x\\]}   Next.", 1),
        ("{\\begin{equation}x\\end{equation}}\n\\emph{Next}.", 1),
        ("\\[x\\]\nNext.", 0),
        ("{\\[x\\]}Next.", 0),
        ("{\\[x\\]}%\nNext.", 0),
        ("{\\[x\\]}\n\nNext.", 0),
        ("{\\[x\\]}\n\\[y\\]", 0),
        (r"{\[x\]} {\[y\]}", 0),
        (r"{\[x\]} {\small \[y\]}", 0),
        ("{\\[x\\] tail.}\nNext.", 0),
        (r"\[x\]\space{}Next.", 0),
        (r"\[x\]\space Next.", 0),
        (r"\[x\]{\space}Next.", 1),
        (r"\[x\]{\space}{\space}Next.", 2),
        (r"{\[x\]} {Next}.", 1),
        (r"{\[x\]} \textsc{Next}.", 1),
        (r"{\[x\]} \space{}Next.", 2),
        (r"A\space B", 0),
        (r"$x\ y$", 0),
    ] {
        let src = format!(r"\documentclass{{amsart}}\begin{{document}}{body}\end{{document}}");
        let doc = Document::parse(&src, false).unwrap();
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\space;").count(),
            spaces,
            "{body}"
        );
    }
}

#[test]
fn size_groups_distinguish_displays_from_inline_or_quoted_math() {
    for display in [
        r"\[a=b\]",
        "式 $$a=b$$ 以降",
        r"\begin{align*}x&=y\\y&=z\end{align*}",
    ] {
        assert!(display_edges(display).is_some(), "{display}");
    }
    for inline in [
        r"\(a=b\) と $a*b$",
        r"\begin{math}x\end{math}",
        r"\verb|\[x\]| % $$a$$",
        r"\\[1ex]a\$b",
    ] {
        assert!(display_edges(inline).is_none(), "{inline}");
    }
}

const PTEX_SIGNS: [(char, &str); 4] = [
    ('–', r"\ja_dash;"),
    ('¼', r"\ja_quarter;"),
    ('½', r"\ja_half;"),
    ('¾', r"\ja_three_quarters;"),
];

fn text_ligature(s: &str) -> Option<(char, usize)> {
    match s.as_bytes() {
        [b'-', b'-', b'-', ..] => Some(('—', 3)),
        [b'-', b'-', ..] => Some(('–', 2)),
        [b'`', b'`', ..] => Some(('“', 2)),
        [b'\'', b'\'', ..] => Some(('”', 2)),
        _ => None,
    }
}

// Treat only whole control words as locator text. Keep unknown
// commands and math delimiters for the regular citation reader.
fn citation_locator(mut s: &str, single: bool) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some(i) = s.find(['\\', '$']) {
        out.push_str(&s[..i]);
        s = &s[i..];
        if let Some((_, _, _, tail)) = math(s) {
            out.push_str(&s[..s.len() - tail.len()]);
            s = tail;
            continue;
        }
        let Some((cmd, t)) = command(s) else {
            break;
        };
        // Citation notes are already set upright. Only flatten ordinary
        // text, so a TeX group cannot create a new option delimiter.
        if matches!(cmd, "textup" | "textnormal" | "textrm") {
            if let Some((v, tail)) = group(t).filter(|(v, _)| {
                !v.contains(['\\', '$', '[', ']', '{', '}', '%', '#', '*', '/', '\x60'])
            }) {
                out.push_str(v);
                s = tail;
                continue;
            }
        }
        let c = match cmd {
            // The single-key reader can keep \S as a typed span in
            // bib_note, including when the locator also contains math.
            "S" | "textsection" if !single => '§',
            "P" => '¶',
            "textonehalf" => '½',
            "textonequarter" => '¼',
            "textthreequarters" => '¾',
            "textendash" => '–',
            "textemdash" => '—',
            _ => {
                out.push_str(&s[..s.len() - t.len()]);
                s = t;
                continue;
            }
        };
        out.push(c);
        s = t
            .strip_prefix("{}")
            .unwrap_or_else(|| t.trim_start_matches([' ', '\t']));
    }
    out.push_str(s);
    out
}

#[test]
fn citation_controls_stop_at_word_boundaries_and_leave_math_alone() {
    assert_eq!(
        citation_locator(
            r"\S{}2, \P 3, Thm.~5.1\textup{(i)}\textendash\textonehalf",
            false
        ),
        "§2, ¶3, Thm.~5.1(i)–½"
    );
    assert_eq!(
        citation_locator(r"\S{}2, \textsection 3$\frac12$ and §4", true),
        r"\S{}2, \textsection 3$\frac12$ and §4"
    );
    let unknown = r"\Section{X} $\S$ \(\P\) \textup{[x]}";
    assert_eq!(citation_locator(unknown, true), unknown);
}

struct Declaration<'a> {
    cmd: &'a str,
    name: &'a str,
    count: usize,
    default: Option<&'a str>,
    body: &'a str,
    tail: &'a str,
}
fn declaration(s: &str) -> Option<Declaration<'_>> {
    let (cmd, t) = command(s)?;
    if !matches!(
        cmd,
        "newcommand" | "providecommand" | "renewcommand" | "DeclareRobustCommand"
    ) {
        return None;
    }
    let (name, t) = arg(t.strip_prefix('*').unwrap_or(t))?;
    let name = name.strip_prefix('\\')?;
    let (n, t) = option(t).unwrap_or(("0", t));
    let count = n.parse().ok()?;
    let (default, t) = if count > 0 {
        option(t).map_or((None, t), |(v, t)| (Some(v), t))
    } else {
        (None, t)
    };
    let (body, tail) = group(t)?;
    Some(Declaration {
        cmd,
        name,
        count,
        default,
        body,
        tail,
    })
}

// A projection may replace a literal atom in a plain declaration. The
// default argument of an optional parameter is a separate source range.
pub(super) fn math_declaration(s: &str) -> Option<(&str, usize, &str)> {
    if let Some(tail) = s.strip_prefix(r"\DeclareMathOperator") {
        let (name, tail) = group(tail.strip_prefix('*').unwrap_or(tail))?;
        return Some((name.strip_prefix('\\')?, 0, group(tail)?.0));
    }
    let d = declaration(s)?;
    d.default.is_none().then_some((d.name, d.count, d.body))
}

fn skip_option(s: &str) -> &str {
    option(s).map_or(s, |(_, t)| t)
}

// An undelimited path prefix is data, not a request to expand arbitrary
// definitions. Report incompatible redeclarations as well, so that the
// previous value cannot leak into a later input.
pub(super) fn path_definition(s: &str) -> Option<(&str, Option<&str>, bool)> {
    if let Some(d) = declaration(s) {
        return Some((
            d.name,
            (d.count == 0).then_some(d.body),
            d.cmd == "providecommand",
        ));
    }
    let ("def" | "gdef", tail) = command(s)? else {
        return None;
    };
    let (name, tail) = command(tail.trim_start())?;
    Some((name, group(tail).map(|p| p.0), false))
}
fn overlay(s: &str) -> (&str, &str) {
    s.strip_prefix('<')
        .and_then(|t| t.split_once('>'))
        .unwrap_or(("", s))
}
fn accent<'s>(cmd: &str, s: &'s str) -> Option<(char, &'s str)> {
    let combining = match cmd {
        "\x60" => '\u{300}',
        "'" => '\u{301}',
        "^" => '\u{302}',
        "~" => '\u{303}',
        "=" => '\u{304}',
        "u" => '\u{306}',
        "." => '\u{307}',
        "\"" => '\u{308}',
        "r" => '\u{30a}',
        "H" => '\u{30b}',
        "v" => '\u{30c}',
        "d" => '\u{323}',
        "c" => '\u{327}',
        "k" => '\u{328}',
        "b" => '\u{331}',
        _ => return None,
    };
    let (v, tail) = arg(s)?;
    let base = match v {
        r"\i" => 'i',
        r"\j" => 'j',
        _ if v.len() == 1 && v.as_bytes()[0].is_ascii_alphabetic() => v.as_bytes()[0] as char,
        _ => return None,
    };
    Some((unicode_normalization::char::compose(base, combining)?, tail))
}

// Invert the single text symbols emitted by Yuami's LaTeX text encoder.
// Never flatten a composite argument or a symbol inside a real formula.
fn ensured_text_symbol(body: &str) -> Option<char> {
    Some(match body.trim() {
        r"\square" => '□',
        r"\blacksquare" => '■',
        r"\blacktriangleright" => '▶',
        r"\triangleright" => '▷',
        r"\bigcirc" => '○',
        r"\triangle" => '△',
        "-" => '−',
        r"^\circ" => '°',
        r"\times" => '×',
        r"\alpha" => 'α',
        r"\beta" => 'β',
        r"\gamma" => 'γ',
        r"\delta" => 'δ',
        r"\varepsilon" => 'ε',
        r"\zeta" => 'ζ',
        r"\eta" => 'η',
        r"\theta" => 'θ',
        r"\iota" => 'ι',
        r"\kappa" => 'κ',
        r"\lambda" => 'λ',
        r"\mu" => 'μ',
        r"\nu" => 'ν',
        r"\xi" => 'ξ',
        r"\pi" => 'π',
        r"\rho" => 'ρ',
        r"\sigma" => 'σ',
        r"\tau" => 'τ',
        r"\upsilon" => 'υ',
        r"\varphi" => 'φ',
        r"\chi" => 'χ',
        r"\psi" => 'ψ',
        r"\omega" => 'ω',
        r"\Gamma" => 'Γ',
        r"\Delta" => 'Δ',
        r"\Theta" => 'Θ',
        r"\Lambda" => 'Λ',
        r"\Xi" => 'Ξ',
        r"\Pi" => 'Π',
        r"\Sigma" => 'Σ',
        r"\Upsilon" => 'Υ',
        r"\Phi" => 'Φ',
        r"\Psi" => 'Ψ',
        r"\Omega" => 'Ω',
        r"\epsilon" => 'ϵ',
        r"\vartheta" => 'ϑ',
        r"\phi" => 'ϕ',
        r"\varpi" => 'ϖ',
        r"\varrho" => 'ϱ',
        r"\varsigma" => 'ς',
        r"\to" => '→',
        r"\surd" => '√',
        r"\in" => '∈',
        r"\infty" => '∞',
        r"\leq" => '≤',
        _ => return None,
    })
}

#[test]
fn upright_text_keeps_its_shape_command_in_article_prose() -> Result<()> {
    for class in [
        r"\documentclass[uplatex]{jsarticle}",
        r"\documentclass{amsart}",
    ] {
        let source = format!(
            r"{class}
\begin{{document}}
\textit{{First \textup{{(UI)}} then \textnormal{{normal}}.}}
\end{{document}}"
        );
        let doc = Document::parse(&source, false)?;
        for tag in [r"\textup[", r"\textnormal["] {
            assert_eq!(
                doc.markers.iter().filter(|s| *s == tag).count(),
                1,
                "{class}"
            );
        }
    }
    Ok(())
}

#[test]
fn article_contact_lines_stay_in_one_paragraph_with_parskip() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass[11pt]{article}
\usepackage{parskip}
\begin{document}
Name\\
\href{mailto:a@example.org}{Email}\\
\today

Next paragraph.
\end{document}",
        false,
    )?;
    assert_eq!(
        doc.markers.iter().filter(|s| *s == r"\newline()").count(),
        2
    );
    Ok(())
}

#[test]
fn beamer_prose_breaks_keep_one_paragraph_and_respect_frame_boundaries() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass{beamer}
\begin{document}
\begin{frame}{Title}
First\\
Second\newline Third

Fourth\\[2pt]Fifth
\end{frame}
\begin{frame}{Next}
Last\\
\end{frame}
\end{document}",
        false,
    )?;
    let mut text = doc.text;
    for (id, value) in doc.markers.iter().enumerate() {
        text = text.replace(&format!("\u{e000}{id}\u{e001}"), value);
    }
    assert!(
        text.contains(r"First\newline()Second\newline()Third"),
        "{text}"
    );
    assert_eq!(text.matches(r"\newline()").count(), 2, "{text}");
    Ok(())
}

#[test]
fn beamer_columns_keep_an_explicit_paragraph_before_following_prose() -> Result<()> {
    let source = r"\documentclass{beamer}
\begin{document}
\begin{frame}{Title}
\begin{columns}
\begin{column}{0.48\textwidth}Left\end{column}
\begin{column}{0.48\textwidth}Right\end{column}
\end{columns}
Outside
\end{frame}
\end{document}";
    for (suffix, count) in [
        ("\nOutside", 0),
        ("\n\nOutside", 1),
        ("\\par Outside", 1),
        ("\n\n\\textsf{Outside}", 1),
        ("\n\n\\small Outside", 1),
        ("\n\n\\medskip Outside", 0),
        ("\n\n", 0),
    ] {
        let doc = Document::parse(&source.replace("\nOutside", suffix), false)?;
        assert!(doc.markers.iter().any(|m| m.starts_with(r"\columns")));
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\new_par()").count(),
            count,
            "{suffix:?}"
        );
    }
    Ok(())
}

#[test]
fn beamer_column_heading_break_before_a_graphic_keeps_its_unit() {
    for graphic in [
        r"\begin{tikzpicture}",
        r"\resizebox{3cm}{!}{",
        r"\includegraphics{pic}",
    ] {
        let tail = format!("[2mm]\n{graphic}");
        assert_eq!(
            spaced_break(&tail, true),
            Some((r#"\linebreak(unit="mm", 2.0)"#.into(), &tail[5..]))
        );
        assert!(spaced_break(&tail, false).is_none());
    }
    assert!(spaced_break("[2mm]\n\n\\begin{tikzpicture}", true).is_none());
    assert!(spaced_break("[2mm]\\end{column}", true).is_none());
}

#[test]
fn beamer_column_skip_keeps_the_paragraph_before_it() -> Result<()> {
    let source = r"\documentclass{beamer}
\begin{document}
\begin{frame}
\begin{columns}[t]
\begin{column}{0.48\textwidth}
\centering
\textbf{Heading}

\medskip
Body
\end{column}
\begin{column}{0.48\textwidth}Right\end{column}
\end{columns}
\end{frame}
\end{document}";
    let doc = Document::parse(source, false)?;
    assert!(
        doc.markers
            .windows(2)
            .any(|pair| pair == [r"\new_par()", r"\medskip()"]),
        "{:?}",
        doc.markers
    );
    Ok(())
}

#[test]
fn ptex_beamer_keeps_explicit_dash_boundaries_on_reimport() -> Result<()> {
    let source = r"\documentclass[dvipdfmx]{beamer}
\begin{document}
\begin{frame}
本文\textemdash{}\textemdash{}続き X---Y A\textendash{}B
\end{frame}
\end{document}";
    let ptex = Document::parse(source, false)?;
    assert!(ptex.text.contains("本文――続き X—Y A–B"), "{}", ptex.text);
    let other = Document::parse(&source.replace("[dvipdfmx]", ""), false)?;
    assert!(other.text.contains("本文——続き X—Y A–B"), "{}", other.text);
    Ok(())
}

#[test]
fn exported_text_symbols_keep_their_order_and_leave_math_alone() -> Result<()> {
    let mut doc = Document::default();
    doc.render(
        r"記号\ensuremath{\bigcirc}\ensuremath{\bigcirc}\ensuremath{ \times }後",
        0,
    )?;
    assert_eq!(doc.text, "記号○○×後");
    for value in [r"\times x", r"\bigcircle", r"\square\triangle", r"\unknown"] {
        assert_eq!(ensured_text_symbol(value), None);
    }
    let mut doc = Document::default();
    doc.render(r"$a\times b$", 0)?;
    assert!(doc.text.contains(r"\times"));
    doc.render(r"\ensuremath{x\times y}", 0)?;
    assert!(doc.text.contains(r"\ensuremath{x\times y}"));
    assert!(!doc.text.contains('×'));
    Ok(())
}

#[test]
fn text_fractions_consume_control_word_delimiters_but_keep_explicit_spaces() -> Result<()> {
    let mut doc = Document::default();
    doc.render(
        "1\\textonequarter a2\\textonehalf\nb3\\textthreequarters{}c 4\\textonehalf{} d",
        0,
    )?;
    assert_eq!(doc.text, "1¼a2½b3¾c 4½ d");
    assert_eq!(
        doc.heading_letters(r"第3\textonehalf 章").as_deref(),
        Some("第3½章")
    );
    Ok(())
}

fn latin(cmd: &str) -> Option<char> {
    Some(match cmd {
        "textonehalf" => '½',
        "textonequarter" => '¼',
        "textthreequarters" => '¾',
        "ss" => 'ß',
        "ae" => 'æ',
        "AE" => 'Æ',
        "oe" => 'œ',
        "OE" => 'Œ',
        "aa" => 'å',
        "AA" => 'Å',
        "o" => 'ø',
        "O" => 'Ø',
        "l" => 'ł',
        "L" => 'Ł',
        "th" => 'þ',
        "TH" => 'Þ',
        "dh" => 'ð',
        "DH" => 'Ð',
        "i" => 'ı',
        "j" => 'ȷ',
        _ => return None,
    })
}

fn font(cmd: &str) -> Option<u8> {
    Some(match cmd {
        "tiny" => 6,
        "scriptsize" => 7,
        "footnotesize" => 8,
        "small" => 9,
        "normalsize" => 10,
        "large" => 12,
        "Large" => 14,
        "LARGE" => 17,
        "huge" => 20,
        "Huge" => 22,
        "HUGE" => 30,
        _ => return None,
    })
}

// Read complete declarations only. Implementation code such as file I/O,
// package hooks and unmatched groups must not reach the document body.
// A local package may define and immediately initialize a keyed table
// of sizes. Preserve just these literal calls alongside the declarations.
pub(super) fn style_setter(s: &str) -> Option<(&str, usize)> {
    let d = declaration(s)?;
    if d.default.is_some() || !(1..=4).contains(&d.count) {
        return None;
    }
    let rest = d
        .body
        .trim_start()
        .strip_prefix(r"\expandafter")?
        .trim_start()
        .strip_prefix(r"\def")?
        .trim_start()
        .strip_prefix(r"\csname")?;
    rest.split_once(r"\endcsname")?;
    Some((d.name, d.count))
}

pub(super) fn style_declaration(s: &str) -> Option<&str> {
    if let Some(decl) = declaration(s) {
        return Some(decl.tail);
    }
    let (cmd, t) = command(s)?;
    let unstar = t.strip_prefix('*').unwrap_or(t);
    Some(match cmd {
        "newtheoremstyle" => statements::design::fields(t)?.1,
        "newtheorem" => skip_option(group(skip_option(group(unstar)?.1))?.1),
        "setlist" => group(skip_option(unstar))?.1,
        "DeclareMathOperator" => group(arg(unstar)?.1)?.1,
        "theoremstyle" | "aliascntresetthe" | "graphicspath" | "geometry" | "setbeamersize"
        | "setbeameroption" => group(t)?.1,
        "setmainfont" | "setsansfont" | "setmonofont" | "setmathfont" => {
            skip_option(group(skip_option(t))?.1)
        }
        "setbeamercolor" | "setbeamerfont" => group(group(unstar)?.1)?.1,
        "setbeamertemplate" => {
            let rest = group(t)?.1;
            if let Some((_, tail)) = option(rest) {
                skip_option(tail)
            } else {
                group(rest)?.1
            }
        }
        "numberwithin" | "counterwithin" | "colorlet" | "setlength" | "newaliascnt" => {
            group(group(t)?.1)?.1
        }
        "definecolor" | "crefname" | "Crefname" => group(group(group(t)?.1)?.1)?.1,
        "def" | "gdef" | "long" | "newenvironment" | "renewenvironment" | "provideenvironment"
        | "newtcolorbox" | "renewtcolorbox" | "newcolumntype" | "newcounter" => {
            Document::default().register(cmd, t)?
        }
        _ => return None,
    })
}

pub(super) fn strip_comments(mut s: &str) -> String {
    let mut clean = String::new();
    while !s.is_empty() {
        if s.starts_with('%') {
            s = opaque(s).unwrap();
        } else {
            let n = command(s).map_or_else(
                || s.chars().next().unwrap().len_utf8(),
                |(_, tail)| s.len() - tail.len(),
            );
            clean.push_str(&s[..n]);
            s = &s[n..];
        }
    }
    clean
}
// A grouped size changes the ink. A declaration at paragraph level
// also determines the baseline skip. Author rows keep the tabular strut.
fn standard_skip(s: &str) -> Option<(&'static str, &str)> {
    let (value, rest) = if let Some((amount, tail)) = group(s) {
        let (name, end) = command(amount.trim())?;
        if !end.is_empty() {
            return None;
        }
        (name, tail)
    } else {
        command(s.trim_start())?
    };
    let pt = match value {
        "smallskipamount" => "3pt",
        "medskipamount" => "6pt",
        "bigskipamount" => "12pt",
        _ => return None,
    };
    Some((pt, rest))
}

// A whole subtitle may have a notes/handout variant. Only unwrap a switch
// if there is no following material to which a size could still apply.
fn subtitle_declaration<'a>(
    mut line: &'a str,
    base: u8,
    switches: &BTreeMap<String, bool>,
) -> Option<(bool, &'a str)> {
    for _ in 0..16 {
        line = line.trim();
        let inner = group(line).filter(|(_, rest)| rest.is_empty());
        let text = inner.map_or(line, |(v, _)| v.trim());
        let (cmd, rest) = command(text)?;
        if let Some(size) = font(cmd) {
            if size > 22 || rest.trim().is_empty() || inner.is_some() && base != 17 {
                return None;
            }
            // A subtitle already defaults to \large. Keep other explicit
            // declarations in the text, including their original group.
            return Some((
                inner.is_some(),
                if size == 12 { rest.trim_start() } else { line },
            ));
        }
        if inner.is_some() {
            return None;
        }
        let enabled = *switches.get(cmd.strip_prefix("if")?)?;
        let (yes, no, tail) = branch(rest, switches)?;
        if !tail.trim().is_empty() {
            return None;
        }
        line = if enabled { yes } else { no };
    }
    None
}

fn front_size(mut s: &str, base: u8, switches: &BTreeMap<String, bool>) -> (u8, u8) {
    let mut grouped = false;
    for _ in 0..16 {
        s = s.trim();
        if let Some((inside, "")) = group(s) {
            grouped = true;
            s = inside;
            continue;
        }
        let Some((name, rest)) = command(s) else {
            break;
        };
        if let Some(size) = font(name) {
            return (size, if grouped { base } else { size });
        }
        if let Some(cond) = name.strip_prefix("if").and_then(|k| switches.get(k)) {
            let Some((yes, no, _)) = branch(rest, switches) else {
                break;
            };
            s = if *cond { yes } else { no };
        } else if matches!(
            name,
            "bfseries"
                | "mdseries"
                | "sffamily"
                | "rmfamily"
                | "gtfamily"
                | "mcfamily"
                | "normalfont"
                | "protect"
        ) {
            s = rest;
        } else {
            break;
        }
    }
    (base, base)
}

fn author_separators(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((a, b)) = rest.split_once(r"\and") {
        if b.starts_with(|c: char| c.is_ascii_alphabetic()) {
            out.push_str(a);
            out.push_str(r"\and");
            rest = b;
        } else {
            out.push_str(a.trim_end());
            out.push('　');
            rest = b.trim_start();
        }
    }
    out.push_str(rest);
    out
}

// A line break in a nested note belongs to that note, so splitting an
// author row there would leave two malformed commands in the draft.
fn metadata_row(s: &str) -> (&str, Option<&str>) {
    let mut rest = s;
    let mut depth = 0usize;
    while !rest.is_empty() {
        if let Some((cmd, tail)) = command(rest) {
            if cmd == "\\" && depth == 0 {
                return (&s[..s.len() - rest.len()], Some(tail));
            }
            rest = tail;
        } else {
            let c = rest.chars().next().unwrap();
            match c {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => (),
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    (s, None)
}

fn metadata_lines(s: &str) -> String {
    let without_comments = strip_comments(s);
    let mut s = without_comments.as_str();
    let mut clean = String::new();
    while !s.is_empty() {
        if let Some((cmd, tail)) = command(s) {
            if cmd == "IEEEcompsocthanksitem" {
                clean.push_str(r"\\");
                s = tail;
                continue;
            }
            if matches!(
                cmd,
                "IEEEauthorblockN" | "IEEEauthorblockA" | "IEEEcompsocitemizethanks"
            ) {
                if let Some((v, rest)) = group(tail) {
                    clean.push_str(r"\\");
                    clean.push_str(&v.replace(r"\IEEEcompsocthanksitem", r"\\"));
                    clean.push_str(r"\\");
                    s = rest;
                    continue;
                }
            }
            if cmd != "and"
                || !s
                    .trim_start_matches(r"\and")
                    .trim_start()
                    .starts_with(r"\IEEEauthorblock")
            {
                clean.push_str(&s[..s.len() - tail.len()]);
            }
            s = tail;
        } else {
            let c = s.chars().next().unwrap();
            clean.push(c);
            s = &s[c.len_utf8()..];
        }
    }
    clean
}

impl Document {
    pub(super) fn record_manifest(&self, manifest: &mut serde_json::Value) {
        if !self.attachments.is_empty() {
            manifest["attachment_requests"] = serde_json::json!(self.attachments);
        }
        if !self.crossrefs.aliases.is_empty() {
            manifest["label_aliases"] = serde_json::json!(&self.crossrefs.aliases);
        }
        if !self.crossrefs.page_anchors.is_empty() {
            manifest["label_points"] = serde_json::json!(&self.crossrefs.page_anchors);
        }
        if manifest.get("awaiting_inputs").is_none()
            && (self
                .pending
                .iter()
                .any(|s| s.starts_with(r"\includegraphics"))
                || manifest["missing_inputs"].is_array()
                || manifest["missing_bibliographies"].is_array())
        {
            // An imported but unsupported figure is not an absent file.
            // An explicit empty set turns off the legacy map inference.
            manifest["awaiting_inputs"] = serde_json::json!([]);
        }
        self.external.record_hints(manifest, &self.pending);
        manifest["notes"] = serde_json::json!(self.notes);
        manifest["pending"] = serde_json::json!(self.pending);
        manifest["tokens"] = serde_json::json!(self.markers);
        if !self.numbering.caption_commands.is_empty() {
            manifest["math_link_commands"] = serde_json::json!(self.numbering.caption_commands);
        }
    }
    #[cfg(test)]
    pub fn parse(source: &str, flatten_highlights: bool) -> Result<Self> {
        Self::with_bib(
            source,
            flatten_highlights,
            "",
            Resources::default(),
            Catalog::default(),
            &[],
            false,
        )
    }
    pub fn with_bib(
        source: &str,
        flatten_highlights: bool,
        bib: &str,
        resources: Resources,
        external: Catalog,
        missing: &[String],
        cards: bool,
    ) -> Result<Self> {
        ensure!(
            !source.contains(['\u{e000}', '\u{e001}']),
            "Reserved TeX import character"
        );
        // A stand-alone chapter can put its entire preamble behind
        // \ifdefined\Parent\else ... \begin{document}\fi. Outside
        // the master that flag has not been defined.
        let diff = changes::read(source);
        let source = diff.as_deref().unwrap_or(source);
        let standalone = standalone_document(source);
        let source = standalone.as_deref().unwrap_or(source);
        let mut doc = Self {
            card_offsets: cards.then(Vec::new),
            images: resources.images,
            listings: resources.listings,
            snippets: resources.snippets,
            alternatives: resources.alternatives,
            external,
            missing_inputs: !missing.is_empty(),
            pending: missing
                .iter()
                .map(|name| format!("入力ファイル不足: {name}"))
                .collect(),
            flatten_highlights,
            ..Self::default()
        };
        if diff.is_some() {
            doc.difference = true;
            doc.notes.insert("latexdiff の追加と削除を保持。既定では追加は青、削除は赤。段落や数式をまたぐ変更の色と書体は原本と照合".into());
        }
        for line in bib.lines() {
            let Some((entry, key)) = line
                .trim_start()
                .strip_prefix('@')
                .and_then(|s| s.split_once(['{', '(']))
            else {
                continue;
            };
            if matches!(
                entry.trim().to_ascii_lowercase().as_str(),
                "comment" | "preamble" | "string"
            ) {
                continue;
            }
            let Some((key, _)) = key.split_once(',') else {
                continue;
            };
            let key = key.trim();
            if !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:/_-+".contains(&b))
            {
                doc.bib_keys
                    .entry(key.to_ascii_lowercase())
                    .and_modify(|v| *v = None)
                    .or_insert_with(|| Some(key.to_owned()));
            }
        }
        doc.switches.insert("false".into(), false);
        doc.switches.insert("true".into(), true);
        let mut rest = source;
        let mut preamble = "";
        let mut declaration_lines = Vec::new();
        let mut amsart = false;
        let mut begin_hooks = Vec::new();
        while !rest.is_empty() {
            if let Some(t) = opaque(rest) {
                rest = t;
                continue;
            }
            if let Some(decl) = declaration(rest) {
                if decl.name == "arraystretch" && decl.count == 0 {
                    doc.table.stretch(decl.body);
                }
                if decl.default == Some(r"\right")
                    && decl.count == 2
                    && decl.body.split_whitespace().collect::<String>()
                        == r"\relax\ifx#1\right\relax\left.\fi#2#1\rvert"
                {
                    doc.evaluations.insert(decl.name.into());
                }
                doc.statements.counter_format(&decl);
                doc.define(&decl);
                rest = decl.tail;
                continue;
            }
            if let Some((cmd, t)) = command(rest) {
                if cmd == "newlabel" {
                    if let Some(after) = doc.external.standalone(t) {
                        rest = after;
                        continue;
                    }
                }
                if let Some(after) = doc
                    .bibliography_style(cmd, t)
                    .or_else(|| doc.set_listing(cmd, t))
                    .or_else(|| doc.register(cmd, t))
                    .or_else(|| doc.table.set(cmd, t))
                    .or_else(|| doc.picture.set(cmd, t))
                    .or_else(|| doc.set_property(cmd, t))
                    .or_else(|| doc.flags(cmd, t))
                    .or_else(|| doc.crossrefs.declaration(cmd, t))
                    .or_else(|| doc.statements.within(cmd, t))
                {
                    rest = after;
                    continue;
                }
                if cmd == "let" {
                    if let Some((name, next)) = command(t.trim_start()) {
                        if let Some((target, after)) =
                            command(next.trim_start().trim_start_matches('=').trim_start())
                        {
                            doc.statements.save_control(name, target);
                            if doc.macros.contains_key(target)
                                && name.chars().all(|c| c.is_ascii_alphabetic())
                            {
                                doc.aliases.insert(name.into(), target.into());
                            }
                            rest = after;
                            continue;
                        }
                    }
                }
                if cmd == "setlist" {
                    if let Some(tail) = doc.list_defaults.declare(t) {
                        rest = tail;
                        continue;
                    }
                }
                if cmd == "newtheoremstyle" {
                    if let Some((fields, next)) = statements::design::fields(t) {
                        if !doc.statements.new_style(fields) {
                            doc.notes.insert("独自の定理書式を標準書式に置換。見出し・本文の書体と前後の空きを原本と照合".into());
                        }
                        rest = next;
                        continue;
                    }
                }
                if cmd == "theoremstyle" {
                    if let Some((style, next)) = group(t) {
                        doc.statements.style(style);
                        rest = next;
                        continue;
                    }
                }
                if cmd == "newaliascnt" {
                    if let Some((alias, next)) = group(t) {
                        if let Some((owner, after)) = group(next) {
                            doc.statements.alias(alias, owner);
                            rest = after;
                            continue;
                        }
                    }
                }
                if cmd == "aliascntresetthe" {
                    if let Some((_, after)) = group(t) {
                        rest = after;
                        continue;
                    }
                }
                if cmd == "newtheorem" {
                    if let Some((name, next)) = group(t.trim_start_matches('*')) {
                        if let Some((title, after)) = group(skip_option(next)) {
                            doc.statements.declare(
                                name,
                                title,
                                option(next).map(|p| p.0),
                                option(after).map(|p| p.0),
                                t.starts_with('*'),
                            );
                            doc.theorems.insert(name.into(), title.into());
                            rest = after;
                            continue;
                        }
                    }
                }
                if cmd == "DeclareMathOperator" {
                    if let Some(((name, _), (label, after))) =
                        group(t.trim_start_matches('*')).and_then(|p| Some((p, group(p.1)?)))
                    {
                        // A control word ends before the first digit.
                        // \DeclareMathOperator{\lip1}{Lip_1} requires the
                        // literal delimiter 1 at every use of \lip.
                        if let Some((key, digits)) = command(name).filter(|(_, suffix)| {
                            suffix.len() <= 16 && suffix.bytes().all(|c| c.is_ascii_digit())
                        }) {
                            if let Some(op) = formula::operator(label, t.starts_with('*')) {
                                doc.operators.insert(key.into(), (digits.into(), op));
                            }
                        }
                        rest = after;
                        continue;
                    }
                }
                if cmd == "begin" && group(t).is_some_and(|(kind, _)| kind == "document") {
                    rest = group(t).unwrap().1;
                    preamble = &source[..source.len() - rest.len()];
                    break;
                }
                if matches!(cmd, "documentclass" | "usepackage" | "RequirePackage") {
                    if let Some((name, tail)) = group(skip_option(t)) {
                        if cmd == "documentclass" {
                            amsart = name == "amsart";
                        }
                        // The math catalog recognizes a declaration at the
                        // start of a line. A compact preamble can put it
                        // immediately after a class or package on that line.
                        let next = tail.trim_start_matches([' ', '\t']);
                        if declaration(next).is_some() {
                            declaration_lines.push(source.len() - next.len());
                        }
                        rest = tail;
                        continue;
                    }
                }
                if amsart {
                    if cmd == "AtBeginDocument" {
                        if let Some((body, tail)) = group(t) {
                            begin_hooks.push(body);
                            rest = tail;
                            continue;
                        }
                    }
                    if matches!(cmd, "title" | "author") {
                        doc.credits.running(cmd, t);
                    }
                    if let Some(tail) = doc.credits.read(cmd, t) {
                        rest = tail;
                        continue;
                    }
                }
                if matches!(cmd, "title" | "subtitle" | "author" | "date" | "institute") {
                    if let Some((v, tail)) = group(skip_option(t)) {
                        if amsart && cmd == "author" {
                            doc.credits.author(v);
                        } else {
                            // The deck kind is determined from the body after this pass.
                            if let Some((short, _)) = option(t) {
                                doc.metadata
                                    .insert(format!("short-{cmd}"), short.trim().into());
                            }
                            doc.metadata.insert(cmd.into(), v.trim().to_string());
                        }
                        rest = tail;
                        continue;
                    }
                }
                rest = t;
            } else if let Some((_, tail)) = rest.starts_with('{').then(|| group(rest)).flatten() {
                rest = tail;
            } else {
                rest = &rest[rest.chars().next().unwrap().len_utf8()..];
            }
        }
        if preamble.is_empty() {
            doc.macros.clear();
            doc.defaults.clear();
            doc.named_values.clear();
            doc.extensions = Default::default();
            doc.crossrefs = Default::default();
            doc.switches
                .retain(|key, _| matches!(key.as_str(), "true" | "false"));
            doc.evaluations.clear();
            doc.aliases.clear();
            doc.theorems.clear();
            doc.statements = statements::Statements::default();
            doc.operators.clear();
            doc.metadata.clear();
            doc.credits = Default::default();
        } else {
            for body in begin_hooks {
                hooks::credits(body, &mut doc.credits);
            }
        }
        let body = &source[preamble.len()..];
        doc.slides = body.contains(r"\begin{frame}")
            || preamble.contains("{beamer}")
            || body.contains(r"\frame{");
        if doc.slides && body.contains(r"\tableofcontents") {
            let mut tail = body;
            while !tail.is_empty() {
                if let Some(next) = opaque(tail) {
                    tail = next;
                    continue;
                }
                if let Some((cmd, next)) = command(tail) {
                    tail = next;
                    if cmd == "section" {
                        if let Some((title, rest)) = group(skip_option(overlay(next).1)) {
                            if !title.is_empty()
                                && title.len() <= 400
                                && !title.contains(r"\tableofcontents")
                            {
                                doc.outline.push(title.to_owned());
                            }
                            tail = rest;
                        }
                    }
                } else {
                    tail = &tail[tail.chars().next().unwrap().len_utf8()..];
                }
            }
        }
        if let Some(class) = strip_comments(preamble)
            .split_once(r"\documentclass")
            .map(|p| p.1)
        {
            let opts = option(class).map_or("", |p| p.0);
            let kind = group(skip_option(class)).map_or("", |p| p.0);
            // The native classes choose different depths. A TeX contents
            // lists unlabelled divisions, too. Do not synthesize source IDs.
            doc.contents_depth = jsclasses::contents_depth(kind);
            if let Some(n) = jsclasses::setting(class, r"\setcounter", "tocdepth")
                .and_then(|s| s.trim().parse::<u8>().ok())
                .filter(|n| (1..=3).contains(n))
            {
                doc.contents_depth = n;
            }
            if kind == "IEEEtran" {
                for key in ["compsoc", "captionsoff", "peerreview", "conference"] {
                    doc.switches.insert(
                        format!("CLASSOPTION{key}"),
                        opts.split(',').any(|s| s.trim() == key),
                    );
                }
            }
            if !doc.slides
                && matches!(
                    kind,
                    "article" | "amsart" | "IEEEtran" | "revtex4" | "revtex4-1" | "revtex4-2"
                )
            {
                doc.captions =
                    floats::Captions::read(body, kind.starts_with("revtex") || kind == "IEEEtran");
            }
        }
        doc.layout = layout::Layout::parse(preamble, body, doc.slides);
        if preamble.contains("caption") {
            doc.caption_package = jsclasses::caption_package(&strip_comments(preamble));
        }
        if doc.layout.js.is_none() && doc.statements.use_builtin_styles() {
            doc.notes.insert(
                "独自の定理書式を標準書式に置換。見出し・本文の書体と前後の空きを原本と照合".into(),
            );
        }
        if doc.layout.ams.is_some() || doc.captions.live {
            doc.crossrefs.english_names();
        }
        if body.contains("cref") || body.contains("Cref") || body.contains(r"\label{") {
            doc.crossrefs.options(preamble);
            doc.crossrefs.collect(
                body,
                (doc.layout.js.is_some() || doc.captions.live).then_some(&doc.statements),
            );
        }
        if doc.difference && doc.external.frozen_references(preamble) > 0 {
            doc.notes.insert(
                "削除節の番号を latexdiff 原稿のプリアンブルにある記録から取得。旧版の固定番号"
                    .into(),
            );
        }
        if body.contains(r"\label") && !doc.external.is_empty() {
            doc.local_labels.extend(
                body.split(r"\label")
                    .skip(1)
                    .filter_map(|v| group(skip_option(v)))
                    .map(|(k, _)| k.trim().to_owned()),
            );
        }
        doc.crossrefs.add_external(&doc.external);
        doc.ams_manual = preamble.contains("{amsldoc}") || preamble.contains("{amsdtx}");
        doc.talkstyle = preamble.contains("talkstyle}");
        if bib.trim().is_empty() && body.contains(r"\bibitem") {
            doc.manual = manual::Items::read(body);
        }
        doc.chapters = doc
            .layout
            .js
            .as_ref()
            .is_some_and(|js| js.class != jsclasses::Class::Article)
            || body.contains(r"\chapter{")
            || body.contains(r"\chapter[");
        if let Some(prefix) = preamble.strip_suffix(r"\begin{document}") {
            let mut from = 0;
            for at in declaration_lines {
                doc.text.push_str(&prefix[from..at]);
                doc.text.push('\n');
                from = at;
            }
            doc.text.push_str(&prefix[from..]);
            if !prefix.is_empty() && !prefix.ends_with('\n') {
                doc.text.push('\n');
            }
            doc.text.push_str(r"\begin{document}");
            if !body.starts_with(['\n', '\r']) {
                doc.text.push('\n');
            }
        } else {
            doc.text.push_str(preamble);
        }
        if doc.layout.ams.is_some() || doc.layout.js.as_ref().is_some_and(|js| js.is_jsclass()) {
            // The math reader treats every \let as a potential user
            // definition. Hide just the two layout commands it cannot
            // interpret, keeping byte offsets, newlines and the original.
            if let Some(ranges) = brace_restorations(&doc.text) {
                for range in ranges {
                    let blank: String = doc.text[range.clone()]
                        .bytes()
                        .map(|b| match b {
                            b'\r' | b'\n' => char::from(b),
                            _ => ' ',
                        })
                        .collect();
                    doc.text.replace_range(range, &blank);
                }
            }
        }
        doc.preamble_end = doc.text.len();
        doc.box_styles = callout::styles(preamble);
        if preamble.contains("counter") && !doc.slides {
            for (name, args) in jsclasses::preamble_commands(&strip_comments(preamble)) {
                doc.document_counter(name, args);
            }
        }
        if let Some(expanded) = doc.expand_displays(body)? {
            doc.render(&expanded, 0)?;
        } else {
            doc.render(body, 0)?;
        }
        let by_statement = doc.statements.bind_counters(doc.layout.js.as_mut());
        if !by_statement
            && (doc.layout.custom_head
                || doc
                    .layout
                    .js
                    .as_ref()
                    .is_some_and(|js| js.class == jsclasses::Class::Article))
            && body.contains(r"\begin{equation}")
            && !numbering::by_section(preamble)
        {
            doc.notes
                .insert("通しの式番号を移行時の値で固定。式の追加・削除後に再確認".into());
        }
        if doc.slides {
            doc.notes
                .insert("内容の多いスライドは文字サイズと余白を調整".into());
        }
        doc.resolve_page_anchors();
        doc.text = doc.text.replace('\t', " ");
        ensure!(
            doc.text.len() <= 8 * 1024 * 1024,
            "Expanded TeX exceeds 8 MiB"
        );
        Ok(doc)
    }

    // Shorthand delimiters need expansion before the math scanner runs.
    // Only literal, zero-argument definitions qualify. Never re-expand the
    // replacement or touch a code example, diagram or comment.
    fn expand_displays(&self, mut body: &str) -> Result<Option<String>> {
        let mut tags = BTreeMap::new();
        for (name, (arity, definition)) in &self.macros {
            if *arity != 0 {
                continue;
            }
            if let Some((cmd, tail)) = command(definition.trim()) {
                if matches!(cmd, "begin" | "end")
                    && group(tail).is_some_and(|(env, rest)| {
                        rest.is_empty()
                            && matches!(
                                env.trim_end_matches('*'),
                                "equation"
                                    | "align"
                                    | "alignat"
                                    | "eqnarray"
                                    | "multline"
                                    | "gather"
                            )
                    })
                {
                    tags.insert(name.as_str(), definition.trim());
                }
            }
        }
        if tags.is_empty() {
            return Ok(None);
        }
        let mut out = String::new();
        while !body.is_empty() {
            if let Some(t) = opaque(body) {
                out.push_str(&body[..body.len() - t.len()]);
                body = t;
            } else if let Some((name, t)) = command(body) {
                out.push_str(
                    tags.get(name)
                        .copied()
                        .unwrap_or(&body[..body.len() - t.len()]),
                );
                body = t;
            } else {
                let c = body.chars().next().unwrap();
                out.push(c);
                body = &body[c.len_utf8()..];
            }
            ensure!(out.len() <= 8 * 1024 * 1024, "TeX expansion limit");
        }
        Ok(Some(out))
    }

    fn define(&mut self, decl: &Declaration<'_>) {
        let Declaration {
            cmd,
            name,
            count,
            default,
            body,
            ..
        } = *decl;
        if count > 9 || name.is_empty() || name.len() > 96 {
            return;
        }
        if cmd == "providecommand" && self.named_values.contains_key(name) {
            return;
        }
        self.record_binding(name);
        self.named_values.remove(name);
        if let Some(prior) = self.macros.get_mut(name) {
            if cmd == "providecommand" {
                return;
            }
            if cmd != "renewcommand" && (prior.0 != count || prior.1 != body) {
                // An ambiguous pair of definitions must not silently pick
                // the branch encountered last by the static scanner.
                prior.0 = 10;
                return;
            }
        }
        if let Some(value) = default {
            self.defaults.insert(name.into(), value.into());
        } else {
            self.defaults.remove(name);
        }
        // TeX discards a comment and its newline as it scans the
        // definition. Otherwise a trailing '%' can swallow the next
        // argument, including the marker for its anchor.
        self.macros
            .insert(name.into(), (count, strip_comments(body)));
    }
    // Preserve a mnemonic wrapper name without introducing arbitrary
    // identifiers from TeX into the Yulang preamble.
    fn enter_annotation(&mut self, cmd: &str, expanded: &str) -> Option<String> {
        let next = (expanded.trim_start().starts_with(r"\stackon")
            && cmd.len() <= 64
            && cmd.bytes().all(|b| b.is_ascii_alphabetic())
            && ["above", "note", "over", "label", "annot"]
                .iter()
                .any(|part| cmd.to_ascii_lowercase().contains(part))
            && !matches!(
                cmd,
                "note" | "over" | "label" | "overset" | "overline" | "overbrace" | "overlap"
            ))
        .then(|| cmd.to_string());
        std::mem::replace(&mut self.stack_macro, next)
    }
    fn mark(&mut self, value: impl Into<String>) -> String {
        let id = self.markers.len();
        self.markers.push(value.into());
        format!("\u{e000}{id}\u{e001}")
    }
    fn emit(&mut self, value: impl Into<String>) {
        let token = self.mark(value);
        self.text.push_str(&token);
    }
    // A destination in vertical mode does not start a line. A later
    // \noindent still applies, including after several label aliases.
    fn before_text(&self) -> bool {
        // \begin{document} and the preamble share the source buffer
        // with the body. They cannot put its first line in horizontal mode.
        let body = self.text.get(self.preamble_end..).unwrap_or(&self.text);
        let tail = body.rsplit("\n\n").next().unwrap_or("").trim();
        tail.split_inclusive('\u{e001}').all(|part| {
            part.trim_start()
                .strip_prefix('\u{e000}')
                .and_then(|id| id.strip_suffix('\u{e001}'))
                .and_then(|id| id.parse::<usize>().ok())
                .and_then(|id| self.markers.get(id))
                .is_some_and(|marker| marker.starts_with(r"\anchor("))
        })
    }
    // A display ignores following spaces, but a closing brace ends
    // that scan. In {\small \[x\]} Next, the resumed paragraph starts
    // with one word space. Escape it so indentation cannot consume it.
    fn after_ams_group<'s>(&mut self, body: &str, tail: &'s str) -> &'s str {
        if self.layout.ams.is_none()
            || !tail.starts_with([' ', '\t', '\n', '\r'])
            || !body.ends_with([']', '}', '$'])
            || !matches!(display_edges(body), Some((_, true)))
        {
            return tail;
        }
        let (new, next) = jsclasses::after_block(tail);
        let mut rest = next;
        let mut spaces = 1;
        if !self.macros.contains_key("space") {
            while let Some(("space", after)) = command(rest) {
                let after = jsclasses::after_control_word(after);
                rest = after.strip_prefix("{}").unwrap_or(after);
                spaces += 1;
            }
        }
        // A second display can have its own size group. A standalone
        // space between the displays would create a spurious paragraph.
        let mut first = group(rest).map_or(rest, |(inside, _)| inside.trim_start());
        while let Some((name, body)) = command(first) {
            if font(name).is_none() {
                break;
            }
            first = body.trim_start();
        }
        if new
            || !(jsclasses::continues_text(first)
                || first == r"\space"
                || matches!(
                    command(first),
                    Some(("textsc" | "textup" | "textnormal" | "LaTeX" | "TeX", _))
                ))
        {
            return tail;
        }
        self.paragraph();
        for _ in 0..spaces {
            self.emit(r"\space;");
        }
        rest
    }
    fn after_list_block(&mut self, rest: &str) {
        if (self.layout.js.is_some() || self.layout.ams.is_some())
            && jsclasses::continues_text(rest)
        {
            self.paragraph();
            self.emit(r"\noindent()");
            self.paragraph();
        }
    }
    fn after_sequence(&mut self, rest: &str) {
        // A jsclasses paragraph after a list is flush by default in
        // Yumark. Preserve the blank line or explicit \par in the input.
        if self.layout.js.is_some() && jsclasses::list_paragraph(rest) == Some(true) {
            self.display_paragraph();
        } else {
            self.after_list_block(rest);
        }
    }
    fn display_paragraph(&mut self) {
        let start = if self.slides {
            r"\new_par()"
        } else {
            r#"\new_paragraph()"#
        };
        // A blank line between displays is both the trailing and
        // leading paragraph boundary, but needs just one signal.
        if self.text.trim_end().ends_with('\u{e001}')
            && self.markers.last().is_some_and(|s| s == start)
        {
            return;
        }
        self.paragraph();
        self.emit(start);
        self.paragraph();
    }
    fn unresolved(&mut self, tex: &str) {
        self.pending.push(tex.to_owned());
        self.text
            .push_str(&format!("【要確認 {}】", self.pending.len()));
    }
    fn paragraph(&mut self) {
        if !self.text.ends_with("\n\n") {
            self.text.push_str("\n\n");
        }
    }
    fn color_block(
        &mut self,
        [r, g, b]: [u8; 3],
        contents: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.scoped_block(format!(r"\textcolor({r},{g},{b})"), contents)
    }
    fn scoped_block(
        &mut self,
        command: String,
        contents: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        // The theorem and proof readers can fold the surrounding
        // paragraphs into one line. Keep the block boundaries in the
        // markers too, so neither edge becomes part of an inline span.
        self.paragraph();
        self.emit(format!("\n\n{command}{{\n\n"));
        // Numbered equations must also start a paragraph before the
        // marker has been expanded, when the label is collected.
        self.paragraph();
        contents(self)?;
        self.paragraph();
        self.emit("\n\n}\n\n");
        self.paragraph();
        Ok(())
    }
    pub fn check_guide(&self, value: &str) -> Result<()> {
        ensure!(
            fuzukue_v3::layout::valid_reference(value),
            "Invalid layout coordinates"
        );
        if self.slides || self.layout.ams.is_some() {
            return Ok(());
        }
        let js = self
            .layout
            .js
            .as_ref()
            .context("この文書クラスでは参照 PDF による配置を利用できません")?;
        ensure!(
            !js.columns,
            "二段組の参照 PDF 調整には未対応です。--reference を外すと二段組のまま変換できます"
        );
        Ok(())
    }

    // Alignment environments form a TeX group even when a mixture of
    // prose and tables prevents conversion as a single block.
    fn render_alignment(&mut self, body: &str, depth: usize) -> Result<()> {
        let face = self.body_face;
        self.scopes.push(BTreeMap::new());
        self.render(body.trim(), depth + 1)?;
        self.restore_bindings();
        if self.body_face != face {
            self.set_body_face(face);
        }
        Ok(())
    }

    fn set_body_face(&mut self, face: (u8, Option<i32>)) {
        self.body_face = face;
        let size = if face.0 == 0 { 10 } else { face.0 };
        let gap = face.1.map_or_else(String::new, |n| {
            format!("parskip={}, ", jsclasses::decimal(n as f64 / 1000.))
        });
        let command = format!("\\body_font({gap}{size})");
        // A size immediately followed by \setlength{\parskip}{...}
        // is a single change to the next paragraph. Keep its map token.
        if let Some((i, previous)) = self.markers.iter_mut().enumerate().next_back() {
            if previous.starts_with(r"\body_font(")
                && self
                    .text
                    .trim_end()
                    .ends_with(&format!("\u{e000}{i}\u{e001}"))
            {
                *previous = command;
                return;
            }
        }
        self.paragraph();
        self.emit(command);
        self.paragraph();
    }
    fn vertical_space(&mut self, value: &str) {
        if self.slides && self.layout.measured_frame() {
            // Both an explicit vertical skip and the optional length of
            // a line break contribute to the next measured row.
            // Full-slide title and closing pages often start a line more
            // than 64bp below the heading. Bound the gap by the paper.
            if let Some(d) =
                layout::points(value).filter(|n| (-64. ..=self.layout.screen.height).contains(n))
            {
                self.paragraph();
                let unit = |suffix: &str| {
                    value
                        .trim()
                        .strip_suffix(suffix)?
                        .trim()
                        .parse::<f64>()
                        .ok()
                };
                let (name, value) = if let Some(mm) = unit("mm") {
                    ("vspace", mm)
                } else if let Some(cm) = unit("cm") {
                    ("vspace", cm * 10.)
                } else if let Some(pt) = unit("pt") {
                    ("vskip", pt)
                } else {
                    ("slide_gap", (d * 1000.).round() / 1000.)
                };
                self.emit(format!(r"\{name}({})", theme::native::number(value)));
                self.paragraph();
            }
        } else if let Some(mp) = self.layout.js.as_ref().and_then(|j| j.space(value)) {
            self.paragraph();
            self.emit(jsclasses::space_call(mp));
            self.paragraph();
        } else if let Some(pt) = layout::points(value)
            .filter(|pt| !self.slides && self.captions.live && (-72.0..=288.0).contains(pt))
        {
            self.paragraph();
            self.emit(jsclasses::space_call((pt * 1000.).round() as i32));
            self.paragraph();
        } else if self.layout.js.is_some() {
            self.notes.insert(format!("縦の空きの長さを確認: {value}"));
        }
    }

    fn subheading(&mut self) {
        self.emit(if self.layout.custom_head {
            "\\subheading{\n\n"
        } else {
            r"\large["
        });
    }
    fn page_titles(&mut self, even: Option<&str>, odd: &str) {
        if let Some(mark) = jsclasses::page_titles(even, odd) {
            self.paragraph();
            self.emit(mark);
            self.paragraph();
        } else {
            self.notes
                .insert("数式や命令を含む柱は文書クラスの既定に合わせて再設定".into());
        }
    }

    // A leading size in a frame heading belongs to its argument. Sending it
    // as a standalone frame command would change the following paragraphs.
    fn render_title(&mut self, title: &str, depth: usize) -> Result<()> {
        if self.slides
            && command(title.trim_start())
                .is_some_and(|(name, _)| font(name).is_some() || name == "fontsize")
        {
            self.render(&format!("{{{title}}}"), depth)
        } else {
            self.render(title, depth)
        }
    }
    fn frame_subtitle(&mut self, title: &str, depth: usize) -> Result<bool> {
        if title.trim().is_empty() || !self.inside_frame() {
            return Ok(false);
        }
        let Some(opening) = self
            .layout
            .theme
            .as_mut()
            .and_then(|theme| theme.subtitle(self.frame_number))
            .or_else(|| {
                self.layout
                    .screen
                    .classic
                    .then(|| r"\framesubtitle[".to_owned())
            })
        else {
            return Ok(false);
        };
        self.paragraph();
        self.emit(opening);
        self.render_title(title, depth + 1)?;
        self.emit("]");
        self.paragraph();
        Ok(true)
    }
    fn front(&mut self, field: &str, body: &str, depth: usize, short: Option<&str>) -> Result<()> {
        if body.trim().is_empty() {
            return Ok(());
        }
        self.paragraph();
        if self.slides {
            let n = if field == "title" { 18 } else { 11 };
            self.text.push_str(if n == 18 {
                r"{\LARGE "
            } else {
                r"{\normalsize "
            });
            self.render_title(body, depth + 1)?;
            self.text.push('}');
        } else if let Some(short) = short {
            let name = credits::named(field, short);
            self.emit(format!("\\{name}{{"));
            self.render(body.trim(), depth + 1)?;
            self.emit("}");
        } else if field.contains('(') || body.contains(r"\\") || body.contains(r"\vspace") {
            // A grouped, multi-line author or title may emit whole
            // paragraphs. The single-line colon form cannot contain them
            // or a command with its own keyword arguments.
            self.emit(format!("\\{field}{{\n\n"));
            self.render(body.trim(), depth + 1)?;
            self.paragraph();
            self.emit("}");
        } else {
            self.emit(format!("\\{field}: "));
            self.render(body, depth + 1)?;
        }
        self.paragraph();
        Ok(())
    }
    fn summary(&mut self, text: &str, depth: usize, inline: bool) -> Result<()> {
        let js = self.layout.js.as_ref().unwrap();
        let (heading, body) = if inline {
            ("section-star", "summary-column")
        } else {
            ("summary-title", "summary")
        };
        let name = js.abstract_name.clone();
        let book = js.class == jsclasses::Class::Book;
        self.paragraph();
        // The article owns the label, spacing and placement relative to
        // maketitle. A jsbook abstract is an untitled, indented list.
        if book
            || !name.trim().is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '.'))
        {
            if book {
                self.emit("\\abstract(name=\"\"){\n\n");
            } else if name == "Abstract" && !inline {
                self.emit("\\abstract{\n\n");
            } else {
                let column = if inline { ", column=true" } else { "" };
                self.emit(format!("\\abstract(name=\"{name}\"{column}){{\n\n"));
            }
            self.render(text.trim(), depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
            return Ok(());
        }
        if !name.trim().is_empty() {
            self.emit(format!("\\summary_block(\"{heading}\"){{\n\n"));
            self.render_title(&name, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        self.emit(format!("\\summary_block(\"{body}\"){{\n\n"));
        self.render(text.trim(), depth + 1)?;
        self.paragraph();
        self.emit("}");
        self.paragraph();
        Ok(())
    }
    fn make_title(&mut self, depth: usize) -> Result<()> {
        self.title = true;
        if self.stock_deck() && self.inside_frame() {
            return self.cover(depth);
        }
        if self.layout.ams.is_some() {
            if let Some(authors) = self.credits.authors() {
                self.metadata.insert("author".into(), authors);
            }
        }
        if self.layout.js.is_some() && !self.metadata.contains_key("date") {
            self.metadata.insert("date".into(), r"\today".into());
        }
        for (field, style) in [
            ("title", "title"),
            ("subtitle", "author"),
            ("author", "author"),
            ("institute", "affiliation"),
            ("date", "affiliation"),
        ] {
            if field == "date" && self.layout.ams.is_some() {
                continue;
            }
            if field == "author" && self.layout.ams.is_some() {
                if let Some(authors) = self.credits.separate_authors() {
                    for (short, author) in authors {
                        let name = self.credits.extract_thanks(&metadata_lines(&author));
                        self.front("author", &name, depth, short.as_deref())?;
                    }
                    continue;
                }
            }
            if let Some(value) = self.metadata.get(field).cloned() {
                let value = metadata_lines(&value);
                let value = if self.layout.ams.is_some() && matches!(field, "title" | "author") {
                    self.credits.extract_thanks(&value)
                } else {
                    value
                };
                if value.contains(r"\\")
                    && (self.captions.live
                        && (field == "title" && value.contains(r"\vspace")
                            || matches!(field, "title" | "author") && self.layout.ams.is_some())
                        || field == "author"
                            && self.layout.js.is_some()
                            && credits::authors(&value).is_none()
                            && !value.contains(r"\\["))
                {
                    // In amsart and jsclasses a declaration owns its lines.
                    // A second line can be an affiliation, not a coauthor.
                    // Cover sheets may also group a degree and bilingual title.
                    self.paragraph();
                    let name = self.credits.short(field).map(|s| credits::named(field, &s));
                    self.emit(format!("\\{}{{\n\n", name.as_deref().unwrap_or(field)));
                    let mut lines = value.as_str();
                    loop {
                        let (line, tail) = metadata_row(lines);
                        self.render(line.trim(), depth + 1)?;
                        self.paragraph();
                        let Some(tail) = tail else { break };
                        if let Some((length, rest)) = option(tail) {
                            self.vertical_space(length);
                            lines = rest;
                        } else {
                            lines = tail;
                        }
                    }
                    self.emit("}");
                    self.paragraph();
                    continue;
                }
                // The title of article.cls is one paragraph too: a size
                // declaration can apply to subsequent lines after \\.
                let js = self
                    .layout
                    .js
                    .as_ref()
                    .is_some_and(|j| !j.xe || field == "title");
                let mut base = if field == "title" { 17 } else { 12 };
                let mut lines = value.as_str();
                let mut first = true;
                loop {
                    let (line, tail) = metadata_row(lines);
                    if field == "author" && first && tail.is_none() && self.layout.js.is_some() {
                        if let Some(names) = credits::authors(line) {
                            self.paragraph();
                            self.emit("\\authors{\n\n");
                            for author in names {
                                self.front("author", author, depth, None)?;
                            }
                            self.emit("}");
                            self.paragraph();
                            break;
                        }
                    }
                    let subtitle = self.layout.js.is_some()
                        && !first
                        && field == "title"
                        && !line.trim().is_empty();
                    let mut wrap = subtitle;
                    let mut content = line.to_owned();
                    let mut subtitle_field = None;
                    if js && !line.trim().is_empty() {
                        let (size, lead) = front_size(line, base, &self.switches);
                        let lead = if field == "author" { 12 } else { lead };
                        let role = if subtitle {
                            "subtitle"
                        } else if field == "date" {
                            "date"
                        } else if first {
                            style
                        } else {
                            "author"
                        };
                        let split = field == "author" && line.contains(r"\and");
                        if split {
                            content = author_separators(line);
                        }
                        let declaration = if subtitle {
                            subtitle_declaration(line, base, &self.switches)
                        } else {
                            None
                        };
                        if let Some((grouped, text)) = declaration {
                            subtitle_field = Some(if grouped {
                                "subtitle(grouped=true)"
                            } else {
                                "subtitle"
                            });
                            content = text.to_owned();
                            wrap = false;
                        } else if subtitle && (size, lead) == (12, 12) {
                            subtitle_field = Some("subtitle");
                            content = line.trim_start().to_owned();
                            wrap = false;
                        } else if subtitle && (size, lead) == (12, 17) {
                            self.paragraph();
                            self.emit("\\subtitle{\n\n");
                        } else if subtitle
                            || size != if field == "title" { 17 } else { 12 }
                            || split
                            || lead != base
                            || !first && field != "date"
                        {
                            let extra = if split { " and" } else { "" };
                            self.paragraph();
                            self.emit(format!(
                                "\\front_line(\"{role} {size} {lead}{extra}\"){{\n\n"
                            ));
                            wrap = true;
                        }
                        base = lead;
                    } else if subtitle {
                        self.paragraph();
                        self.emit("\\subtitle{\n\n");
                    }
                    let style = if self.layout.js.is_some() && matches!(field, "date" | "institute")
                    {
                        field
                    } else if !first {
                        "author"
                    } else {
                        style
                    };
                    let field = subtitle_field.unwrap_or(style);
                    let short = if self.layout.ams.is_some() {
                        self.credits.short(field)
                    } else {
                        None
                    };
                    self.front(field, &content, depth, short.as_deref())?;
                    if wrap {
                        self.emit("}");
                        self.paragraph();
                    }
                    let Some(tail) = tail else {
                        break;
                    };
                    if let Some((length, rest)) = option(tail) {
                        let gap = self.layout.js.as_ref().and_then(|j| {
                            if field == "title" {
                                j.title_gap(length, base)
                            } else if !j.xe {
                                j.front_space(length, base)
                            } else {
                                None
                            }
                        });
                        if let Some(mp) = gap {
                            self.paragraph();
                            self.emit(jsclasses::space_call(mp));
                            self.paragraph();
                        } else {
                            self.vertical_space(length);
                        }
                        lines = rest;
                    } else {
                        lines = tail;
                    }
                    first = false;
                }
            }
        }
        if self.layout.ams.is_some() {
            self.ams_credits(depth)?;
        }
        if let Some(text) = self.title_abstract.take() {
            if self.layout.ams.is_some() {
                self.paragraph();
                self.emit("\\abstract{\n\n");
                self.render(text.trim(), depth + 1)?;
                self.paragraph();
                self.emit("}");
                self.paragraph();
            } else {
                self.summary(&text, depth, false)?;
            }
        }
        Ok(())
    }
    fn reference(&mut self, key: &str, page: bool) {
        self.reference_marker(key, page.then_some(r"\pageref"));
    }
    fn reference_marker(&mut self, key: &str, page_marker: Option<&str>) {
        let page = page_marker.is_some();
        let expanded = self.expanded_key(key);
        let key = expanded.as_deref().unwrap_or(key);
        if self.external_ref(key, false, page) {
            return;
        }
        // The importer assigns reference names after macro expansion.
        // Mark page links until the target has been resolved.
        if let Some(marker) = page_marker.filter(|m| !self.slides || *m == r"\page_number") {
            self.emit(marker);
        }
        let key = self.crossrefs.aliases.get(key).map_or(key, String::as_str);
        let command = if page && self.slides {
            "pageref"
        } else {
            "ref"
        };
        self.text.push_str(&format!("\\{command}{{{key}}}"));
    }
    // A Latin name with accent commands can stay in the heading itself.
    // Delegate every other command to render_title, including user macros.
    fn heading_letters(&self, mut s: &str) -> Option<String> {
        if !s.contains('\\') {
            return None;
        }
        let mut out = String::new();
        while let Some(pos) = s.find(['\\', '{']) {
            out.push_str(&s[..pos]);
            let rest = &s[pos..];
            let protected = rest.starts_with('{');
            let (cmd, t) = command(rest.strip_prefix('{').unwrap_or(rest))?;
            if self.macros.contains_key(cmd) {
                return None;
            }
            let (ch, tail) = if let Some(c) = latin(cmd) {
                (
                    c,
                    t.strip_prefix("{}")
                        .unwrap_or_else(|| jsclasses::after_control_word(t)),
                )
            } else {
                accent(cmd, t)?
            };
            out.push(ch);
            s = if protected {
                tail.strip_prefix('}')?
            } else {
                tail
            };
        }
        out.push_str(s);
        Some(out)
    }
    fn heading(
        &mut self,
        level: &str,
        title: &str,
        id: Option<&str>,
        depth: usize,
        new_page: bool,
    ) -> Result<()> {
        let (title, id) =
            if let Some((key, t)) = title.trim_start().strip_prefix(r"\label").and_then(group) {
                (t, id.or(Some(key)))
            } else {
                (title, id)
            };
        self.paragraph();
        if new_page {
            self.emit(
                if self.layout.js.is_some()
                    && !self.layout.custom_head
                    && self.layout.rule.is_none()
                {
                    r"\next_page{"
                } else {
                    r"\parthead{"
                },
            );
            self.paragraph();
        }
        let letters = self.heading_letters(title);
        let title = letters.as_deref().unwrap_or(title);
        // A Yumark # heading accepts plain text only. Keep inline mathematics
        // in a separate sized block instead of printing dollar signs.
        if title.contains(['$', '\\', '{', '}', '[', ']', '%', '*', '\n']) || title.contains("//") {
            let rich = self.layout.js.is_some();
            if rich {
                self.emit("\\with_title{\n\n");
                self.paragraph();
            }
            if rich || id.is_some() {
                self.text.push_str(&format!("\\{level}{{§}}"));
                if let Some(label) = id {
                    self.text.push_str(&format!("\\label{{{label}}}"));
                }
                self.paragraph();
            }
            self.emit(r"\size(13)[");
            let title = title.replace(r"\\", " ").replace('\n', " ");
            self.render_title(&title, depth + 1)?;
            self.emit("]");
            if rich {
                self.paragraph();
                self.emit("}");
            } else {
                self.notes
                    .insert("見出し内の数式・装飾を独立した段落に変換".into());
            }
        } else {
            self.text.push_str(&format!("\\{level}{{{title}}}"));
            if let Some(key) = id {
                self.text.push_str(&format!("\\label{{{key}}}"));
            }
        }
        self.paragraph();
        if new_page {
            self.emit("}");
            self.paragraph();
        }
        Ok(())
    }
    // A body declaration can expand to several paragraphs even if a
    // macro hides \par. Conversely \parallel and \partial are math atoms.
    fn breaks_phrase(&self, mut s: &str) -> bool {
        while let Some(i) = s.find(['\\', '$', '%']) {
            s = &s[i..];
            if let Some(rest) = opaque(s) {
                s = rest;
                continue;
            }
            if let Some((l, _, _, rest)) = math(s) {
                if !matches!(l, "$" | r"\(" | r"\begin{math}") {
                    return true;
                }
                s = rest;
                continue;
            }
            let Some((name, rest)) = command(s) else {
                s = &s[1..];
                continue;
            };
            if matches!(
                name,
                "par" | "begin" | "smallskip" | "medskip" | "bigskip" | "vspace" | "resizebox"
            ) || self.macros.get(name).is_some_and(|(_, body)| {
                body.match_indices('\\').any(|(n, _)| {
                    command(&body[n..]).is_some_and(|(k, _)| {
                        matches!(k, "par" | "smallskip" | "medskip" | "bigskip" | "begin")
                    })
                })
            }) {
                return true;
            }
            s = rest;
        }
        false
    }

    fn render(&mut self, mut s: &str, depth: usize) -> Result<()> {
        ensure!(depth < 48, "TeX の入れ子が深すぎます");
        let input = s;
        let outer_picture = self.picture;
        let outer_table = self.table.clone();
        let outer_listings = self.listing_defaults.clone();
        let mut frame_table = None;
        let mut groups = Vec::new();
        let inherited_scopes = self.scopes.len();
        while !s.is_empty() {
            self.steps += 1;
            ensure!(
                self.steps <= 2_000_000 && self.text.len() < 8 * 1024 * 1024,
                "TeX expansion limit"
            );
            if let Some(t) = s.strip_prefix(CARD_BOUNDARY) {
                if let Some(offsets) = &mut self.card_offsets {
                    offsets.push(self.text.len());
                    s = t;
                    continue;
                }
            }
            if s.starts_with('|') && self.ams_manual {
                if let Some((example, rest)) =
                    s[1..].split_once('|').filter(|(x, _)| !x.contains('\n'))
                {
                    self.verbatim(&format!(r"\verb|{example}|"), depth)?;
                    s = rest;
                    continue;
                }
            }
            // A bracketed author is a single byline. Keeping the brackets
            // as text would turn the inner reference into a full citation.
            if let Some((key, rest)) = s.strip_prefix(r"[\citeauthor").and_then(group) {
                if let Some(after) = rest.strip_prefix(']') {
                    if !self.macros.contains_key("citeauthor") && self.manual_author("byline", key)
                    {
                        s = after;
                        continue;
                    }
                }
            }
            if let Some(t) = opaque(s) {
                if s.starts_with('%') {
                    let end = self.text.trim_end_matches([' ', '\t']);
                    // A group can close just before a trailing comment.
                    // Recognize the final display after removing wrappers.
                    if end.ends_with(r"\end{equation}")
                        || end.ends_with(r"\]")
                        || end.ends_with("$$")
                    {
                        self.text.push('\n');
                    } else if !t.is_empty() || s.ends_with('\n') {
                        // Trimming an argument (e.g. a footnote) can leave
                        // a final comment without its newline. Passing it
                        // on would also comment out the generated closing
                        // delimiter, and possibly the following paragraph.
                        self.text.push_str(&s[..s.len() - t.len()]);
                    }
                } else {
                    let region = &s[..s.len() - t.len()];
                    if self.verbatim(region, depth)? {
                        // A nonfloating listing ends like a list. The following
                        // text keeps the margin unless a blank line intervenes.
                        if region.starts_with(r"\begin{lstlisting}") {
                            self.after_list_block(t);
                        }
                    } else if !self.qr_overlay(region, depth)? && !self.diagram(region, depth)? {
                        self.unresolved(region);
                    }
                }
                s = t;
                continue;
            }
            if let Some((l, inner, r, t)) = math(s) {
                if inner.trim().starts_with(r"\begin{tikzcd}")
                    && inner.trim().ends_with(r"\end{tikzcd}")
                    && matches!(
                        l,
                        r"\[" | "$$" | r"\begin{equation*}" | r"\begin{displaymath}"
                    )
                {
                    self.tikz_cd(inner, depth)?;
                    s = t;
                    continue;
                }
                // Keep explicit math-mode links in standard article.
                // Japanese classes use text links for CJK bearings.
                if self.layout.js.as_ref().is_some_and(|js| !js.xe)
                    && matches!(l, "$" | r"\(")
                    && command(inner.trim()).is_some_and(|(name, rest)| {
                        matches!(name, "cref" | "Cref" | "ref" | "eqref")
                            && group(rest).is_some_and(|(_, r)| r.trim().is_empty())
                    })
                {
                    self.render(inner.trim(), depth + 1)?;
                    s = t;
                    continue;
                }
                let track_paragraph = !matches!(l, "$" | r"\(" | r"\begin{math}")
                    && (self.layout.ams.is_some()
                        || self.layout.js.is_some()
                        || self.layout.flowing
                        || self.slides && self.layout.screen.classic
                        || self.slides
                            && self
                                .layout
                                .theme
                                .as_ref()
                                .is_some_and(theme::Theme::precise));
                if track_paragraph && after_paragraph(&input[..input.len() - s.len()]) {
                    self.display_paragraph();
                }
                // The draft reader assigns an anchor to a display only
                // when the environment starts its own line. Inline prose
                // before a numbered equation must not swallow its label.
                let display = !self.slides
                    && !matches!(l, "$" | r"\(" | r"\begin{math}")
                    && (l.contains("equation")
                        || l.starts_with(r"\begin{align")
                        || l.starts_with(r"\begin{gather")
                        || l.starts_with(r"\begin{multline")
                        || numbering::tag(inner).is_some());
                if display && !self.text.trim_end_matches([' ', '\t']).ends_with('\n') {
                    self.text.push('\n');
                }
                // In amsthm a terminal \qedhere is placed at the
                // right margin, outside the centered display's width.
                if let Some(expr) = inner.trim_end().strip_suffix(r"\qedhere").filter(|expr| {
                    !matches!(l, "$" | r"\(" | r"\begin{math}")
                        && (self.layout.ams.is_some()
                            || self
                                .layout
                                .js
                                .as_ref()
                                .is_some_and(|js| js.proof_name.is_some()))
                        && !expr.trim().is_empty()
                }) {
                    self.formula(l, expr.trim_end(), r)?;
                    if self.layout.ams.is_some() {
                        self.paragraph();
                        self.emit(r"\qed_here()");
                        self.paragraph();
                    } else {
                        self.js_qed_line();
                    }
                } else if !(self.slides
                    && self.layout.styled_frame()
                    && matches!(
                        l,
                        r"\[" | "$$" | r"\begin{equation*}" | r"\begin{displaymath}"
                    )
                    && self.cited_display(inner, depth)?)
                {
                    self.formula(l, inner, r)?;
                }
                // A blank after equation* survives even when the next
                // slide block is a named skip. It ends display mode's
                // resumed paragraph before the skip is inserted.
                let before_slide_skip = self.slides
                    && command(t.trim_start())
                        .is_some_and(|(s, _)| matches!(s, "smallskip" | "medskip" | "bigskip"));
                if track_paragraph
                    && (!before_slide_skip || self.stock_deck() && l == r"\begin{equation*}")
                {
                    // The exporter leaves a blank line before \end{document}.
                    // There is no following paragraph to signal on reimport.
                    let (new, rest) = jsclasses::after_block(t);
                    if new && !rest.starts_with(r"\end{document}") {
                        self.display_paragraph();
                    }
                }
                if display
                    && !t.trim_start_matches([' ', '\t']).is_empty()
                    && !t.trim_start_matches([' ', '\t']).starts_with(['\n', '%'])
                    && !self.text.ends_with('\n')
                {
                    self.text.push('\n');
                }
                s = t;
                // \ignorespaces expands a bare \space after a LaTeX
                // display. The opening brace in {\space} stops it.
                if track_paragraph
                    && self.layout.ams.is_some()
                    && l != "$$"
                    && !self.macros.contains_key("space")
                {
                    while let (false, rest) = jsclasses::after_block(s) {
                        let Some(("space", after)) = command(rest) else {
                            break;
                        };
                        s = jsclasses::after_control_word(after);
                    }
                }
                continue;
            }
            if s.starts_with('{') || (s.starts_with(r"\begingroup") && self.layout.ams.is_some()) {
                if let Some((inside, tail)) = group(s)
                    .or_else(|| environments::color_group(s, &self.text[..self.preamble_end]))
                {
                    let mut part = inside.trim();
                    if part == r"\space"
                        && !self.macros.contains_key("space")
                        && (self.layout.ams.is_some() || self.layout.js.is_some())
                    {
                        self.emit(r"\space;");
                        s = tail;
                        continue;
                    }
                    // BibTeX styles often put a declaration and a wrapped
                    // book title in the same group. End the face at the
                    // brace, before the comma and publication details.
                    if self.layout.js.is_some() || self.layout.ams.is_some() {
                        if let Some((switch @ ("em" | "it" | "itshape"), body)) = command(part) {
                            let body = body.trim();
                            if !self.macros.contains_key(switch)
                                && !body.is_empty()
                                && !body.contains("\n\n")
                                && !body.contains(r"\\")
                                && !self.breaks_phrase(body)
                            {
                                self.emit(if switch == "em" {
                                    r"\emph["
                                } else {
                                    r"\textit["
                                });
                                self.render(body, depth + 1)?;
                                self.emit("]");
                                s = tail;
                                continue;
                            }
                        }
                    }
                    // Footnotes and source lines can switch a local command
                    // before declaring a colour and size. Keep the binding
                    // local and parse the remaining declarations together.
                    if self.slides && self.layout.styled_frame() {
                        if let Some(("let", args)) = command(part) {
                            self.scopes.push(BTreeMap::new());
                            if let Some(rest) = self.reading_command("let", args, depth)? {
                                self.render(&format!("{{{rest}}}"), depth + 1)?;
                                self.restore_bindings();
                                s = tail;
                                continue;
                            }
                            self.restore_bindings();
                        }
                    }
                    let mut size = None;
                    let mut point_size = None;
                    let mut leading = None;
                    let mut color = None;
                    let mut bold = false;
                    while let Some((cmd, t)) = command(part) {
                        if let Some((points, advance, after)) = self.leading_font(cmd, t) {
                            point_size = Some(points);
                            size = Some((points.round() as u8).clamp(6, 32));
                            leading = advance;
                            part = after.trim_start();
                            continue;
                        }
                        match cmd {
                            "bf" | "bfseries" | "gtfamily"
                                if cmd == "bf" || self.layout.js.is_some() || self.slides =>
                            {
                                bold = true;
                                part = t;
                            }
                            "bfseries" | "gtfamily" | "sffamily" | "normalfont" | "itshape"
                            | "selectfont" | "raggedright" | "raggedleft" => part = t,
                            "color"
                                if self.layout.js.is_some()
                                    && group(t).is_some_and(|(_, a)| {
                                        a.trim_start().starts_with(r"\hrule")
                                    }) =>
                            {
                                break;
                            }
                            "color" => {
                                part = theme::color_argument(&self.text[..self.preamble_end], t)
                                    .map_or(t, |(ink, a)| {
                                        if self.slides
                                            || self.layout.js.is_some()
                                            || self.layout.ams.is_some()
                                        {
                                            color = ink;
                                        }
                                        a
                                    })
                            }
                            "fontsize" => {
                                if let Some((v, a)) = group(t) {
                                    point_size = v
                                        .trim()
                                        .trim_end_matches("pt")
                                        .parse::<f64>()
                                        .ok()
                                        .filter(|n| (1.0..=128.).contains(n));
                                    size = point_size.map(|n| (n.round() as u8).clamp(6, 32));
                                    part = group(a).map_or(a, |(v, a)| {
                                        leading = v
                                            .trim()
                                            .trim_end_matches("pt")
                                            .parse::<f64>()
                                            .ok()
                                            .filter(|v| (1.0..=256.).contains(v));
                                        a
                                    });
                                } else {
                                    break;
                                }
                            }
                            _ if font(cmd).is_some() => {
                                point_size = None;
                                leading = None;
                                size = if self.slides && self.layout.styled_frame() {
                                    let normal = self.layout.screen.size as u8;
                                    slide_spacing::design(normal, cmd).or_else(|| font(cmd))
                                } else {
                                    font(cmd)
                                };
                                part = t;
                            }
                            _ => break,
                        }
                        part = part.trim_start();
                    }
                    let stretch = self.local_stretch(inside, &input[..input.len() - s.len()]);
                    let end_paragraph = stretch.is_some() || part.trim_end().ends_with(r"\par");
                    let content = part.trim_end().trim_end_matches(r"\par").trim();
                    // A table can be the entire argument of a size and
                    // colour group. Do not let the group turn into an
                    // empty paragraph or leak its style into the next one.
                    if !self.slides
                        && !bold
                        && point_size.is_none()
                        && self.layout.dimensions().is_some()
                    {
                        if let Some(ink) = color {
                            let face = size.unwrap_or(self.body_face.0);
                            if let Some((mut table, _)) = tables::Table::sized(self, content, face)
                                .filter(|(_, rest)| rest.trim().is_empty())
                            {
                                table.inherit_ink(ink);
                                table.write(self, depth)?;
                                s = tail;
                                continue;
                            }
                        }
                    }
                    // A color declaration can include a section number or
                    // a proof mark. Leave the body structured, including
                    // nested displays and labels. A color change before
                    // \section also separates its skip from a preceding proof.
                    if let Some([r, g, b]) = color.filter(|_| {
                        if self.layout.ams.is_none() || bold || point_size.is_some() {
                            return false;
                        }
                        if math(content).is_some_and(|(l, _, _, rest)| {
                            !matches!(l, "$" | r"\(" | r"\begin{math}") && rest.trim().is_empty()
                        }) {
                            return true;
                        }
                        if size.is_some() {
                            return false;
                        }
                        match command(content) {
                            Some(("section", _)) => true,
                            Some(("begin", args)) => group(args).is_some_and(|(kind, body)| {
                                (kind == "proof" || self.theorems.contains_key(kind))
                                    && environments::parts(body, kind)
                                        .is_some_and(|(_, rest)| rest.trim().is_empty())
                            }),
                            _ => false,
                        }
                    }) {
                        self.scopes.push(BTreeMap::new());
                        self.paragraph();
                        if let Some(n) = size {
                            self.emit(format!("{}{{", type_size(n)));
                            self.paragraph();
                        }
                        self.color_block([r, g, b], |doc| doc.render(content, depth + 1))?;
                        if size.is_some() {
                            self.emit("}");
                            self.paragraph();
                        }
                        self.restore_bindings();
                        s = self.after_ams_group(part, tail);
                        continue;
                    }
                    // A soft wrap in a plain slide caption is interword
                    // space, even when a size and color enclose the row.
                    let joined;
                    let content = if self.slides
                        && content.contains('\n')
                        && !content.contains(['\\', '$', '%', '{', '}'])
                        && !content.lines().any(|line| line.trim().is_empty())
                    {
                        joined = content.lines().map(str::trim).collect::<Vec<_>>().join(" ");
                        &joined
                    } else {
                        content
                    };
                    let size_command = |n| {
                        let Some(pt) = point_size else {
                            return type_size(n);
                        };
                        // A scoped \fontsize affects the baseline only
                        // when the paragraph ends within that scope.
                        let pitch = leading.filter(|_| end_paragraph);
                        // A named size follows the class. Keep a literal
                        // point size exact even in an 11pt or 12pt document.
                        let pt = theme::native::number(pt);
                        if let Some(lead) = pitch {
                            let lead = theme::native::number(lead);
                            format!(r"\fontsize(leading={lead}, {pt})")
                        } else {
                            format!(r"\fontsize({pt})")
                        }
                    };
                    let js_size = size.is_some() && self.layout.js.is_some();
                    if let Some((n, lines)) = size
                        .filter(|_| {
                            self.in_titlepage
                                && js_size
                                && color.is_none()
                                && content.contains(r"\par")
                        })
                        .and_then(|n| title_lines(content).map(|lines| (n, lines)))
                    {
                        for (gap, line) in lines {
                            self.paragraph();
                            if let Some(value) = gap {
                                self.vertical_space(value);
                            }
                            if bold {
                                self.emit(r"\strong[");
                            }
                            self.emit(format!("{}[", size_command(n)));
                            self.render(line, depth + 1)?;
                            self.emit(if bold { "]]" } else { "]" });
                        }
                        self.paragraph();
                        s = tail;
                        continue;
                    }
                    let displays = if size.is_some() {
                        display_edges(content)
                    } else {
                        None
                    };
                    let multi = size.is_some() && self.breaks_phrase(content);
                    // Line endings and matrix rows inside one inline formula
                    // belong to the formula, not to the surrounding paragraph.
                    let inline_formula = size.is_some()
                        && math(content).is_some_and(|(left, _, _, rest)| {
                            matches!(left, "$" | r"\(" | r"\begin{math}") && rest.is_empty()
                        });
                    let block_size = displays.is_some()
                        || multi
                        // A named class size selects its own line spacing.
                        // A single cover line already carries its size
                        // and must not switch the surrounding body font.
                        // Keep an explicit \fontsize with its exact leading.
                        || js_size
                            && !self.in_titlepage
                            && point_size.is_none()
                            && (end_paragraph
                                || command(content).is_some_and(|(name, _)| name == "noindent"))
                        || size.is_some()
                            && !self.slides
                            && !inline_formula
                            && (content.contains(['\n', '\r']) || content.contains(r"\\"));
                    if self.talkstyle
                        && !block_size
                        && self.frame_number == 1
                        && self
                            .layout
                            .theme
                            .as_ref()
                            .is_some_and(|t| t.plain.contains(&1))
                        && !content.is_empty()
                        && !content.contains(['\n', '\r'])
                        && !content.contains(r"\\")
                        && !content.contains(r"\begin")
                    {
                        if let (Some(n), Some(lead), Some(gap)) =
                            (size, leading, self.layout.cover_space.take())
                        {
                            const PT: f64 = 72. / 72.27;
                            let points = point_size.unwrap_or(f64::from(n));
                            let baseline = gap
                                + self
                                    .layout
                                    .cover_baseline
                                    .map_or(2. * 72. / 25.4 + points * PT * 0.962216 * 0.88, |v| {
                                        v + lead * PT
                                    });
                            if (points..=240.).contains(&baseline) {
                                let pt = theme::native::number(points);
                                self.layout.cover_baseline = Some(baseline);
                                self.layout.slide_gap = None;
                                let weight = if bold { "bold = true, " } else { "" };
                                let lead = theme::native::number(lead);
                                let y = theme::native::number(baseline);
                                self.paragraph();
                                self.emit(format!(
                                    r"\cover_line(size = {pt}, lead = {lead}, {weight}{y}){{"
                                ));
                                self.paragraph();
                                if let Some([r, g, b]) = color {
                                    self.emit(format!("\\textcolor({r},{g},{b})["));
                                }
                                self.emit(format!("{}[", size_command(n)));
                                self.render(content, depth + 1)?;
                                self.emit("]");
                                if color.is_some() {
                                    self.emit("]");
                                }
                                self.paragraph();
                                self.emit("}");
                                self.paragraph();
                                s = tail;
                                continue;
                            }
                        }
                    }
                    let custom_title = self.layout.custom_head
                        && self.centered
                        && !self.title
                        && !content.is_empty()
                        && displays.is_none()
                        && size.is_some_and(|n| n >= 14);
                    // A size and face declaration covers every line in the
                    // group. Emit one editable phrase per explicit line.
                    if let Some(n) = size.filter(|_| {
                        (js_size || self.slides && self.layout.styled_frame())
                            && !multi
                            && !custom_title
                            && !content.contains(r"\begin")
                            && !content.replace(r"\\", "").contains(r"\[")
                            && !content.contains(r"\par")
                            && metadata_row(content).1.is_some()
                    }) {
                        let mut lines = content;
                        loop {
                            let (line, more) = metadata_row(lines);
                            if !line.trim().is_empty() {
                                if bold {
                                    self.emit(r"\strong[");
                                }
                                if let Some([r, g, b]) = color {
                                    self.emit(format!("\\textcolor({r},{g},{b})["));
                                }
                                self.emit(format!("{}[", size_command(n)));
                                self.render(line.trim(), depth + 1)?;
                                if color.is_some() {
                                    self.emit("]");
                                }
                                self.emit(if bold { "]]" } else { "]" });
                            }
                            let Some(rest) = more else {
                                break;
                            };
                            self.paragraph();
                            if let Some((value, rest)) = option(rest.trim_start_matches('*')) {
                                self.vertical_space(value);
                                lines = rest;
                            } else {
                                lines = rest;
                            }
                        }
                        if part.ends_with(r"\par") {
                            self.paragraph();
                        }
                        s = tail;
                        continue;
                    }
                    self.scopes.push(BTreeMap::new());
                    let inline_size = size.filter(|_| {
                        !block_size
                            && !custom_title
                            && !content.is_empty()
                            && (inline_formula
                                || !content.contains('\n')
                                    && !content.contains(r"\\")
                                    && !content.contains(r"\[")
                                    && !content.contains(r"\begin"))
                    });
                    // The skip is a block. Both the font size and any face
                    // declarations must start and end inside that block.
                    let strong_lines = (bold && self.slides && block_size)
                        .then(|| title_lines(content))
                        .flatten();
                    let gap = if inline_size.is_some() || strong_lines.is_some() {
                        self.layout
                            .slide_gap
                            .take()
                            .filter(|_| self.frame_number == 1)
                    } else {
                        None
                    };
                    if let Some(gap) = gap {
                        self.layout.cover = true;
                        self.paragraph();
                        self.emit(format!("\\title_gap({gap}){{\n\n"));
                    }
                    let decorated = bold
                        && !block_size
                        && !custom_title
                        && !content.is_empty()
                        && !content.contains(['\n', '\r'])
                        && !content.contains(r"\begin")
                        && !content.contains(r"\\")
                        && !content.contains(r"\[")
                        && !content.contains(r"\par");
                    if decorated {
                        self.emit(r"\strong[");
                    }
                    let accent = color.filter(|_| !custom_title).filter(|_| {
                        !block_size
                            // A soft source wrap inside a Japanese paragraph
                            // still belongs to the same colour group. Let the
                            // normal scanner decide which spaces to retain.
                            && (!content.contains(['\n', '\r'])
                                || self.layout.js.is_some()
                                    && !content.lines().any(|line| line.trim().is_empty())
                                    && inline_color_body(content, false)
                                    && !self.breaks_phrase(content))
                            && !content.contains(r"\begin")
                            && !content.contains(r"\\")
                            && self.layout.slide_gap.is_none()
                    });
                    if let Some([r, g, b]) = accent {
                        self.emit(format!("\\textcolor({r},{g},{b})["));
                    }
                    // A space before the closing brace belongs to the
                    // current font. Give it to the ordinary scanner so
                    // a control word can still consume its delimiter.
                    let spaced;
                    // The Beamer writer can split one colored phrase at
                    // an inline formula. Both spaces around it belong to
                    // the text runs, after the RGB argument has closed.
                    let colored_run = inside
                        .strip_prefix(r"\color[RGB]")
                        .and_then(group)
                        .map(|(_, text)| text)
                        .filter(|text| {
                            self.stock_deck()
                                && accent.is_some()
                                && !text.contains(['\n', '\r'])
                                && text.trim() == content
                        });
                    let inline = if let Some(run) = colored_run {
                        run
                    } else if !self.slides
                        && !end_paragraph
                        && (inline_size.is_some() || decorated || accent.is_some())
                        && inside.ends_with([' ', '\t', '\n', '\r'])
                        && !content.is_empty()
                    {
                        spaced = format!("{content} ");
                        spaced.as_str()
                    } else {
                        content
                    };
                    if let Some((extra, body)) = stretch {
                        let setting = format!(r"\emergency_stretch({extra})");
                        self.scoped_block(setting, |doc| doc.render(body, depth + 1))?;
                    } else if custom_title {
                        // Only a recognized cover layout supplies a title here.
                        // A display in a title line leaves an empty command before $$.
                        self.title = true;
                        self.paragraph();
                        self.emit(r"\headline: ");
                        self.render(content, depth + 1)?;
                        self.paragraph();
                    } else if let Some(n) = size.filter(|_| {
                        // A display that fills its size group has no body
                        // leading to restore. Keep the class size scoped to it.
                        block_size
                            && (!js_size
                                || point_size.is_some()
                                || self.layout.js.as_ref().is_some_and(|js| js.xe)
                                    && matches!(displays, Some((true, true))))
                    }) {
                        self.paragraph();
                        self.emit(format!("{}{{", size_command(n)));
                        self.paragraph();
                        if let Some(lines) = strong_lines {
                            for (space, line) in lines {
                                if let Some(value) = space {
                                    self.vertical_space(value);
                                }
                                self.emit(r"\strong[");
                                self.render(line, depth + 1)?;
                                self.emit("]");
                                self.paragraph();
                            }
                        } else {
                            self.render(content, depth + 1)?;
                        }
                        self.paragraph();
                        self.emit("}");
                        self.paragraph();
                    } else if let Some(n) = inline_size {
                        self.emit(format!("{}[", size_command(n)));
                        self.render(inline, depth + 1)?;
                        self.emit("]");
                    } else if let Some(n) = size.filter(|_| block_size) {
                        let previous = self.body_face;
                        self.set_body_face((n, previous.1));
                        // A size group hides the surrounding paragraph boundaries
                        // from the recursive scanner. Restore both display skips.
                        let js = self.layout.js.is_some();
                        if js
                            && matches!(displays, Some((true, _)))
                            && after_paragraph(&input[..input.len() - s.len()])
                        {
                            self.display_paragraph();
                        }
                        self.render(content, depth + 1)?;
                        // TeX selects the baseline skip when the paragraph
                        // ends. If a group closes before \par, its final
                        // lines use the restored leading and the local font.
                        let ends_display = matches!(displays, Some((_, true)));
                        if !ends_display
                            && !part.ends_with(r"\par")
                            && !inside.trim_end_matches([' ', '\t', '\r']).ends_with("\n\n")
                        {
                            let outer = if previous.0 == 0 { 10 } else { previous.0 };
                            self.paragraph();
                            self.emit(format!(r#"\end_size({outer})"#));
                        }
                        self.set_body_face(previous);
                        if js
                            && ends_display
                            && (part.ends_with(r"\par") || jsclasses::new_paragraph(tail))
                        {
                            self.display_paragraph();
                        }
                    } else {
                        self.render(inline, depth + 1)?;
                    }
                    self.restore_bindings();
                    if accent.is_some() {
                        self.emit("]");
                    }
                    if decorated {
                        self.emit("]");
                    }
                    if gap.is_some() {
                        self.emit("\n\n}");
                        self.paragraph();
                    }
                    // The group closes before the display. The ordinary
                    // look-behind there sees '}', not the consumed \par.
                    if end_paragraph
                        && self.layout.ams.is_some()
                        && math(tail.trim_start()).is_some_and(|(left, _, _, _)| {
                            !matches!(left, "$" | r"\(" | r"\begin{math}")
                        })
                    {
                        self.display_paragraph();
                    } else if end_paragraph
                        && (self.slides || self.centered || point_size.is_some())
                    {
                        self.paragraph();
                    }
                    s = self.after_ams_group(part, tail);
                    continue;
                }
            }
            let Some((cmd, t)) = command(s) else {
                let c = s.chars().next().unwrap();
                // TeX tokenizes an interword run as a single space.
                // In particular, a second literal space after a full
                // stop must not be added to the sentence-space glue.
                // Keep line boundaries for paragraphs and CJK joining.
                // Math, verbatim and explicit spaces have their own paths.
                if matches!(c, ' ' | '\t') {
                    let rest = s.trim_start_matches([' ', '\t']);
                    if !rest.starts_with(['\r', '\n'])
                        && !input[..input.len() - s.len()].ends_with('\n')
                    {
                        self.text.push(' ');
                    }
                    s = rest;
                    continue;
                }
                if c == '~' {
                    // TeX's unbreakable interword space is text, including
                    // in citation locators and initials in a bibliography.
                    self.text.push('\u{a0}');
                    s = &s[1..];
                    continue;
                }
                if s.starts_with("https://")
                    || s.starts_with("http://")
                    || s.starts_with("www.")
                    || s.starts_with("mailto:")
                {
                    let end = s
                        .find(|c: char| c.is_whitespace() || "\\{}$".contains(c))
                        .unwrap_or(s.len());
                    let url = &s[..end];
                    if url.contains("--")
                        || url.contains("``")
                        || url.contains("''")
                        || self.layout.ptex() && PTEX_SIGNS.iter().any(|&(ch, _)| url.contains(ch))
                    {
                        self.plain_or_literal(url);
                        s = &s[end..];
                        continue;
                    }
                }
                // A literal sign uses the Japanese font metric in upTeX.
                // Latin -- and \textonehalf etc. keep their own path.
                if !c.is_ascii() && self.layout.ptex() {
                    if let Some(&(_, sign)) = PTEX_SIGNS.iter().find(|&&(ch, _)| c == ch) {
                        self.emit(sign);
                        s = &s[c.len_utf8()..];
                        continue;
                    }
                }
                if let Some((mark, skip)) = text_ligature(s) {
                    self.text.push(mark);
                    s = &s[skip..];
                    continue;
                }
                // TeX consumes indentation at the start of each input line.
                // Keep the line boundaries for the paragraph parser.
                // Verbatim regions have already been read.
                // Consume a CRLF pair together before CR is appended to
                // the text and masks the preceding Japanese character.
                if (c == '\n' || s.starts_with("\r\n"))
                    && (self.layout.js.is_some() || self.layout.ams_ptex || self.layout.slides_ptex)
                {
                    if let Some(rest) = jsclasses::Japanese::joined_line(
                        self.layout.js.as_ref(),
                        &input[..input.len() - s.len()],
                        &self.text,
                        s,
                        &self.macros,
                    ) {
                        s = rest;
                        continue;
                    }
                }
                if self.slides && c == '\n' {
                    s = s[1..].trim_start_matches([' ', '\t']);
                    // xeCJK's default false CJKspace swallows a soft
                    // endline between two CJK characters. Empty lines
                    // and explicit spacing commands remain meaningful.
                    if !(self.text.ends_with(jsclasses::japanese)
                        && self.layout.theme.as_ref().is_some_and(|t| t.join_cjk)
                        && theme::starts_japanese(s))
                    {
                        self.text.push('\n');
                    }
                    continue;
                }
                let trailing_marker = |text: &str| {
                    text.strip_suffix('\u{e001}')
                        .and_then(|s| s.rsplit_once('\u{e000}'))
                        .and_then(|(_, s)| s.parse::<usize>().ok())
                        .and_then(|id| self.markers.get(id))
                };
                // TeX has no Markdown list prefix. Keep an ordinary dot
                // or hyphen from turning the entire following text run
                // (including our generated markers) into a literal block.
                let at_line_start = |text: &str| {
                    let left = text.trim_end_matches([' ', '\t']);
                    // A visible sign already occupies this line.
                    // Its number and period cannot introduce a list.
                    let sign = trailing_marker(left).is_some_and(|s| {
                        s == r"\section_sign;" || PTEX_SIGNS.iter().any(|(_, name)| s == name)
                    });
                    left.is_empty() || left.ends_with(['\n', '\u{e001}']) && !sign
                };
                let prefix = match c {
                    '.' if s.starts_with(". ")
                        && self.text.ends_with(|v: char| v.is_ascii_digit()) =>
                    {
                        at_line_start(self.text.trim_end_matches(|v: char| v.is_ascii_digit()))
                    }
                    '-' if s.starts_with("- ") => at_line_start(&self.text),
                    _ => false,
                };
                // A single slash is text. Preserve it through the TeX pass
                // without constructing a comment in the Yumark source.
                if c == '/' && !s.starts_with("//") && !s.starts_with("/*") {
                    self.emit("/");
                } else if c == '('
                    && (!self.text.ends_with('\u{e001}')
                        // An open inline argument already separates the
                        // parenthesis from the preceding command name.
                        || trailing_marker(&self.text).is_some_and(|s| s.ends_with('[')))
                {
                    self.emit("(");
                } else if prefix || matches!(c, '(' | '/' | '[' | ']' | '*' | '#' | '\x60') {
                    self.emit(format!(r#"\chars("{c}")"#));
                } else {
                    self.text.push(c);
                }
                s = &s[c.len_utf8()..];
                continue;
            };
            if let Some(decl) = declaration(s) {
                if decl.name == "arraystretch" && decl.count == 0 && self.table.stretch(decl.body) {
                    s = decl.tail;
                    continue;
                }
                if self.chapters
                    && self.layout.js.is_some()
                    && decl.name == "thesection"
                    && decl.count == 0
                {
                    if let Some(prefix) = decl
                        .body
                        .trim()
                        .strip_suffix(r".\arabic{section}")
                        .filter(|v| {
                            !v.is_empty()
                                && v.len() <= 12
                                && v.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                    {
                        self.paragraph();
                        self.emit(format!(r#"\interlude("{prefix}")"#));
                        self.paragraph();
                    }
                }
                self.define(&decl);
                self.inline_definitions.insert(decl.name.into());
                // A declaration on its own input line must not turn the
                // two surrounding soft wraps into a blank paragraph.
                s = if self.text.ends_with('\n')
                    && !self.text.ends_with("\n\n")
                    && decl
                        .tail
                        .trim_start_matches([' ', '\t', '\r'])
                        .starts_with('\n')
                {
                    jsclasses::after_control_word(decl.tail)
                } else {
                    decl.tail
                };
                continue;
            }
            if let Some(after) = self.set_listing(cmd, t) {
                s = after;
                continue;
            }
            if cmd == "lstinputlisting" {
                let (options, rest) = option(t).unwrap_or(("", t));
                if let Some((path, after)) = group(rest) {
                    let name = self.resource_path(path);
                    self.input_listing(name.as_deref().unwrap_or(path.trim()), options, depth)?;
                    self.after_list_block(after);
                    s = after;
                    continue;
                }
            }
            if let Some((first, second, rest)) = self.language_pair(cmd, t) {
                self.alternatives_used = true;
                self.emit(r"\alternate_text[");
                self.render_title(first, depth + 1)?;
                self.emit("][");
                self.render_title(second, depth + 1)?;
                self.emit("]");
                s = rest;
                continue;
            }
            if let Some(after) = self.set_property(cmd, t) {
                s = after;
                continue;
            }
            if self.layout.js.is_none()
                && matches!(
                    cmd,
                    "def"
                        | "gdef"
                        | "expandafter"
                        | "newenvironment"
                        | "newtcolorbox"
                        | "renewtcolorbox"
                        | "provideenvironment"
                        | "renewenvironment"
                        | "newcolumntype"
                )
            {
                if let Some(after) = self.register(cmd, t) {
                    s = after;
                    continue;
                }
            }
            if let Some(after) = self.reading_command(cmd, t, depth)? {
                s = after;
                continue;
            }
            if !self.macros.contains_key(cmd) {
                if let Some((after, note)) = parameters::line_setting(cmd, t) {
                    self.notes.insert(note.into());
                    s = after;
                    continue;
                }
                if self.layout.dimensions().is_some() || self.slides {
                    if let Some((table, after)) = font(cmd)
                        .filter(|_| !self.slides && self.layout.js.is_none())
                        .and_then(|size| tables::Table::sized(self, t, size))
                    {
                        table.write(self, depth)?;
                        s = after;
                        continue;
                    }
                    if let Some(after) = self.table.set(cmd, t) {
                        s = after;
                        continue;
                    }
                    if cmd == "resizebox" {
                        if let Some((table, after)) = tables::Table::resized(self, t) {
                            table.write(self, depth)?;
                            s = after;
                            continue;
                        }
                    }
                }
            }
            // Even when the box contains an unsupported table, consume
            // the size arguments and keep the complete body together.
            if cmd == "resizebox" {
                if self.slides {
                    if let Some((drawing, size, after)) = diagram::panel(t) {
                        self.paragraph();
                        self.emit(format!("\\fit({size}){{"));
                        self.paragraph();
                        self.emit(drawing);
                        self.paragraph();
                        self.emit("}");
                        self.paragraph();
                        s = after;
                        continue;
                    }
                }
                if let Some((content, after)) = group(t.strip_prefix('*').unwrap_or(t))
                    .and_then(|(_, s)| group(s))
                    .and_then(|(_, s)| group(s))
                {
                    self.notes
                        .insert("拡大縮小枠の幅は組版に合わせて再計算".into());
                    // A trailing TeX comment belongs inside the picture
                    // wrapper. Do not let it join an unresolved block to
                    // the next vertical skip in the outer frame.
                    let panel = self.slides && content.contains(r"\begin{tikzpicture}");
                    if panel {
                        self.paragraph();
                    }
                    self.render(content, depth + 1)?;
                    if panel {
                        self.paragraph();
                    }
                    s = after;
                    continue;
                }
            }
            if self.theorems.contains_key(cmd) && !self.macros.contains_key(cmd) {
                if let Some((body, after)) = group(t) {
                    self.render(&format!(r"\begin{{{cmd}}}{body}\end{{{cmd}}}"), depth + 1)?;
                    s = after;
                    continue;
                }
            }
            if let Some(after) = self
                .external_list(cmd, t, false)
                .or_else(|| self.bibliography_style(cmd, t))
                .or_else(|| self.clever(cmd, t))
                .or_else(|| self.picture.set(cmd, t))
            {
                s = after;
                continue;
            }
            if let Some(after) = self.hyperlink(cmd, t, depth)? {
                s = after;
                continue;
            }
            if let Some(after) = self.document_counter(cmd, t) {
                s = after;
                continue;
            }
            if self.layout.js.is_some() {
                if let Some(after) = self
                    .counter(cmd, t)
                    .or_else(|| self.hrule(cmd, t))
                    .or_else(|| self.register(cmd, t))
                {
                    s = after;
                    continue;
                }
                if cmd == "ifdefined" {
                    if let Some((name, t)) = command(t.trim_start()) {
                        let active = self.macros.contains_key(name)
                            || name
                                .strip_prefix("if")
                                .is_some_and(|k| self.switches.contains_key(k));
                        let (yes, no, tail) =
                            branch(t, &self.switches).context("Missing matching \\fi")?;
                        self.render(if active { yes } else { no }, depth + 1)?;
                        s = tail;
                        continue;
                    }
                }
            }
            if cmd == "newif" {
                if let Some((name, tail)) = command(t.trim_start()) {
                    if let Some(flag) = name.strip_prefix("if").filter(|f| !f.is_empty()) {
                        self.switches.insert(flag.into(), false);
                        s = tail;
                        continue;
                    }
                }
            }
            if let Some(value) = cmd
                .strip_prefix("if")
                .and_then(|key| self.switches.get(key))
                .copied()
            {
                let (yes, no, tail) = branch(t, &self.switches).context("Missing matching \\fi")?;
                self.render_choice(
                    jsclasses::after_control_word(if value { yes } else { no }),
                    depth + 1,
                )?;
                s = tail;
                continue;
            }
            if let Some(flag) = cmd
                .strip_suffix("true")
                .or_else(|| cmd.strip_suffix("false"))
                .and_then(|key| self.switches.get_mut(key))
            {
                *flag = cmd.ends_with("true");
                s = t;
                continue;
            }
            let following_heading = if !self.slides
                && is_page_break(cmd)
                // AMS has a page control and numbered inline headings.
                // Combining these into a lecture title loses the section
                // counter when the title contains a formula or reference.
                && (self.layout.ams.is_none() || self.layout.custom_head)
                && !self.layout.js.as_ref().is_some_and(|j| j.columns)
            {
                command(t.trim_start()).filter(|(name, tail)| {
                    *name == "phantomsection"
                        && tail
                            .trim_start()
                            .strip_prefix(r"\label")
                            .and_then(group)
                            .is_some_and(|(_, rest)| rest.trim_start().starts_with(r"\pdfbookmark"))
                        || matches!(
                            *name,
                            "chapter" | "section" | "subsection" | "subsubsection"
                        ) && group(skip_option(tail.trim_start_matches('*'))).is_some()
                })
            } else {
                None
            };
            let (cmd, t) = following_heading.unwrap_or((cmd, t));
            let bookmark = match cmd {
                "phantomsection" if !self.slides => {
                    layout::leading_bookmark(t, true, self.layout.js.is_some())
                }
                "pdfbookmark" if self.layout.js.is_some() && !self.slides => {
                    layout::leading_bookmark(t, false, true)
                }
                _ => None,
            };
            let (cmd, t) = bookmark.as_ref().map_or((cmd, t), |b| (b.command, b.args));
            let mut next = t;
            if cmd == "phantomsection"
                && self
                    .layout
                    .js
                    .as_ref()
                    .is_some_and(|js| js.class == jsclasses::Class::Book)
            {
                if let Some((entry, tail)) = crossrefs::contents_entry(t) {
                    self.paragraph();
                    self.emit(entry);
                    self.paragraph();
                    s = tail;
                    continue;
                }
            }
            if cmd == "tikz" && self.slides {
                if let Some((markup, tail)) = talk::badge(t, &self.text[..self.preamble_end]) {
                    self.emit(markup);
                    s = tail;
                    continue;
                }
            }
            if let Some(theme) = &mut self.layout.theme {
                theme.observe(self.frame_number, cmd, t);
            }
            if self.stock_deck() && cmd == "section" && !self.inside_frame() {
                if let Some(rest) = self.section_label(t) {
                    if self.layout.sections {
                        self.paragraph();
                        self.start_frame();
                        self.text.push_str(r"\begin{frame}{}");
                        self.paragraph();
                        self.emit(r"\sectionpage()");
                        self.paragraph();
                        self.text.push_str(r"\end{frame}");
                        self.paragraph();
                    }
                    s = rest;
                    continue;
                }
            }
            // The section owns the heading. The exported frame only
            // selects the size and inserts the current section's text.
            if self.stock_deck()
                && cmd == "centering"
                && self.layout.frame_sections.contains_key(&self.frame_number)
            {
                if let Some(rest) = t
                    .trim_start()
                    .strip_prefix(r"\Large\insertsectionhead")
                    .filter(|r| r.trim_start().starts_with(r"\end{frame}"))
                {
                    self.paragraph();
                    self.emit(r"\sectionpage()");
                    self.paragraph();
                    s = rest;
                    continue;
                }
            }
            // The editable bibliography already outputs the text-label
            // template. Consume it only next to the matching list.
            if self.stock_deck() && cmd == "setbeamertemplate" && self.manual.active() {
                if let Some(rest) = t
                    .strip_prefix("{bibliography item}[text]")
                    .filter(|r| r.trim_start().starts_with(r"\begin{thebibliography}"))
                {
                    s = rest;
                    continue;
                }
            }
            if self.layout.ams.is_some() && !self.title {
                if matches!(cmd, "title" | "author") {
                    self.credits.running(cmd, t);
                }
                if let Some(tail) = self.credits.read(cmd, t) {
                    s = tail;
                    continue;
                }
                if cmd == "author" {
                    if let Some((v, tail)) = group(skip_option(t)) {
                        self.credits.author(v);
                        s = tail;
                        continue;
                    }
                }
            }
            if let Some((call, tail)) = citations::read(cmd, t) {
                self.citation(call, depth)?;
                s = tail;
                continue;
            }
            if matches!(cmd, "normalsize" | "small" | "footnotesize") {
                if let Some((size, lead, body, rest)) =
                    self.layout.js.as_ref().and_then(|js| js.spread(cmd, t))
                {
                    self.point_block(size, lead, body, depth)?;
                    s = rest;
                    continue;
                }
            }
            match cmd {
                "topsep" | "addvspace" | "vspace" if !self.slides && standard_skip(t).is_some() => {
                    let (amount, rest) = standard_skip(t).unwrap();
                    self.vertical_space(amount);
                    next = rest;
                }
                "vspace"
                    if (self.layout.js.is_some() || self.captions.live)
                        && group(t.trim_start_matches('*')).is_some() =>
                {
                    let (v, tail) = group(t.trim_start_matches('*')).unwrap();
                    self.vertical_space(v);
                    next = tail;
                }
                "thispagestyle"
                    if (self.layout.js.is_some() || self.captions.live)
                        && group(t).is_some_and(|(style, _)| {
                            matches!(style, "plain" | "empty" | "fancy")
                        }) =>
                {
                    let (style, tail) = group(t).unwrap();
                    self.paragraph();
                    self.emit(format!("\\thispagestyle(\"{style}\")"));
                    self.paragraph();
                    next = tail;
                }
                "vspace" if self.slides && group(t.trim_start_matches('*')).is_some() => {
                    let (v, tail) = group(t.trim_start_matches('*')).unwrap();
                    if self.layout.styled_frame() {
                        // A TikZ overlay starts horizontal mode. In the
                        // same paragraph TeX inserts \vspace via \vadjust
                        // below the following line, not above it.
                        if self
                            .markers
                            .last()
                            .is_some_and(|m| m.starts_with(r"\overlay("))
                            && !after_paragraph(&input[..input.len() - s.len()])
                        {
                            if let Some((line, rest)) = slide_spacing::overlay_line(tail) {
                                if input[..input.len() - s.len()].ends_with(char::is_whitespace) {
                                    self.emit(r"\thickspace()");
                                }
                                self.render(line, depth + 1)?;
                                self.paragraph();
                                self.vertical_space(v);
                                s = rest;
                                continue;
                            }
                        }
                        self.vertical_space(v);
                    } else if tail.trim_start().starts_with('{') {
                        self.layout.space(v);
                        if self.talkstyle && self.frame_number == 1 {
                            self.layout.cover_space = layout::points(v);
                        }
                    }
                    next = tail;
                }
                "null" if !self.macros.contains_key(cmd) => (),
                "vfill" if self.in_titlepage => {
                    self.paragraph();
                    self.emit(r"\vfill()");
                    self.paragraph();
                }
                "vfill" if self.slides && self.layout.styled_frame() => {
                    self.paragraph();
                    self.emit(r"\vfill()");
                    self.paragraph();
                }
                "vfill" if self.slides && t.trim_start().starts_with('{') => {
                    self.layout.slide_gap = Some(24);
                    self.paragraph();
                }
                "section" if self.layout.sections && group(skip_option(t)).is_some() => {
                    let (title, tail) = group(skip_option(t)).unwrap();
                    self.paragraph();
                    self.start_frame();
                    self.text.push_str(r"\begin{frame}{}");
                    self.place_running_title(depth)?;
                    self.paragraph();
                    self.emit(r"\Huge[");
                    self.render_title(title, depth + 1)?;
                    self.emit("]");
                    self.paragraph();
                    self.text.push_str(r"\end{frame}");
                    self.paragraph();
                    next = tail;
                }
                "fontsize" if group(t).and_then(|p| group(p.1)).is_some() => {
                    let (size, tail) = group(t).unwrap();
                    let (lead, after) = group(tail).unwrap();
                    if let Some(rest) = self.point_declaration(size, lead, after, depth)? {
                        s = rest;
                        continue;
                    }
                    let size = size.trim_end_matches("pt").parse::<f32>().unwrap_or(10.);
                    next = after;
                    if self.slides {
                        self.text.push_str(match size.round() as i32 {
                            ..=6 => r"\tiny ",
                            7 => r"\scriptsize ",
                            8 => r"\footnotesize ",
                            9 => r"\small ",
                            10 | 11 => r"\normalsize ",
                            12 | 13 => r"\large ",
                            14..=16 => r"\Large ",
                            _ => r"\LARGE ",
                        });
                    }
                    self.notes.insert("文字サイズを近い段階に丸めて表示".into());
                }
                "maketitle" | "titlepage" if self.metadata.contains_key("title") => {
                    let wrap = self.slides && cmd == "maketitle" && !self.inside_frame();
                    if wrap {
                        self.start_frame();
                        self.text.push_str("\n\\begin{frame}{}\n");
                        self.place_running_title(depth)?;
                    }
                    self.make_title(depth)?;
                    if wrap {
                        self.text.push_str("\n\\end{frame}\n");
                    }
                }
                "title" | "subtitle" | "author" | "date" | "institute" => {
                    if let Some((value, tail)) = group(skip_option(t)) {
                        if self.slides {
                            if let Some((short, _)) = option(t) {
                                self.metadata
                                    .insert(format!("short-{cmd}"), short.trim().into());
                            }
                        }
                        if matches!(cmd, "author" | "institute") && self.metadata.contains_key(cmd)
                        {
                            let field = self.metadata.get_mut(cmd).unwrap();
                            field.push_str(r"\\");
                            field.push_str(value);
                        } else {
                            self.metadata.insert(cmd.into(), value.into());
                        }
                        next = tail;
                    } else {
                        self.text.push_str(&s[..s.len() - t.len()]);
                    }
                }
                "frame" if self.slides && group(skip_option(t)).is_some() => {
                    let (body, tail) = group(skip_option(t)).unwrap();
                    self.start_frame();
                    self.record_frame(t);
                    self.text.push_str("\n\\begin{frame}");
                    self.frame_label(t);
                    if !body.trim_start().starts_with(r"\frametitle") {
                        self.text.push_str("{}");
                        self.place_running_title(depth)?;
                    }
                    self.text.push('\n');
                    self.render(body, depth + 1)?;
                    self.layout.flowing = false;
                    self.text.push_str("\n\\end{frame}\n");
                    next = tail;
                }
                "frametitle" | "framesubtitle" if self.slides => {
                    let (title, tail) = group(skip_option(overlay(t.trim_start()).1))
                        .context("Missing frame title")?;
                    if cmd == "framesubtitle" && self.frame_subtitle(title, depth)? {
                        s = tail;
                        continue;
                    }
                    if cmd == "frametitle" {
                        self.text.push_str("\\frametitle{");
                    } else {
                        self.paragraph();
                    }
                    let talk = self.talkstyle && self.layout.theme.is_some();
                    if talk && cmd == "framesubtitle" {
                        self.emit(r"\textcolor(154,168,182)[");
                    }
                    self.render_title(title, depth + 1)?;
                    if cmd == "frametitle" {
                        self.text.push('}');
                        self.place_running_title(depth)?;
                    } else if talk {
                        self.emit("]");
                    }
                    self.paragraph();
                    next = tail;
                    if talk && cmd == "frametitle" {
                        if let Some((body, _)) = tail.split_once(r"\end{frame}") {
                            if self.talk_panels(body, depth + 1)? {
                                next = &tail[body.len()..];
                            }
                        }
                    }
                }
                "note" if self.slides && group(t).is_some() => {
                    let (body, after) = group(t).unwrap();
                    if self.speaker_notes(body).is_none() {
                        self.unresolved(&s[..s.len() - after.len()]);
                    }
                    next = after;
                }
                "begin" | "end" if group(t).is_some() => {
                    let (kind, tail) = group(t).unwrap();
                    let open = cmd == "begin";
                    if open && self.slides && kind == "gdpage" {
                        if let Some((body, after)) = environments::parts(tail, kind) {
                            self.board(body);
                            s = after;
                            continue;
                        }
                    }
                    if open && kind == "titlepage" && self.layout.js.is_some() {
                        if let Some((body, after)) = environments::parts(tail, kind) {
                            self.paragraph();
                            let mut header = body.trim_start();
                            while let Some((cmd, rest)) = command(header) {
                                if cmd == "noindent"
                                    || self.macros.get(cmd).is_some_and(|(n, t)| {
                                        *n == 0 && scene::picture::empty_top_line(t)
                                    })
                                {
                                    header = rest.trim_start();
                                } else {
                                    break;
                                }
                            }
                            let (start, body) = match command(header) {
                                Some(("centering", t)) => (r#"\titlepage(align="center"){"#, t),
                                _ => (r"\titlepage{", body),
                            };
                            self.emit(format!("{start}\n\n"));
                            let previous = self.body_face;
                            let outer = std::mem::replace(&mut self.in_titlepage, true);
                            self.render(body, depth + 1)?;
                            self.in_titlepage = outer;
                            if self.body_face != previous {
                                self.set_body_face(previous);
                            }
                            self.paragraph();
                            self.emit("}");
                            self.paragraph();
                            s = after;
                            continue;
                        }
                    }
                    if kind == "frame" {
                        if open {
                            frame_table = Some(self.table.clone());
                        } else {
                            self.layout.flowing = false;
                            if let Some(previous) = frame_table.take() {
                                self.table = previous;
                            }
                        }
                    }
                    if open && kind == "columns" && self.layout.measured_frame() {
                        if let Some(after) = self.slide_columns(tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open && self.layout.js.is_some() {
                        if let Some(after) = self.minipages(kind, tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open {
                        if let Some(after) = self.defined_environment(kind, tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open && matches!(kind, "algorithm" | "multicols") {
                        if let Some(after) = self.structured_block(kind, tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open && kind == "tcolorbox" {
                        if let Some(after) = self.callout(tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open && kind == "mathpar" {
                        if let Some((body, after)) = environments::parts(tail, kind) {
                            if !self.mathpar(body)? {
                                self.unresolved(&s[..s.len() - after.len()]);
                            }
                            s = after;
                            continue;
                        }
                    }
                    if open && self.layout.ams.is_some() && matches!(kind, "quote" | "quotation") {
                        if let Some((body, after)) =
                            environments::parts(tail, kind).filter(|(body, _)| {
                                !body.trim().is_empty() && !body.contains(r"\begin{")
                            })
                        {
                            self.ams_quote(kind, body, depth)?;
                            self.after_list_block(after);
                            s = after;
                            continue;
                        }
                    }
                    if open && kind == "tikzcd" {
                        if let Some((_, after)) = environments::parts(tail, kind) {
                            self.tikz_cd(&s[..s.len() - after.len()], depth)?;
                            s = after;
                            continue;
                        }
                    }
                    if open && kind == "picture" {
                        if let Some((body, after)) = environments::parts(tail, kind) {
                            if !self.latex_picture(body, depth)? {
                                self.unresolved(&s[..s.len() - after.len()]);
                            }
                            s = after;
                            continue;
                        }
                    }
                    if open
                        && (self.layout.js.is_some() || self.captions.live)
                        && self.statements.has(kind)
                    {
                        if let Some(after) = self.statement(kind, tail, depth)? {
                            s = after;
                            continue;
                        }
                    }
                    if open
                        && !self.slides
                        && self.lists.is_empty()
                        && matches!(kind, "enumerate" | "itemize" | "description")
                    {
                        if let Some((list, after)) = lists::Sequence::read(self, kind, tail) {
                            list.write(self, depth)?;
                            self.after_sequence(after);
                            s = after;
                            continue;
                        }
                        if let Some((items, after)) = lists::macro_items(self, kind, tail) {
                            if let Some((list, "")) = lists::Sequence::read(self, kind, &items) {
                                list.write(self, depth)?;
                                self.after_sequence(after);
                                s = after;
                                continue;
                            }
                        }
                        if let Some((items, after)) = (kind != "description")
                            .then(|| lists::Items::read(self, kind, tail))
                            .flatten()
                        {
                            items.write(self, depth, 0)?;
                            self.after_sequence(after);
                            s = after;
                            continue;
                        }
                    }
                    if open
                        && ((self.layout.js.is_some() || self.captions.live) && kind == "longtable"
                            || !self.slides
                                && matches!(kind, "center" | "tabular" | "tabular*" | "tabularx")
                            || self.slides
                                && (self.layout.screen.classic || self.layout.theme.is_some())
                                && !self.layout.theme.as_ref().is_some_and(|t| t.talk)
                                && matches!(kind, "center" | "tabular" | "tabularx"))
                    {
                        if let Some((table, after)) = tables::Table::read(self, tail, kind) {
                            table.write(self, depth)?;
                            if kind == "center" {
                                self.after_list_block(after);
                            }
                            s = after;
                            continue;
                        }
                    }
                    next = tail;
                    match kind {
                        "document" if !open => {
                            if !self.text.ends_with('\n') {
                                self.text.push('\n');
                            }
                            self.text.push_str(s);
                            break;
                        }
                        "abstract"
                            if open
                                && tail
                                    .split_once(r"\end{abstract}")
                                    .is_some_and(|p| strip_comments(p.0).trim().is_empty()) =>
                        {
                            next = tail.split_once(r"\end{abstract}").unwrap().1;
                        }
                        "abstract"
                            if open
                                && self.layout.ams.is_some()
                                && !self.title
                                && self.metadata.contains_key("title")
                                && self.title_abstract.is_none()
                                && let Some((text, after)) = tail.split_once(r"\end{abstract}")
                                && after.trim_start().starts_with(r"\maketitle") =>
                        {
                            self.title_abstract = Some(text.to_owned());
                            next = after;
                        }
                        "abstract"
                            if open
                                && self.layout.js.is_some()
                                && let Some((text, after)) = tail.split_once(r"\end{abstract}") =>
                        {
                            // A jsclasses two-column abstract preceding maketitle
                            // lives inside its full-width title box.
                            if self.layout.js.as_ref().is_some_and(|js| js.columns)
                                && !self.title
                                && after.contains(r"\maketitle")
                                && self.metadata.contains_key("title")
                                && self.title_abstract.is_none()
                            {
                                self.title_abstract = Some(text.to_owned());
                            } else {
                                if self.layout.js.as_ref().is_some_and(|js| js.columns)
                                    && !self.title
                                {
                                    self.notes.insert(
                                        "二段組の表題に組み込まれなかった要旨を編集可能な形で保持"
                                            .into(),
                                    );
                                }
                                self.summary(
                                    text,
                                    depth,
                                    self.title
                                        && self.layout.js.as_ref().is_some_and(|js| js.columns),
                                )?;
                                if jsclasses::new_paragraph(after)
                                    && jsclasses::continues_text(after.trim_start())
                                {
                                    self.display_paragraph();
                                }
                            }
                            next = after;
                        }
                        "error" if self.ams_manual => {
                            self.paragraph();
                            if open {
                                if let Some((msg, tail)) = group(tail) {
                                    self.emit(format!(
                                        "\\chars(\"{}\")",
                                        verbatim::quoted(msg, false)
                                    ));
                                    self.paragraph();
                                    next = tail;
                                }
                            }
                        }
                        "eqxample" if self.ams_manual => self.paragraph(),
                        "ruledtabular" | "widetext" => {
                            self.paragraph();
                            self.notes.insert("REVTeX の段抜き・表の罫線を確認".into());
                        }
                        "subequations"
                            if open
                                && !self.slides
                                && let Some((body, after)) =
                                    environments::parts(tail, "subequations")
                                && self.subequations(body)? =>
                        {
                            next = after;
                        }
                        "subequations" => {
                            self.paragraph();
                            self.notes
                                .insert("subequations 内の枝番号は通し番号に変換".into());
                        }
                        "frame" if open => {
                            self.paragraph();
                            self.frame_pictures = tail
                                .split_once(r"\end{frame}")
                                .and_then(|(body, _)| scene::frame_pictures(body));
                            let (_, tail) = overlay(tail);
                            self.start_frame();
                            self.record_frame(tail);
                            if option(tail)
                                .is_some_and(|(v, _)| v.split(',').any(|s| s.trim() == "plain"))
                            {
                                if let Some(theme) = self.layout.theme.as_mut() {
                                    theme.plain.insert(self.frame_number);
                                }
                            }
                            self.text.push_str(r"\begin{frame}");
                            self.frame_label(tail);
                            let tail = skip_option(tail);
                            if let Some((title, after)) = tail
                                .trim_start_matches([' ', '\t'])
                                .starts_with('{')
                                .then(|| group(tail))
                                .flatten()
                            {
                                self.text.push('{');
                                self.render_title(title, depth + 1)?;
                                self.text.push('}');
                                next = after;
                                if let Some((subtitle, tail)) = group(after) {
                                    if self.frame_subtitle(subtitle, depth)? {
                                        next = tail;
                                    }
                                }
                            } else {
                                next = tail;
                                if !tail.trim_start().starts_with(r"\frametitle") {
                                    self.text.push_str("{}");
                                }
                            }
                            self.text.push('\n');
                            if !next.trim_start().starts_with(r"\frametitle") {
                                self.place_running_title(depth)?;
                            }
                            if self.talkstyle && self.layout.theme.is_some() {
                                if let Some((body, _)) = next.split_once(r"\end{frame}") {
                                    if self.talk_panels(body, depth + 1)? {
                                        next = &next[body.len()..];
                                    }
                                }
                            }
                        }
                        "proof"
                            if open
                                && !self.slides
                                && self
                                    .layout
                                    .js
                                    .as_ref()
                                    .is_some_and(|js| js.proof_name.is_some())
                                && let Some((body, after, manual)) =
                                    environments::proof_parts(tail) =>
                        {
                            self.js_proof(body, depth, manual)?;
                            next = after;
                        }
                        "proof"
                            if open
                                && !self.slides
                                && self.layout.ams.is_some()
                                && let Some((body, after)) = environments::parts(tail, "proof") =>
                        {
                            // Keep a native proof around independent
                            // equations, alignments and nested statements.
                            self.paragraph();
                            let body = if let Some((title, rest)) = option(body) {
                                let title = title.trim();
                                if let Some((plain, upright)) = statements::proof_title(title)
                                    .filter(|_| !(self.layout.ptex() && title.contains('–')))
                                {
                                    let shape = if upright { ", upright=true" } else { "" };
                                    self.emit(format!(
                                        "\\proof(title=\"{}\"{shape}){{",
                                        verbatim::quoted(&plain, false)
                                    ));
                                } else {
                                    self.emit(r"\proof{\proof_heading[");
                                    self.render_proof_heading(title, depth + 1)?;
                                    if !title.is_empty() && !title.ends_with(['.', '!', '?']) {
                                        self.text.push('.');
                                    }
                                    // proof_heading supplies the class's
                                    // gap. A source space would add a
                                    // second word space before the body.
                                    self.emit("]");
                                }
                                rest
                            } else {
                                self.emit(r"\proof{");
                                body
                            };
                            let body = self.heading_body(body.trim());
                            self.render(body, depth + 1)?;
                            self.paragraph();
                            self.emit("}");
                            self.paragraph();
                            next = after;
                        }
                        "proof"
                            if open
                                && !self.slides
                                && environments::parts(tail, "proof").is_some_and(
                                    |(body, _)| {
                                        body.contains(r"\begin{proof}")
                                            || body.contains(r"\begin{claim}")
                                            || body.contains(r"\begin{equation}")
                                            || body.contains(r"\begin{align}")
                                            || body.contains(r"\tag")
                                            || self.layout.js.is_some()
                                                && [
                                                    r"\begin{enumerate}",
                                                    r"\begin{itemize}",
                                                    r"\begin{gather}",
                                                    r"\begin{align*}",
                                                ]
                                                .iter()
                                                .any(|k| body.contains(k))
                                    },
                                ) =>
                        {
                            let (body, after) = environments::parts(tail, "proof").unwrap();
                            let (heading, body) = option(body).unwrap_or((
                                if self.layout.ams.is_some()
                                    || self.captions.live && self.layout.js.is_none()
                                {
                                    "Proof."
                                } else {
                                    "証明"
                                },
                                body,
                            ));
                            self.paragraph();
                            self.emit(r"\strong[");
                            self.render(heading, depth + 1)?;
                            self.emit("]");
                            self.text.push('　');
                            self.render(body, depth + 1)?;
                            self.text.push_str(r"　$\square$");
                            self.paragraph();
                            self.notes
                                .insert("証明中の番号付き数式を独立させて参照を保持".into());
                            next = after;
                        }
                        "minipage" => {
                            self.paragraph();
                            if open {
                                next = group(skip_option(skip_option(skip_option(tail))))
                                    .context("Missing minipage width")?
                                    .1;
                            }
                            self.notes.insert("minipage の幅を本文幅に変更".into());
                        }
                        "center" | "flushright" | "flushleft" | "quote" | "quotation"
                            if open
                                && (!self.slides
                                    || !matches!(kind, "flushright" | "flushleft"))
                                && (self.layout.js.is_some()
                                    || matches!(kind, "flushright" | "flushleft")
                                        && self.layout.ams.is_some()
                                    || kind == "center"
                                        && (self.layout.ams.is_some()
                                            || self.layout.custom_head && !self.title))
                                && tail.split_once(&format!("\\end{{{kind}}}")).is_some_and(
                                    |(body, _)| {
                                        !body.contains(r"\begin{")
                                            && !body.trim().is_empty()
                                            && (self.layout.js.is_some()
                                                || self.layout.ams.is_some()
                                                || body.contains(r"\LARGE"))
                                    },
                                ) =>
                        {
                            let (mut body, after) =
                                tail.split_once(&format!("\\end{{{kind}}}")).unwrap();
                            let old_center = self.centered;
                            self.centered = kind == "center";
                            // Proofs and statements can fold all original
                            // paragraph breaks. Keep this block separate from
                            // both the preceding inline note and the next line.
                            let ams_center = self.centered && self.layout.ams.is_some();
                            self.paragraph();
                            if ams_center {
                                self.emit("\n\n\\center{\n\n");
                            } else if self.centered || matches!(kind, "flushright" | "flushleft") {
                                self.emit(format!("\\{kind}{{"));
                            } else {
                                let mut n = 10;
                                if let Some((size, inner)) = command(body.trim_start())
                                    .and_then(|(cmd, t)| font(cmd).map(|n| (n, t)))
                                {
                                    n = size;
                                    body = inner;
                                }
                                self.emit(format!("\\{kind}({n}){{"));
                            }
                            self.paragraph();
                            self.render_alignment(body, depth)?;
                            self.paragraph();
                            self.emit(if ams_center { "\n\n}\n\n" } else { "}" });
                            self.paragraph();
                            self.centered = old_center;
                            self.after_list_block(after);
                            next = after;
                        }
                        "center" | "flushleft" | "flushright"
                            if self.layout.theme.as_ref().is_some_and(|t| t.precise()) =>
                        {
                            self.paragraph();
                            self.emit(if !open || kind == "flushleft" {
                                r"\flush_left()"
                            } else if kind == "center" {
                                r"\centered()"
                            } else {
                                r"\flush_right()"
                            });
                            self.paragraph();
                        }
                        "center" | "flushleft" | "flushright" | "quote" | "quotation"
                        | "abstract" | "tbox" | "beamercolorbox" => {
                            self.paragraph();
                            if open && kind == "abstract" {
                                self.emit(r"\abstract: ");
                            }
                            if open && matches!(kind, "beamercolorbox" | "tbox") {
                                next = skip_option(tail);
                                if kind == "beamercolorbox" {
                                    next = group(next).map_or(next, |(_, t)| t);
                                } else if self.talkstyle && self.layout.theme.is_some() {
                                    if let Some((heading, rest)) = group(next) {
                                        self.emit(r"\textcolor(92,203,192)[");
                                        self.render_title(heading, depth + 1)?;
                                        self.emit("]");
                                        self.paragraph();
                                        next = rest;
                                    }
                                }
                            }
                            if open
                                && !self.slides
                                && matches!(
                                    kind,
                                    "center" | "flushleft" | "flushright" | "quote" | "quotation"
                                )
                            {
                                if let Some((body, after)) = environments::parts(tail, kind) {
                                    let centered = self.table.centered;
                                    self.table.centered = kind == "center";
                                    self.render_alignment(body, depth)?;
                                    self.table.centered = centered;
                                    self.paragraph();
                                    next = after;
                                }
                            }
                            self.notes.insert(format!("配置を調整: {kind}"));
                        }
                        "itemize" | "enumerate" | "description"
                            if (self.layout.styled_frame()
                                || (self.talkstyle && self.layout.theme.is_some()))
                                && (kind != "description"
                                    || (!self.talkstyle
                                        && (self.layout.screen.classic
                                            || self.layout.flowing))) =>
                        {
                            self.paragraph();
                            if open {
                                self.slide_lists
                                    .push((kind == "enumerate").then(SlideCounter::default));
                                next = skip_option(tail);
                                let mut separation = None;
                                if self.slide_lists.len() == 1
                                    && !self.talkstyle
                                    && (self.layout.screen.classic || self.layout.flowing)
                                {
                                    if let Some((ex, after)) = manual::separation(next) {
                                        separation = Some(ex);
                                        next = after;
                                    }
                                }
                                self.slide_list(kind, true, separation);
                            } else {
                                self.slide_lists.pop();
                                self.slide_list(kind, false, None);
                            }
                        }
                        "itemize" | "enumerate" | "description" if !self.slides => {
                            if open {
                                self.lists.push(kind == "enumerate");
                                next = skip_option(tail);
                            } else {
                                self.lists.pop();
                            }
                            if self.lists.is_empty() {
                                self.paragraph();
                            }
                        }
                        "ctab" | "tabular" | "tabular*" | "tabularx" | "longtable" if open => {
                            let dims = if matches!(kind, "tabular" | "ctab" | "longtable") {
                                tail
                            } else {
                                group(tail).context("Missing table width")?.1
                            };
                            let (_, body) =
                                group(skip_option(dims)).context("Missing table columns")?;
                            let preamble = &tail[..tail.len() - body.len()];
                            let (body, tail) =
                                environments::parts(body, kind).context("Unclosed tabular")?;
                            if self.slides
                                && body.contains('&')
                                && body.contains(r"\\")
                                && body.chars().all(|c| {
                                    c.is_ascii_digit()
                                        || c.is_whitespace()
                                        || matches!(c, '&' | '\\' | '-' | '.' | '+')
                                })
                            {
                                self.paragraph();
                                self.formula(
                                    r"\[",
                                    &format!("\\begin{{matrix}}{body}\\end{{matrix}}"),
                                    r"\]",
                                )?;
                                self.paragraph();
                                s = tail;
                                continue;
                            }
                            let table = tables::prepare(self, body, kind);
                            if let Some(row) = table.caption {
                                tables::write_caption(self, &row, depth)?;
                            }
                            let mut flattened = false;
                            for row in table_rows(&table.text) {
                                if self.qr_row(&row).is_some() {
                                    continue;
                                }
                                // Keep the readable rows, but expose the loss of structure
                                // once in the review count, with the original table to repair.
                                if !flattened {
                                    self.notes.insert("表の各行を段落に変換".into());
                                    self.pending.push(format!(
                                        r"\begin{{{kind}}}{preamble}{body}\end{{{kind}}}"
                                    ));
                                    flattened = true;
                                }
                                self.paragraph();
                                if self.slides {
                                    // Full-width padding can wrap each row in a narrow
                                    // column, doubling its height. Keep one separator.
                                    let cells =
                                        row.split("　│　").map(str::trim).collect::<Vec<_>>();
                                    self.render(&cells.join(" │ "), depth + 1)?;
                                } else {
                                    self.render(&row, depth + 1)?;
                                }
                            }
                            self.paragraph();
                            next = tail;
                        }
                        "thebibliography" => {
                            self.paragraph();
                            if open {
                                let (sample, rest) = group(tail).unwrap_or(("", tail));
                                next = rest;
                                if (self.layout.flowing || self.stock_deck())
                                    && self.manual.active()
                                {
                                    let (list, after) =
                                        manual::slide_list(tail, self.author_year_style());
                                    self.reference_list = true;
                                    self.emit(list);
                                    self.paragraph();
                                    next = after;
                                } else if self.slides {
                                    // The frame owns its title, including
                                    // localized or continued bibliographies.
                                    if !self.manual.active() {
                                        self.emit(r"\strong[参考文献]");
                                        self.paragraph();
                                    }
                                } else if self.manual.active() && self.bib_heading.is_none() {
                                    // Let the article writer keep the original entry order
                                    // and class-owned bibliography on a TeX round trip.
                                    self.reference_list = true;
                                    let compact = self.layout.custom_head
                                        && self
                                            .macros
                                            .get("section")
                                            .is_some_and(|(_, s)| s.contains(r"\sub"));
                                    let (start, entries) = manual::opening(
                                        next,
                                        self.layout.js.as_ref(),
                                        compact,
                                        self.captions.live,
                                        self.layout.ams.is_some()
                                            && self.bib_style == Some("amsplain"),
                                        if self.layout.ams.is_some() || self.layout.js.is_some() {
                                            sample
                                        } else {
                                            ""
                                        },
                                    );
                                    next = entries;
                                    self.emit(start);
                                    self.paragraph();
                                } else if self.manual.active() && self.layout.js.is_some() {
                                    let (title, key) = self
                                        .bib_heading
                                        .take()
                                        .unwrap_or_else(|| ("参考文献".into(), String::new()));
                                    let compact = self.layout.custom_head
                                        && self
                                            .macros
                                            .get("section")
                                            .is_some_and(|(_, s)| s.contains(r"\sub"));
                                    let plain = jsclasses::literal(&title).is_some()
                                        && !title.contains(['[', ']', '*'])
                                        && !title.contains("//");
                                    if plain {
                                        let (start, entries) = manual::labelled(next, compact);
                                        self.reference_list = true;
                                        next = entries;
                                        self.emit(start);
                                        self.paragraph();
                                    } else {
                                        self.emit(if compact {
                                            "\\division(\"sub-star\"){\n\n"
                                        } else {
                                            "\\division(\"section-star\"){\n\n"
                                        });
                                    }
                                    self.heading(
                                        "section",
                                        &title,
                                        (!key.is_empty()).then_some(key.as_str()),
                                        depth,
                                        false,
                                    )?;
                                    if !plain {
                                        self.emit("}");
                                        self.paragraph();
                                    }
                                } else {
                                    self.text.push_str(if self.captions.live {
                                        "\\section*{References}\n"
                                    } else {
                                        "\\section*{参考文献}\n"
                                    });
                                }
                            } else if std::mem::take(&mut self.reference_list) {
                                self.emit("}");
                                self.paragraph();
                            }
                        }
                        "theorem" | "thm" | "lemma" | "lem" | "defn" | "definition" | "prop"
                        | "proposition" | "cor" | "corollary"
                            if open
                                && !self.slides
                                && tail.split_once(&format!("\\end{{{kind}}}")).is_some_and(
                                    |(body, _)| {
                                        body.contains(r"\begin{equation}")
                                            || body.contains(r"\begin{align}")
                                    },
                                ) =>
                        {
                            let name = match kind {
                                "lem" => "lemma",
                                "thm" => "theorem",
                                "prop" => "proposition",
                                "cor" => "corollary",
                                "defn" => "definition",
                                _ => kind,
                            };
                            let (body, after) =
                                tail.split_once(&format!("\\end{{{kind}}}")).unwrap();
                            let (title, body) = option(body).unwrap_or(("", body));
                            let (key, body) = body
                                .trim_start()
                                .strip_prefix(r"\label")
                                .and_then(group)
                                .unwrap_or(("", body));
                            self.paragraph();
                            self.text.push_str(&format!("\\begin{{{name}}}"));
                            if !key.is_empty() {
                                self.text.push_str(&format!("\\label{{{key}}}"));
                            }
                            let start = body.find(r"\begin{").unwrap_or(body.len());
                            if !title.is_empty() {
                                self.render_title(title, depth + 1)?;
                                self.text.push('　');
                            }
                            // An empty block aborts article composition when
                            // the theorem begins with a numbered display.
                            if title.is_empty() && body[..start].trim().is_empty() {
                                self.emit(r#"\chars("\u{2003}")"#);
                            }
                            self.render(&body[..start], depth + 1)?;
                            self.text.push_str(&format!("\\end{{{name}}}"));
                            self.paragraph();
                            self.render(&body[start..], depth + 1)?;
                            self.paragraph();
                            self.notes
                                .insert("定理内の式番号を保持するため式以降を別段落に分離".into());
                            next = after;
                        }
                        "lem" | "thm" | "prop" | "cor" | "defn" | "rem" if !self.slides => {
                            let name = match kind {
                                "lem" => "lemma",
                                "thm" => "theorem",
                                "prop" => "proposition",
                                "cor" => "corollary",
                                "defn" => "definition",
                                _ => "remark",
                            };
                            self.text.push_str(&format!("\\{cmd}{{{name}}}"));
                            if open {
                                let (title, rest) = option(tail).unwrap_or(("", tail));
                                next = rest;
                                if let Some((key, after)) =
                                    rest.trim_start().strip_prefix(r"\label").and_then(group)
                                {
                                    self.text.push_str(&format!("\\label{{{key}}}"));
                                    next = after;
                                }
                                if !title.is_empty() {
                                    self.text.push('（');
                                    self.render_title(title, depth + 1)?;
                                    self.text.push_str("）　");
                                }
                            }
                        }
                        "theorem" | "lemma" | "corollary" | "definition" | "proposition"
                        | "example" | "remark" | "proof" | "claim"
                            if open && !self.slides && option(tail).is_some() =>
                        {
                            let (name, after) = option(tail).unwrap();
                            self.text.push_str(&s[..s.len() - tail.len()]);
                            next = after;
                            if let Some((label, rest)) =
                                after.trim_start().strip_prefix(r"\label").and_then(group)
                            {
                                self.text.push_str(&format!("\\label{{{label}}}"));
                                next = rest;
                            }
                            self.text.push('（');
                            self.render(name, depth + 1)?;
                            self.text.push_str("）　");
                        }
                        _ if self.theorems.contains_key(kind)
                            && !matches!(
                                kind,
                                "theorem"
                                    | "definition"
                                    | "claim"
                                    | "corollary"
                                    | "example"
                                    | "proposition"
                                    | "remark"
                                    | "lemma"
                                    | "fact"
                            ) =>
                        {
                            self.paragraph();
                            if open {
                                let caption = self.theorems[kind].clone();
                                let (label, rest) = option(tail).unwrap_or(("", tail));
                                next = rest;
                                if !caption.is_empty() || !label.is_empty() {
                                    self.emit(r"\strong[");
                                    self.render_title(&caption, depth + 1)?;
                                    if !caption.is_empty() && !label.is_empty() {
                                        self.text.push(' ');
                                    }
                                    self.render_title(label, depth + 1)?;
                                    self.emit("]");
                                    self.text.push('　');
                                }
                                self.notes
                                    .insert(format!("{kind} の定理スタイルと番号を確認"));
                            }
                        }
                        "overprint" | "overlayarea" if self.slides => {
                            self.paragraph();
                            if open && kind == "overlayarea" {
                                next = group(tail).and_then(|p| group(p.1)).map_or(tail, |p| p.1);
                            }
                            self.notes.insert("重ね合わせを段階表示に変換".into());
                        }
                        "IEEEkeywords" | "IEEEbiography" | "IEEEbiographynophoto" => {
                            self.paragraph();
                            if open && kind == "IEEEkeywords" {
                                self.text.push_str("Index Terms　");
                            } else if open {
                                next = skip_option(tail);
                                if let Some((name, t)) = group(next) {
                                    self.render_title(name, depth + 1)?;
                                    next = t;
                                    self.text.push('　');
                                }
                                if option(tail).is_some() {
                                    self.notes.insert("著者略歴の顔写真を確認".into());
                                }
                            }
                        }
                        "samepage" | "figure" | "figure*" | "table" | "table*"
                            if open
                                && (self
                                    .layout
                                    .js
                                    .as_ref()
                                    .is_some_and(|j| kind == "samepage" || !j.xe)
                                    || kind != "samepage" && self.captions.live)
                                && environments::parts(tail, kind).is_some() =>
                        {
                            let (inside, after) = environments::parts(tail, kind).unwrap();
                            self.paragraph_group(kind, inside, depth)?;
                            next = after;
                        }
                        "figure" | "figure*" | "table" | "table*" => {
                            self.paragraph();
                            self.caption_env = open.then_some(kind.starts_with("table"));
                            if open {
                                next = skip_option(tail);
                            }
                            self.notes.insert("図表の位置は本文中に固定".into());
                        }
                        "example" | "theorem" | "corollary" | "lemma" | "definition" | "proof"
                            if self.slides =>
                        {
                            self.paragraph();
                            if open {
                                let (heading, rest) =
                                    option(overlay(tail).1).unwrap_or((kind, overlay(tail).1));
                                self.emit(r"\strong[");
                                self.render_title(heading, depth + 1)?;
                                self.emit("]");
                                self.text.push('　');
                                next = rest;
                            }
                        }
                        "fact" => {
                            self.paragraph();
                            if open {
                                self.text.push_str(r"\begin{remark}");
                                if let Some((key, after)) =
                                    tail.trim_start().strip_prefix(r"\label").and_then(group)
                                {
                                    self.text.push_str(&format!("\\label{{{key}}}"));
                                    next = after;
                                }
                                self.text.push_str("事実　");
                            } else {
                                self.text.push_str(r"\end{remark}");
                            }
                            self.notes.insert("fact の見出しと採番を確認".into());
                        }
                        "block" | "alertblock" | "exampleblock" if self.layout.styled_frame() => {
                            self.paragraph();
                            if open {
                                self.emit(format!("\\{kind}["));
                                next = skip_option(overlay(tail.trim_start()).1);
                                if let Some((title, after)) = group(next) {
                                    self.render_title(title, depth + 1)?;
                                    next = after;
                                }
                                self.emit("]{");
                            } else {
                                self.emit("}");
                            }
                            self.paragraph();
                        }
                        "block" | "alertblock" | "exampleblock" | "column" | "columns"
                        | "itemize" | "enumerate" | "description"
                            if self.slides && open =>
                        {
                            self.text.push_str(&s[..s.len() - tail.len()]);
                            let end = skip_option(tail);
                            next = end;
                            if !matches!(kind, "itemize" | "enumerate" | "description" | "columns")
                            {
                                if let Some((title, t)) = group(end) {
                                    self.text.push('{');
                                    self.render_title(title, depth + 1)?;
                                    self.text.push('}');
                                    next = t;
                                }
                            }
                        }
                        _ => self.text.push_str(&s[..s.len() - tail.len()]),
                    }
                }
                "trivlist" | "endtrivlist" if !self.slides => {
                    self.paragraph();
                    next = t.trim_start();
                }
                "item" => {
                    let (step, after) = overlay(t);
                    // An explicit empty label suppresses the list marker.
                    // Emitting a bare "- " before a minipage is invalid Yumark.
                    if !self.slides {
                        if let Some((label, rest)) = option(after) {
                            if label.trim().is_empty() {
                                self.paragraph();
                                s = rest.trim_start();
                                continue;
                            }
                        }
                    }
                    if !self.slide_lists.is_empty() {
                        self.reveal(step);
                        self.paragraph();
                        if let Some((label, rest)) = option(after) {
                            let label = group(label)
                                .filter(|(_, rest)| rest.trim().is_empty())
                                .map_or(label, |p| p.0);
                            let label = label.trim();
                            if label.contains(['\\', '{', '}', '$', '\n']) {
                                // Keep complex inline math with its list item.
                                self.emit(r#"\item_label("")"#);
                                self.render(label, depth + 1)?;
                                self.text.push('　');
                            } else {
                                let value = verbatim::quoted(
                                    &label.replace("---", "—").replace("--", "–"),
                                    false,
                                );
                                self.emit(format!(r#"\item_label("{value}")"#));
                            }
                            s = rest.trim_start();
                            continue;
                        } else {
                            let (n, restart) =
                                if let Some(Some(counter)) = self.slide_lists.last_mut() {
                                    counter.last = counter.last.saturating_add(1);
                                    (counter.last, std::mem::take(&mut counter.restart))
                                } else {
                                    (0, false)
                                };
                            if restart {
                                self.emit(format!(r"\item_at({n})"));
                            } else {
                                self.emit(r"\item()");
                            }
                        }
                    } else if self.slides {
                        self.reveal(step);
                        self.text.push_str(r"\item ");
                    } else {
                        self.paragraph();
                        self.emit(if self.lists.last() == Some(&true) {
                            "1. "
                        } else {
                            "- "
                        });
                    }
                    if let Some((label, a)) = option(after) {
                        self.render(label, depth + 1)?;
                        self.text.push('　');
                        next = a;
                    } else {
                        next = after.trim_start();
                    }
                }
                "framebreak" if self.slides && self.inside_frame() => {
                    self.layout
                        .frames
                        .entry(self.frame_number)
                        .or_default()
                        .fraction
                        .get_or_insert(0.95);
                    self.paragraph();
                    self.emit(r"\framebreak()");
                    self.paragraph();
                    next = skip_option(t);
                }
                "pause" if self.slides => {
                    self.pause();
                    next = skip_option(t);
                }
                "only" | "uncover" | "visible" | "onslide" if self.slides => {
                    let (step, t) = overlay(t);
                    self.reveal(step);
                    if !step.ends_with('-') || cmd == "only" {
                        self.notes
                            .insert("複雑なオーバーレイは段階表示を確認".into());
                    }
                    next = t;
                }
                "tableofcontents" if self.slides && !self.outline.is_empty() => {
                    next = skip_option(t);
                    for title in self.outline.clone() {
                        self.paragraph();
                        self.text.push_str("• ");
                        self.render_title(&title, depth + 1)?;
                    }
                    self.paragraph();
                    self.notes.insert("目次はセクション一覧に変換".into());
                }
                "section" | "subsection" if self.slides && overlay(t).1.starts_with('*') => {
                    if let Some((title, rest)) = group(skip_option(&overlay(t).1[1..])) {
                        if self.inside_frame() {
                            self.render_title(title, depth + 1)?;
                        }
                        next = rest;
                    }
                }
                "beamerbutton" | "beamergotobutton" | "beamerreturnbutton" | "beamerskipbutton"
                    if self.slides && group(t).is_some() =>
                {
                    let (label, tail) = group(t).unwrap();
                    self.emit(r"\strong[");
                    self.text.push_str(match cmd {
                        "beamergotobutton" => "▶\u{a0}",
                        "beamerreturnbutton" => "◀\u{a0}",
                        "beamerskipbutton" => "▶▶\u{a0}",
                        _ => "",
                    });
                    self.render_title(label, depth + 1)?;
                    self.emit("]");
                    next = tail;
                }
                "beamertemplatebookbibitems" | "beamertemplatearticlebibitems" if self.slides => (),
                "newblock"
                    if !self.slides && (self.layout.js.is_some() || self.layout.ams.is_some()) =>
                {
                    // Preserve a word space before the control word. TeX
                    // consumes the blanks after it, including a line end.
                    self.emit(r"\newblock()");
                    let rest = t.trim_start_matches([' ', '\t', '\r']);
                    next = match rest.strip_prefix('\n') {
                        Some(after)
                            if !after
                                .trim_start_matches([' ', '\t', '\r'])
                                .starts_with('\n') =>
                        {
                            after.trim_start_matches([' ', '\t', '\r'])
                        }
                        _ => rest,
                    };
                }
                "newblock" => self.text.push(' '),
                "em" | "colrule" => (),
                "qed"
                    if self.macros.get(cmd).is_some_and(|(arity, body)| {
                        *arity == 0 && body.trim().ends_with(r"\hbox{\qedsymbol}")
                    }) =>
                {
                    if self.layout.js.is_some() {
                        self.emit(r"\qed()");
                    } else {
                        self.text.push('□');
                    }
                }
                "qedhere"
                    if self
                        .layout
                        .js
                        .as_ref()
                        .is_some_and(|js| js.proof_name.is_some()) =>
                {
                    self.emit(r"\qed()");
                }
                "qed" | "qedsymbol" if !self.macros.contains_key(cmd) => {
                    if cmd == "qed" && self.layout.js.is_some() {
                        self.emit(r"\qed()");
                    } else {
                        self.text.push('□');
                    }
                    next = jsclasses::after_control_word(t);
                }
                "qedhere" => self.text.push('□'),
                "producing" if self.ams_manual => self.paragraph(),
                "latex" | "tex" | "amstex" | "amslatex" | "tikz" if t.starts_with('/') => {
                    self.text.push_str(match cmd {
                        "latex" => "LaTeX",
                        "tex" => "TeX",
                        "amstex" => "AMS-TeX",
                        "amslatex" => "AMS-LaTeX",
                        _ => "TikZ",
                    });
                    next = &t[1..];
                }
                "textendash" | "textemdash" | "textquotedblleft" | "textquotedblright"
                | "textquoteleft" | "textquoteright" | "lq" | "rq" => {
                    self.text.push(match cmd {
                        "textendash" => '–',
                        // Yuami encodes a Japanese horizontal bar (U+2015)
                        // as \textemdash{}. Keep adjacent bars separate on
                        // export instead of merging them into a run of '-'.
                        "textemdash" if self.layout.slides_ptex && t.starts_with("{}") => '―',
                        "textemdash" => '—',
                        "textquotedblleft" => '“',
                        "textquotedblright" => '”',
                        "textquoteleft" | "lq" => '‘',
                        _ => '’',
                    });
                    next = t
                        .strip_prefix("{}")
                        .unwrap_or_else(|| t.trim_start_matches([' ', '\t']));
                }
                "mdash" => self.text.push('—'),
                "cs" | "qc" | "cn" | "env" | "pkg" | "fn" | "cls" | "opt" | "nipkg" | "ncn"
                | "nfn" | "qq"
                    if self.ams_manual && group(t).is_some() =>
                {
                    let (v, tail) = group(t).unwrap();
                    if matches!(cmd, "cn" | "ncn" | "cs") {
                        self.emit(r#"\chars("\\")"#);
                    }
                    if cmd == "qq" {
                        self.text.push('“')
                    }
                    self.render(v, depth + 1)?;
                    if cmd == "qq" {
                        self.text.push('”')
                    }
                    next = tail;
                }
                "part"
                    if self.layout.js.is_some()
                        && (self.layout.custom_head || self.slides)
                        && group(skip_option(t.trim_start_matches('*'))).is_some() =>
                {
                    let (name, tail) = group(skip_option(t.trim_start_matches('*'))).unwrap();
                    self.paragraph();
                    self.emit("\\division(\"section-star\"){\n\n");
                    self.heading("section", name, None, depth, false)?;
                    self.emit("}");
                    self.paragraph();
                    self.notes.insert("部の見出しを独立見出しに変更".into());
                    next = tail;
                }
                "frontmatter" | "mainmatter" | "backmatter"
                    if self
                        .layout
                        .js
                        .as_ref()
                        .is_some_and(|js| js.class == jsclasses::Class::Book) =>
                {
                    self.unnumbered_chapters = cmd != "mainmatter";
                    self.paragraph();
                    self.emit(format!(r#"\{cmd}()"#));
                    self.paragraph();
                }
                "part" | "chapter" | "section" | "subsection" | "subsubsection"
                    if !self.slides && (cmd != "part" || self.layout.js.is_some()) =>
                {
                    let rank = match cmd {
                        "part"
                            if self
                                .layout
                                .js
                                .as_ref()
                                .is_some_and(|js| js.class != jsclasses::Class::Article) =>
                        {
                            -1
                        }
                        "part" | "chapter" => 0,
                        "section" => 1,
                        "subsection" => 2,
                        _ => 3,
                    };
                    let star = t.starts_with('*')
                        || (cmd == "chapter" && self.unnumbered_chapters)
                        || self
                            .layout
                            .js
                            .as_ref()
                            .is_some_and(|j| j.secnumdepth < rank);
                    let Some((name, tail)) = group(skip_option(t.trim_start_matches('*'))) else {
                        self.text.push_str(&s[..s.len() - t.len()]);
                        s = t;
                        continue;
                    };
                    if cmd == "section" && !star {
                        self.section_start();
                    }
                    let level = match cmd {
                        "part" | "chapter" => "section",
                        "section" if self.chapters => "subsection",
                        "subsection" if self.chapters => "subsubsection",
                        _ => cmd,
                    };
                    // A numbered heading can have a real counter and no
                    // title. Use the empty phrase of a rich heading when
                    // this class has one. Markdown syntax needs text.
                    let empty = strip_comments(name).trim().is_empty();
                    if empty
                        && (star
                            || self.layout.custom_head
                            || self.layout.js.is_none()
                                && (cmd != level || following_heading.is_some()))
                    {
                        self.notes
                            .insert(format!("空の見出しを編集用の仮見出しに変換: \\{cmd}"));
                        self.text
                            .push_str(&format!("\\{level}{{（見出し未入力）}}"));
                        self.paragraph();
                        s = tail;
                        continue;
                    }
                    let role = self.layout.js.is_some()
                        && !(self.layout.custom_head && self.macros.contains_key(cmd));
                    // The section reader already handles a plain heading
                    // on its own line. Keep byte-identical input (including
                    // offsets) when no normalization is required.
                    let same_line = self
                        .text
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| !line.trim().is_empty());
                    let name = if empty { "" } else { name };
                    if empty
                        || role
                        || star
                        || same_line
                        || following_heading.is_some()
                        || name.contains(['$', '\\', '{', '}', '[', ']', '%', '*', '\n'])
                        || name.contains("//")
                        || cmd != level
                    {
                        let meta = heading_metadata(tail);
                        let label = meta
                            .label
                            .or_else(|| bookmark.as_ref()?.key.map(|k| (k, tail)));
                        let mut after_bookmark = None;
                        // Expand a local zero-argument prefix while its
                        // definition is still in scope. Later sections can
                        // legitimately reuse the suffix with another prefix.
                        let expanded = label.and_then(|(key, _)| self.expanded_key(key));
                        let label =
                            label.map(|(key, end)| (expanded.as_deref().unwrap_or(key), end));
                        let listing = if star {
                            crossrefs::contents_option(&meta, cmd, name)
                        } else {
                            None
                        };
                        let letters = self.heading_letters(name);
                        let name = letters.as_deref().unwrap_or(name);
                        let rich = empty
                            || name.contains(['$', '\\', '{', '}', '[', ']', '%', '*', '\n'])
                            || name.contains("//");
                        // Let the document index allocate the unique label,
                        // then attach the title as an ordinary inline phrase.
                        if (cmd == "part" || star || rich)
                            && !self.layout.custom_head
                            && (role || (level == cmd && following_heading.is_none()))
                        {
                            let (name, key) = if let Some((key, v)) =
                                name.trim_start().strip_prefix(r"\label").and_then(group)
                            {
                                (v, label.map(|p| p.0).or(Some(key)))
                            } else {
                                (name, label.map(|p| p.0))
                            };
                            self.paragraph();
                            let nav = if let Some(b) = &bookmark {
                                self.bookmark_option(b.level, b.title, name)
                            } else if star && listing.is_none() {
                                self.trailing_bookmark(label.map_or(tail, |p| p.1), name)
                                    .map(|(option, end)| {
                                        after_bookmark = Some(end);
                                        option
                                    })
                            } else {
                                None
                            };
                            let options = [
                                (!star).then_some("numbered=true"),
                                following_heading.is_some().then_some("page=true"),
                                listing.as_deref(),
                                nav.as_deref(),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(", ");
                            if let Some(key) = key {
                                let head = self.mark(format!("title-argument:{cmd}:{options}"));
                                self.text
                                    .push_str(&format!("\\{level}{{{head}}}\\label{{{key}}}"));
                                self.paragraph();
                            } else {
                                let options = if options.is_empty() {
                                    String::new()
                                } else {
                                    format!("({options})")
                                };
                                self.emit(format!("\\{cmd}_title{options}["));
                            }
                            let title = name.replace(r"\\", " ").replace('\n', " ");
                            self.render_title(&title, depth + 1)?;
                            self.emit("]");
                            self.paragraph();
                        } else {
                            let wrap = role && (star || level != cmd || rich);
                            if wrap {
                                self.paragraph();
                                self.emit(format!(
                                    "\\division(\"{cmd}{}\"){{\n\n",
                                    if star { "-star" } else { "" }
                                ));
                            }
                            self.heading(
                                &format!("{level}{}", if star && !role { "*" } else { "" }),
                                name,
                                label.map(|p| p.0),
                                depth,
                                following_heading.is_some(),
                            )?;
                            if wrap {
                                self.emit("}");
                                self.paragraph();
                            }
                        }
                        next = after_bookmark.unwrap_or_else(|| label.map_or(tail, |p| p.1));
                        if self
                            .layout
                            .js
                            .as_ref()
                            .is_some_and(|js| js.class == jsclasses::Class::Book)
                        {
                            if let Some(rest) = meta
                                .contents_tail
                                .filter(|rest| listing.is_some() && rest.len() < next.len())
                            {
                                next = rest;
                            }
                            // Only replay marks consumed along with this
                            // label or entry. Later marks remain in the body.
                            if meta.titles.is_some() && next.len() < tail.len() {
                                let consumed = &tail[..tail.len() - next.len()];
                                if let Some((even, odd)) = heading_metadata(consumed).titles {
                                    self.page_titles(even, odd);
                                }
                            }
                        }
                        // The first line of an explanation can carry the
                        // label of its heading. Preserve the boundary when
                        // the label consumes the intervening comments.
                        if let Some(offsets) = &mut self.card_offsets {
                            let skipped = &tail[..tail.len() - next.len()];
                            offsets.extend(skipped.matches(CARD_BOUNDARY).map(|_| self.text.len()));
                        }
                    } else {
                        self.text.push_str(&s[..s.len() - tail.len()]);
                        next = tail;
                    }
                }
                "tableofcontents" if !self.slides => {
                    self.paragraph();
                    let depth = self.contents_depth;
                    let mut args = vec![];
                    if let Some((0, title)) = self.macros.get("contentsname") {
                        if let Some(name) = jsclasses::heading_name(title) {
                            args.push(format!(r#"name="{}""#, verbatim::quoted(name, false)));
                        }
                    }
                    if depth != 0 {
                        args.push(format!("depth={depth}"));
                    }
                    if args.is_empty() {
                        self.emit(r"\contents()");
                    } else {
                        self.emit(format!(r"\contents({})()", args.join(", ")));
                    }
                    self.paragraph();
                }
                "refstepcounter" if group(t).is_some_and(|p| p.0 == "section") => {
                    let (_, tail) = group(t).unwrap();
                    if let Some((label, a)) =
                        tail.trim_start().strip_prefix(r"\label").and_then(group)
                    {
                        if let Some((title, after)) =
                            layout::bookmarked_heading(a).filter(|_| self.layout.custom_head)
                        {
                            let annotated = self.layout.js.is_some();
                            if annotated {
                                self.paragraph();
                                self.emit(r"\first_page{");
                                self.paragraph();
                            }
                            self.heading("section", title, Some(label), depth, false)?;
                            if annotated {
                                self.emit("}");
                                self.paragraph();
                            }
                            next = after;
                        } else {
                            self.heading("section", "§", Some(label), depth, false)?;
                            next = a;
                        }
                    } else {
                        next = tail;
                    }
                }
                "setlength" | "addtolength"
                    if self.layout.theme.as_ref().is_some_and(|t| t.precise()) =>
                {
                    if let Some(after) = self.slide_length(t, cmd == "addtolength") {
                        next = after
                    } else {
                        let (_, tail) = arg(t).context("Missing layout argument")?;
                        next = arg(tail).context("Missing layout length")?.1;
                    }
                }
                "setlength"
                    if self.layout.js.is_some()
                        && group(t).is_some_and(|(key, _)| key == r"\parskip") =>
                {
                    let (length, tail) =
                        group(group(t).unwrap().1).context("Missing paragraph skip")?;
                    if let Some(gap) = self
                        .layout
                        .js
                        .as_ref()
                        .and_then(|doc| doc.space(length))
                        .filter(|v| (0..=144000).contains(v))
                    {
                        self.set_body_face((self.body_face.0, Some(gap)));
                    } else {
                        self.notes.insert("段落間隔の長さを確認".into());
                    }
                    next = tail;
                }
                "setcounter" if group(t).is_some_and(|(name, _)| name.trim() == "tocdepth") => {
                    let (_, tail) = group(t).unwrap();
                    let (value, tail) = group(tail).context("Missing contents depth")?;
                    if let Some(n) = value
                        .trim()
                        .parse::<u8>()
                        .ok()
                        .filter(|n| (1..=3).contains(n))
                    {
                        self.contents_depth = n;
                    } else {
                        self.notes.insert("目次の深さを確認".into());
                    }
                    next = tail;
                }
                "setcounter"
                    if !self.slide_lists.is_empty()
                        && group(t).is_some_and(|(name, _)| {
                            matches!(name, "enumi" | "enumii" | "enumiii" | "enumiv")
                        }) =>
                {
                    let (counter, tail) = group(t).unwrap();
                    let (value, tail) = group(tail).context("Missing list counter")?;
                    let level = match counter {
                        "enumi" => 0,
                        "enumii" => 1,
                        "enumiii" => 2,
                        _ => 3,
                    };
                    let slot = self
                        .slide_lists
                        .iter_mut()
                        .filter_map(Option::as_mut)
                        .nth(level);
                    if let (Some(slot), Ok(value)) = (slot, value.trim().parse::<u32>()) {
                        *slot = SlideCounter {
                            last: value,
                            restart: true,
                        };
                    } else {
                        self.notes.insert(format!("番号の設定を確認: {counter}"));
                    }
                    next = tail;
                }
                "markboth" | "markright"
                    if self
                        .layout
                        .js
                        .as_ref()
                        .is_some_and(|js| js.class == jsclasses::Class::Book) =>
                {
                    let (even, rest) = if cmd == "markboth" {
                        let (arg, rest) = group(t).context("Missing even page title")?;
                        (Some(arg), rest)
                    } else {
                        (None, t)
                    };
                    let (odd, tail) = group(rest).context("Missing odd page title")?;
                    self.page_titles(even, odd);
                    next = tail;
                }
                "setbeamercolor" | "setbeamerfont" | "setlength" | "addtolength" | "setcounter"
                | "markboth" | "addcontentsline" | "pdfbookmark" => {
                    if cmd == "pdfbookmark" && !self.slides {
                        if let Some((entry, rest)) = self.standalone_bookmark(t) {
                            self.paragraph();
                            self.emit(entry);
                            self.paragraph();
                            s = rest;
                            continue;
                        }
                    }
                    next = skip_option(t);
                    for _ in 0..if cmd == "addcontentsline" { 3 } else { 2 } {
                        next = arg(next).context("Missing layout argument")?.1;
                    }
                    self.notes
                        .insert("余白・柱・しおりは文書クラスに合わせて再設定".into());
                }
                "Needspace" | "needspace" if group(t.trim_start_matches('*')).is_some() => {
                    let (size, after) = group(t.trim_start_matches('*')).unwrap();
                    next = after;
                    self.reserve_lines(cmd, t.starts_with('*'), size);
                }
                "samepage" | "leavevmode" | "ignorespaces" | "unskip" if !self.slides => {}
                "ensuremath"
                    if !self.macros.contains_key(cmd)
                        && !self.aliases.contains_key(cmd)
                        && let Some((body, tail)) = group(t)
                        && let Some(symbol) = ensured_text_symbol(body) =>
                {
                    self.text.push(symbol);
                    next = tail;
                }
                "checkmark" if !self.macros.contains_key(cmd) => {
                    self.text.push_str(r"$\checkmark$");
                    next = jsclasses::after_control_word(t);
                }
                "hspace"
                    if (self.layout.js.is_some()
                        || self.slides && self.layout.measured_frame())
                        && group(t.trim_start_matches('*')).is_some() =>
                {
                    let (length, after) = group(t.trim_start_matches('*')).unwrap();
                    let distance = if let Some(js) = self.layout.js.as_ref() {
                        js.space(length).zip(js.space("1em"))
                    } else {
                        self.slide_spacing.horizontal(length)
                    };
                    if let Some((gap, em)) = distance.filter(|(v, em)| *v > 0 && *v < 16 * em) {
                        match (1000 * gap + em / 2) / em {
                            167 => self.emit(r"\thinspace()"),
                            222 => self.emit(r"\medspace()"),
                            278 => self.emit(r"\thickspace()"),
                            500 => self.emit(r"\enspace()"),
                            1000 => self.emit(r"\quad()"),
                            2000 => self.emit(r"\qquad()"),
                            width => self.emit(format!(r"\glue({width})")),
                        }
                    } else {
                        self.notes.insert(format!("水平の空きを確認: {length}"));
                    }
                    next = after;
                }
                "color" | "vspace" | "hspace" | "addvspace" | "thispagestyle" | "pagestyle"
                | "bibliography" | "addbibresource" | "refstepcounter" | "phantom" | "index"
                    if group(t.trim_start_matches('*')).is_some() =>
                {
                    next = group(t.trim_start_matches('*')).unwrap().1;
                    self.notes.insert(format!("レイアウト・設定: \\{cmd}"));
                }
                "textcolor" | "colorbox"
                    if theme::color_argument(&self.text[..self.preamble_end], t).is_some() =>
                {
                    let (ink, tail) =
                        theme::color_argument(&self.text[..self.preamble_end], t).unwrap();
                    next = tail;
                    if cmd == "colorbox" {
                        if let (Some([r, g, b]), Some((body, after))) = (ink, group(tail)) {
                            let (flag, body) = match command(body.trim_start()) {
                                Some(("strut", rest)) => ("strut=true, ", rest.trim_start()),
                                _ => ("", body),
                            };
                            let (foreground, body) = match command(body.trim_start()) {
                                Some(("color", rest)) => {
                                    theme::color_argument(&self.text[..self.preamble_end], rest)
                                        .unwrap_or((None, body))
                                }
                                _ => (None, body),
                            };
                            if inline_color_body(body, false)
                                && !body.contains(r"\qrcode")
                                && !body.contains(r"\includegraphics")
                            {
                                self.emit(format!(r"\colorbox({flag}({r},{g},{b}))["));
                                if let Some([r, g, b]) = foreground {
                                    self.emit(format!(r"\textcolor({r},{g},{b})["));
                                }
                                self.render(body, depth + 1)?;
                                if foreground.is_some() {
                                    self.emit("]");
                                }
                                self.emit("]");
                                next = after;
                            }
                        }
                    } else {
                        if let Some((body, after)) = group(tail) {
                            if let Some(rule) = body.trim().strip_prefix(r"\rule").and_then(|s| {
                                let (width, t) = group(s)?;
                                let (height, t) = group(t)?;
                                if !t.trim().is_empty() {
                                    return None;
                                }
                                self.layout.horizontal_rule(width, height, ink?)
                            }) {
                                self.paragraph();
                                self.emit(rule);
                                self.paragraph();
                                next = after;
                            } else if let Some([r, g, b]) = ink.filter(|_| {
                                math(body.trim()).is_some_and(|(l, _, _, tail)| {
                                    matches!(l, r"\[" | "$$") && tail.is_empty()
                                })
                            }) {
                                self.color_block([r, g, b], |doc| doc.render(body, depth + 1))?;
                                next = after;
                            } else if inline_color_body(
                                body,
                                !self.slides
                                    && !self.ams_manual
                                    && !self.centered
                                    && self.lists.is_empty(),
                            ) {
                                if let Some([r, g, b]) = ink {
                                    // The argument is a local group. A size declaration
                                    // here must not split a frame inside an inline span.
                                    if command(body.trim_start()).is_some_and(|(cmd, tail)| {
                                        font(cmd).is_some()
                                            || matches!(
                                                cmd,
                                                "fontsize"
                                                    | "bfseries"
                                                    | "gtfamily"
                                                    | "normalfont"
                                                    | "sffamily"
                                            )
                                            || self.leading_font(cmd, tail).is_some()
                                    }) {
                                        self.render(
                                            &format!(r"{{\color[RGB]{{{r},{g},{b}}}{body}}}"),
                                            depth + 1,
                                        )?;
                                    } else {
                                        self.emit(format!(r"\textcolor({r},{g},{b})["));
                                        self.render(body, depth + 1)?;
                                        self.emit("]");
                                    }
                                    next = after;
                                }
                            }
                        }
                    }
                }
                "hyperref" if option(t).is_some() => {
                    next = skip_option(t);
                }
                "texorpdfstring" if group(t).is_some() => {
                    let (body, tail) = group(t).unwrap();
                    self.render(body, depth + 1)?;
                    next = group(tail).map_or(tail, |p| p.1);
                }
                "orientation"
                    if self.slides
                        && group(t).and_then(|p| group(p.1)).is_some()
                        && self.macros.get(cmd).is_some_and(|d| d.1.contains(r"\gdef")) =>
                {
                    let (topic, tail) = group(t).unwrap();
                    let (starter, tail) = group(tail).unwrap();
                    self.notes
                        .insert(format!("スライドの案内: {topic} / {starter}"));
                    next = tail;
                }
                "talktag"
                    if self.layout.theme.as_ref().is_some_and(|t| t.talk || t.flow)
                        && self.macros.get(cmd).is_some_and(|(n, body)| {
                            *n == 1
                                && matches!(body.trim(), r"\gdef\tstag{#1}" | r"\gdef\fstag{#1}")
                        })
                        && group(t).is_some() =>
                {
                    let (label, tail) = group(t).unwrap();
                    self.running_title = Some(label.to_owned());
                    if self.inside_frame() {
                        self.place_running_title(depth)?;
                    }
                    next = tail;
                }
                "talktag" if self.talkstyle && !self.inside_frame() && group(t).is_some() => {
                    let (label, tail) = group(t).unwrap();
                    // A section tag belongs to the following frames. It
                    // must not turn into an untitled slide of its own.
                    if !self
                        .layout
                        .theme
                        .as_mut()
                        .is_some_and(|theme| theme.tag(self.frame_number + 1, label))
                    {
                        self.notes.insert(format!("スライドの節表示: {label}"));
                    }
                    next = tail;
                }
                "teal" | "grey" | "muted" | "srctag" | "closing" | "talktag" | "recall"
                    if (self.talkstyle || self.slides && cmd == "muted") && group(t).is_some() =>
                {
                    let (body, tail) = group(t).unwrap();
                    let block = matches!(cmd, "srctag" | "closing" | "talktag" | "recall");
                    if block {
                        self.paragraph();
                    }
                    let tinted = self.talkstyle
                        && self.layout.theme.is_some()
                        && matches!(cmd, "teal" | "grey" | "muted" | "srctag")
                        && !body.contains(['\n', '\r'])
                        && !body.contains(r"\\")
                        && !body.contains(r"\begin");
                    if tinted {
                        self.emit(if cmd == "teal" {
                            r"\textcolor(92,203,192)["
                        } else {
                            r"\textcolor(154,168,182)["
                        });
                    }
                    if cmd == "srctag" {
                        self.render_source(body, depth + 1)?;
                    } else {
                        self.render(body, depth + 1)?;
                    }
                    if tinted {
                        self.emit("]");
                    }
                    if block {
                        self.paragraph();
                    }
                    self.notes
                        .insert(format!("スライドの装飾を簡略化: \\{cmd}"));
                    next = tail;
                }
                "*" => self.emit(r#"\chars("\u{2a}")"#),
                "let" if t.trim_start().starts_with(r"\emph\titleemph") => {
                    next = t.trim_start().strip_prefix(r"\emph\titleemph").unwrap();
                }
                "qrcode" if group(skip_option(t)).is_some() => {
                    let (url, tail) = group(skip_option(t)).unwrap();
                    self.single_qr(t, url, &s[..s.len() - tail.len()]);
                    next = tail;
                }
                "grey" | "muted" if self.slides => {
                    self.notes.insert("淡色の文字を本文色で表示".into());
                }
                "texttt" if group(t).is_some() => {
                    let (body, tail) = group(t).unwrap();
                    if let Some(value) = verbatim::typewriter(body) {
                        self.emit(value);
                    } else {
                        self.render(body, depth + 1)?;
                    }
                    next = tail;
                }
                "textbackslash" => self.emit(r#"\chars("\\")"#),
                "textbar" | "textless" | "textgreater" => {
                    self.emit(match cmd {
                        "textbar" => r#"\chars("|")"#,
                        "textless" => r#"\chars("<")"#,
                        _ => r#"\chars(">")"#,
                    });
                    next = t
                        .strip_prefix("{}")
                        .unwrap_or_else(|| jsclasses::after_control_word(t));
                }
                "textasciicircum" | "textasciitilde" | "textunderscore" => {
                    self.emit(match cmd {
                        "textasciicircum" => r#"\chars("^")"#,
                        "textasciitilde" => r#"\chars("~")"#,
                        _ => r#"\chars("_")"#,
                    });
                    next = t
                        .strip_prefix("{}")
                        .unwrap_or_else(|| jsclasses::after_control_word(t));
                }
                "textquotesingle" => self.text.push('\''),
                "tabularnewline" => self.paragraph(),
                "addlinespace" => next = skip_option(t),
                "multicolumn" if group(t).and_then(|p| group(p.1)).is_some() => {
                    next = group(group(t).unwrap().1).unwrap().1
                }
                "rule" if group(skip_option(t)).and_then(|p| group(p.1)).is_some() => {
                    let shift = option(t).map(|(n, _)| n);
                    let (w, t) = group(skip_option(t)).unwrap();
                    let (h, tail) = group(t).unwrap();
                    next = tail;
                    if let Some(rule) = self.slide_rule(w, h, shift) {
                        self.emit(rule);
                    } else if let Some(rule) = self
                        .layout
                        .horizontal_rule(w, h, [0; 3])
                        .filter(|_| !self.slides)
                    {
                        self.paragraph();
                        self.emit(rule);
                        self.paragraph();
                    } else {
                        self.notes.insert("罫線または支柱の寸法を確認".into());
                    }
                }
                _ if !self.macros.contains_key(cmd) && accent(cmd, t).is_some() => {
                    let (c, tail) = accent(cmd, t).unwrap();
                    self.text.push(c);
                    next = tail;
                }
                "nocite" if group(t).is_some() && !self.bib_keys.is_empty() => {
                    let (keys, tail) = group(t).unwrap();
                    let mut selected = vec![];
                    for key in keys.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if key == "*" {
                            selected.push(key.to_string());
                        } else if let Some(exact) = self.bib_keys.get(&key.to_ascii_lowercase()) {
                            selected.push(exact.as_deref().unwrap_or(key).to_owned());
                        } else {
                            self.unresolved(&format!("\\nocite{{{key}}}"));
                        }
                    }
                    if !selected.is_empty() {
                        self.emit(format!("\\nocite(\"{}\")", selected.join(",")));
                    }
                    next = tail;
                }
                "LaTeX" | "TeX" | "AmS" => {
                    self.text.push_str(if cmd == "AmS" { "AMS" } else { cmd });
                    next = t.strip_prefix("{}").unwrap_or(t);
                }
                "dots" | "ldots" => self.text.push('…'),
                " " | "space" if cmd == " " || !self.macros.contains_key(cmd) => {
                    if cmd == "space" {
                        next = jsclasses::after_control_word(t);
                    }
                    let before = &input[..input.len() - s.len()];
                    self.text.push(super::syntax::control_space(before, next));
                }
                "inst" if self.slides && group(t).is_some() => {
                    let (v, tail) = group(t).unwrap();
                    self.emit("(");
                    self.render(v, depth + 1)?;
                    self.text.push(')');
                    next = tail;
                }
                "IEEEauthorrefmark" if group(t).is_some() => {
                    let (v, t) = group(t).unwrap();
                    self.emit("(");
                    self.render(v, depth + 1)?;
                    self.text.push(')');
                    next = t;
                }
                "IEEEPARstart" if ams::groups::<2>(t).is_some() => {
                    let ([a, b], tail) = ams::groups(t).unwrap();
                    self.render(a, depth + 1)?;
                    self.render(b, depth + 1)?;
                    next = tail;
                }
                "IEEEpeerreviewmaketitle" | "IEEEdisplaynontitleabstractindextext" | "scshape" => {
                    self.notes.insert(format!("組版指定を確認: \\{cmd}"));
                }
                "appendices" => {
                    self.paragraph();
                    self.text.push_str(r"\section{Appendices}");
                    self.paragraph();
                }
                "vskip" | "hskip" if ams::kern(t).is_some() => {
                    let mut rest = ams::kern(t).unwrap();
                    for key in ["plus", "minus"] {
                        if let Some(t) = rest.trim_start().strip_prefix(key).and_then(ams::kern) {
                            rest = t;
                        }
                    }
                    next = rest;
                    if cmd == "vskip" {
                        self.paragraph()
                    } else {
                        self.text.push(' ');
                    }
                }
                "footnotemark" | "footnotetext"
                    if option(t).is_some_and(|(k, _)| k.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    let (n, tail) = option(t).unwrap();
                    if cmd == "footnotetext" {
                        self.paragraph();
                    }
                    self.text.push_str(&format!("〔{n}〕"));
                    next = tail;
                    self.notes.insert("脚注記号と脚注本文の対応を確認".into());
                }
                "paragraph" | "subparagraph"
                    if !self.slides && group(skip_option(t.trim_start_matches('*'))).is_some() =>
                {
                    // An included excerpt can suppress a redundant run-in
                    // title locally with \renewcommand{\paragraph}[1]{}.
                    if let Some((_, tail)) = group(t).filter(|_| {
                        self.macros
                            .get(cmd)
                            .is_some_and(|(n, v)| *n == 1 && v.is_empty())
                            && !self.defaults.contains_key(cmd)
                    }) {
                        s = tail;
                        continue;
                    }
                    let (body, tail) = group(skip_option(t.trim_start_matches('*'))).unwrap();
                    let top = cmd == "paragraph";
                    let mut after_bookmark = None;
                    let mark = self
                        .layout
                        .js
                        .as_ref()
                        .filter(|class| top && !class.xe && class.paragraph_mark != "■")
                        .map(|class| class.paragraph_mark.clone());
                    self.paragraph();
                    if let Some(mark) = &mark {
                        self.emit(r"\runin()");
                        self.paragraph();
                        self.emit(r"\strong[");
                        self.render_title(mark, depth + 1)?;
                    } else {
                        self.emit(&format!(r"\{cmd}_title"));
                        let mut args = Vec::new();
                        if t.starts_with('*') {
                            args.push("numbered=false".to_owned());
                        } else if let Some((short, _)) = option(t) {
                            if !short.contains([
                                '\\', '$', '%', '#', '~', '^', '&', '_', '{', '}', '\n', '\r',
                            ]) {
                                args.push(format!(
                                    r#"toc_title="{}""#,
                                    verbatim::quoted(short, false)
                                ));
                            } else {
                                self.notes
                                    .insert(format!("目次用の短い見出しを確認: \\{cmd}"));
                            }
                        }
                        if let Some((option, end)) = self.trailing_bookmark(tail, body) {
                            args.push(option);
                            after_bookmark = Some(end);
                        }
                        if !args.is_empty() {
                            self.emit(format!("({})", args.join(", ")));
                        }
                        self.emit("[");
                    }
                    self.render_title(body, depth + 1)?;
                    self.emit("]");
                    let tail = after_bookmark.unwrap_or(tail);
                    let tail = tail
                        .trim_start()
                        .strip_prefix(r"\label")
                        .and_then(group)
                        .and_then(|(key, rest)| self.page_anchor(key).then_some(rest))
                        .unwrap_or(tail);
                    if mark.is_some() {
                        self.text.push('　');
                    } else if tail
                        .trim_start()
                        .starts_with(|c: char| c.is_alphanumeric() && !jsclasses::japanese(c))
                    {
                        self.text.push(' ');
                    }
                    next = tail.trim_start();
                }
                _ if !self.macros.contains_key(cmd) && latin(cmd).is_some() => {
                    self.text.push(latin(cmd).unwrap());
                    next = t
                        .strip_prefix("{}")
                        .unwrap_or_else(|| jsclasses::after_control_word(t));
                }
                "caption"
                    if self.caption_env.is_some()
                        && let Some((caption, tail)) = t.strip_prefix('*').and_then(group) =>
                {
                    let name = if self.caption_env == Some(true) {
                        "tablecaption"
                    } else {
                        "figcaption"
                    };
                    self.paragraph();
                    self.emit(format!("\\{name}(numbered=false){{\n\n"));
                    self.render(caption.trim(), depth + 1)?;
                    self.paragraph();
                    self.emit("}");
                    self.paragraph();
                    next = tail;
                }
                "caption"
                    if self.caption_env.is_some()
                        && self.layout.js.is_none()
                        && !self.captions.live =>
                {
                    self.paragraph();
                    next = skip_option(t);
                    if let Some((key, caption, tail)) =
                        group(next).and_then(|(inner, after)| floats::split(inner, after))
                    {
                        if let Some((kind, number)) = self.captions.get(key) {
                            self.text.push_str(&format!("{kind} {number}: "));
                            self.render(caption.trim(), depth + 1)?;
                            self.paragraph();
                            self.notes.insert(
                                "図表の番号と参照は原稿順で固定。並べ替えた場合は番号を確認".into(),
                            );
                            next = tail;
                        }
                    }
                }
                "caption"
                    if self.caption_env.is_some()
                        && (self.layout.js.is_some() || self.captions.live)
                        && group(skip_option(t)).is_some() =>
                {
                    let (caption, tail) = group(skip_option(t)).unwrap();
                    next = self.caption(caption, tail, depth, false)?;
                }
                "stackon"
                    if self.layout.js.is_some()
                        && group(skip_option(t)).and_then(|p| group(p.1)).is_some() =>
                {
                    let (_, tail) = group(group(skip_option(t)).unwrap().1).unwrap();
                    let part = &t[..t.len() - tail.len()];
                    self.formula("$", &format!("\\stackon{part}"), "$")?;
                    next = tail;
                }
                "columnbreak" if self.balance_depth > 0 => {
                    self.paragraph();
                    self.emit(r"\column_break()");
                    self.paragraph();
                    next = skip_option(t);
                }
                "makebox" | "framebox" if let Some((spec, body, after)) = callout::text_box(t) => {
                    if cmd == "framebox" {
                        self.emit(r"\framed[");
                    }
                    self.emit(format!(r"\inline_box{spec}["));
                    self.render(body, depth + 1)?;
                    self.emit("]");
                    if cmd == "framebox" {
                        self.emit("]");
                    }
                    next = after;
                }
                "fbox"
                    if (!self.slides
                        || self.layout.theme.as_ref().is_some_and(|t| t.talk || t.flow))
                        && let Some((body, after)) = group(t)
                        && !body.is_empty()
                        && !body.contains("\n\n")
                        && !body.contains(r"\begin")
                        && !body.contains(r"\par")
                        && !body.contains(r"\\")
                        && !body.contains(r"\[")
                        && !body.contains("$$") =>
                {
                    self.emit(r"\framed[");
                    self.render_title(body, depth + 1)?;
                    self.emit("]");
                    next = after;
                }
                "underline" | "uline" | "uuline" | "uwave" | "sout"
                    if self.layout.js.is_some() && group(t).is_some() =>
                {
                    let (v, tail) = group(t).unwrap();
                    let tag = match cmd {
                        "uuline" => "double_underline",
                        "uwave" => "wavy_underline",
                        "sout" => "strike",
                        _ => "underline",
                    };
                    self.emit(format!("\\{tag}["));
                    self.render(v, depth + 1)?;
                    self.emit("]");
                    next = tail;
                }
                "centering"
                    if self.stock_deck()
                        && let Some((body, tail)) = cover::centered_line(t) =>
                {
                    self.paragraph();
                    self.emit(r"\centerline[");
                    self.render(body, depth + 1)?;
                    self.emit("]");
                    self.paragraph();
                    next = tail;
                }
                "centerline"
                    if self.slides
                        && (self.layout.screen.classic || self.layout.flowing)
                        && group(t).is_some() =>
                {
                    let (body, tail) = group(t).unwrap();
                    self.paragraph();
                    self.emit(r"\centerline[");
                    self.render(body, depth + 1)?;
                    self.emit("]");
                    self.paragraph();
                    next = tail;
                }
                "textsc"
                | "centerline"
                | "uline"
                | "uuline"
                | "uwave"
                | "IEEEraisesectionheading"
                | "preprint"
                | "collaboration"
                | "IEEEmembership"
                | "lowercase"
                | "MakeLowercase"
                | "IEEEtitleabstractindextext"
                | "IEEEauthorblockN"
                | "IEEEauthorblockA"
                | "affiliation"
                | "altaffiliation"
                | "homepage"
                | "thanks"
                | "address"
                | "curraddr"
                | "email"
                | "keywords"
                | "dedicatory"
                | "textup"
                | "textbf"
                | "shortstack"
                | "textit"
                | "textsf"
                | "textrm"
                | "textnormal"
                | "emph"
                | "alert"
                | "underline"
                | "mbox"
                | "fbox"
                | "url"
                | "path"
                | "structure"
                | "footnote"
                | "paragraph"
                | "subparagraph"
                | "caption" => {
                    next = skip_option(overlay(t).1);
                    if matches!(cmd, "paragraph" | "subparagraph" | "caption") {
                        self.paragraph();
                    }
                    if let Some((body, tail)) = group(next) {
                        if cmd == "thanks"
                            && !self.slides
                            && self.layout.js.is_some()
                            && inline_thanks(body)
                        {
                            self.emit(r"\thanks[");
                            self.render(body, depth + 1)?;
                            self.emit("]");
                            s = tail;
                            continue;
                        }
                        if cmd == "footnote" && !self.slides && self.layout.custom_head {
                            if let Some(note) = layout::note(body) {
                                self.emit(note);
                                self.notes.insert(
                                    "脚注の書体を統一し、短い上付き数字を文字に変換".into(),
                                );
                                s = tail;
                                continue;
                            }
                        }
                        if cmd == "footnote"
                            && !self.slides
                            && !body.trim().is_empty()
                            && !body.contains("\n\n")
                            && ![r"\begin", r"\footnote{", r"\footnote[", r"\[", "$$"]
                                .iter()
                                .any(|s| body.contains(s))
                        {
                            let number = match option(t) {
                                Some((s, _)) => s.trim().parse::<u32>().ok().filter(|n| *n > 0),
                                None => Some(0),
                            };
                            if let Some(number) = number {
                                self.emit(if number == 0 {
                                    r"\footnote[".to_owned()
                                } else {
                                    format!(r"\footnote(number={number})[")
                                });
                                self.render(body.trim(), depth + 1)?;
                                self.emit("]");
                                s = tail;
                                continue;
                            }
                        }
                        let bold = matches!(
                            cmd,
                            "textbf"
                                | "alert"
                                | "emph"
                                | "structure"
                                | "paragraph"
                                | "subparagraph"
                        ) && !body.contains("\n\n")
                            && !body.replace(r"\\", "").contains(r"\[")
                            && !body.contains(r"\pause")
                            && !body.contains(r"\only")
                            && !body.contains(r"\uncover");
                        let emphasis = bold && cmd == "emph"
                            || cmd == "textit" && !body.contains(['\n', '\r']);
                        let article = self.layout.js.is_some() || self.layout.ams.is_some();
                        let italic = emphasis
                            && (article
                                || self.stock_deck()
                                || self.slides && self.layout.styled_frame()
                                || self.talkstyle && self.layout.theme.is_some());
                        let emphasis_ink = if italic && cmd == "emph" && self.slides {
                            self.slide_emphasis_color()
                        } else {
                            None
                        };
                        let sans = cmd == "textsf" && article && !body.contains("\n\n");
                        let proof_heading = self.statements.proof_heading_depth == Some(depth);
                        let face = if italic && cmd == "emph" && article {
                            Some(r"\emph[")
                        } else if italic {
                            Some(r"\textit[")
                        } else if sans {
                            Some(r"\sans_serif[")
                        } else if matches!(cmd, "textnormal" | "textup")
                            && (proof_heading || article)
                            && !body.contains("\n\n")
                        {
                            // Only a proof heading's default face allows
                            // \textup to reset the family and weight too.
                            Some(if cmd == "textup" && !proof_heading {
                                r"\textup["
                            } else {
                                r"\textnormal["
                            })
                        } else if bold {
                            Some(r"\strong[")
                        } else {
                            None
                        };
                        if matches!(cmd, "footnote" | "thanks") {
                            self.text.push('（');
                        }
                        if let Some(face) = face {
                            // A TeX face can cross an explicit line break.
                            // A Yumark inline command ends with its paragraph.
                            let mut lines = body;
                            loop {
                                let (line, more) = metadata_row(lines);
                                if !line.is_empty() {
                                    if let Some([r, g, b]) = emphasis_ink {
                                        self.emit(format!("\\textcolor({r},{g},{b})["));
                                    }
                                    self.emit(face);
                                    self.render(line, depth + 1)?;
                                    self.emit("]");
                                    if emphasis_ink.is_some() {
                                        self.emit("]");
                                    }
                                }
                                let Some(rest) = more else { break };
                                self.paragraph();
                                let rest = rest.trim_start_matches('*');
                                if let Some((length, after)) = option(rest) {
                                    self.vertical_space(length);
                                    lines = after;
                                } else {
                                    lines = rest;
                                }
                            }
                        } else if matches!(cmd, "shortstack" | "thanks") {
                            self.render(&body.replace(r"\\", "　"), depth + 1)?;
                            if cmd == "shortstack" || body.contains(r"\\") {
                                self.notes.insert(format!("{cmd} の改行を空きに変換"));
                            }
                        } else {
                            self.render(body, depth + 1)?;
                        }
                        if matches!(cmd, "footnote" | "thanks") {
                            self.text.push('）');
                        }
                        next = tail;
                    }
                }
                "bibitem" if group(skip_option(t)).is_some() => {
                    let (key, tail) = group(skip_option(t)).unwrap();
                    self.paragraph();
                    if self.manual_work(key) {
                        next = tail.trim_start();
                    } else {
                        self.text.push_str(&format!("〔{key}〕 "));
                        next = tail;
                    }
                }
                "phantomsection" if t.trim_start().starts_with(r"\label") => {
                    let (_, a) = command(t.trim_start()).unwrap();
                    if let Some((key, tail)) = group(a) {
                        if let Some((title, after)) = tail
                            .trim_start()
                            .strip_prefix(r"\pdfbookmark")
                            .and_then(|s| group(skip_option(s)))
                        {
                            next = group(after).map_or(after, |p| p.1);
                            if self.manual.active()
                                && next.trim_start().starts_with(r"\begin{thebibliography}")
                            {
                                self.bib_heading = Some((title.to_owned(), key.to_owned()));
                                if following_heading.is_some() {
                                    self.paragraph();
                                    self.emit(r"\newpage()");
                                    self.paragraph();
                                }
                            } else if let Some((mark, rest)) =
                                layout::repeated_bookmark(title, next).filter(|_| {
                                    self.layout.js.is_some()
                                        && (self.layout.custom_head || self.layout.has_line())
                                        && following_heading.is_some()
                                })
                            {
                                self.paragraph();
                                self.emit(format!("\\unlisted(\"{mark}\"){{\n\n"));
                                self.heading("section", title, Some(key), depth, true)?;
                                self.emit("}");
                                self.paragraph();
                                next = rest;
                            } else {
                                self.heading(
                                    "section",
                                    title,
                                    Some(key),
                                    depth,
                                    following_heading.is_some(),
                                )?;
                            }
                        } else if self.page_anchor(key) {
                            next = tail;
                            // Several labels can deliberately share one
                            // phantom section, including inside a macro.
                            while let Some((alias, after)) =
                                next.trim_start().strip_prefix(r"\label").and_then(group)
                            {
                                if !self.page_anchor(alias) {
                                    break;
                                }
                                next = after;
                            }
                        }
                    }
                }
                "breakline" if self.layout.has_line() => {
                    self.paragraph();
                    self.emit(r"\breakline()");
                    self.paragraph();
                }
                "clearpage" | "cleardoublepage"
                    if self.layout.ams.is_some()
                        || self.layout.js.as_ref().is_some_and(|js| js.columns) =>
                {
                    self.paragraph();
                    self.emit(r#"\clearpage()"#);
                    self.paragraph();
                }
                "clearpage" | "newpage" | "cleardoublepage"
                    if self.layout.js.is_some()
                        || self.layout.ams.is_some()
                        || self.captions.live =>
                {
                    self.paragraph();
                    self.emit(r"\newpage()");
                    self.paragraph();
                }
                "pagebreak" if !self.macros.contains_key(cmd) && !self.slides => {
                    let (priority, tail) = option(t).unwrap_or(("4", t));
                    match priority.trim() {
                        "4" if self.layout.js.is_some() || self.layout.ams.is_some() => {
                            self.paragraph();
                            self.emit(r"\newpage()");
                            self.paragraph();
                        }
                        "4" => {
                            self.paragraph();
                            self.notes.insert("改ページ位置を確認".into());
                        }
                        "0" | "1" | "2" | "3" => {
                            self.notes
                                .insert("任意の改ページ位置は組版時に再計算".into());
                        }
                        _ => {
                            self.unresolved(&s[..s.len() - tail.len()]);
                        }
                    }
                    next = jsclasses::after_control_word(tail);
                }
                "noindent" if self.layout.js.is_some() || self.layout.ams.is_some() => {
                    next = jsclasses::after_control_word(t);
                    // The rule consumes this \noindent. Carrying it to
                    // the next text paragraph changes its measure.
                    let rule =
                        self.layout.js.is_some() && matches!(command(next), Some(("hrule", _)));
                    if !rule && self.before_text() {
                        self.paragraph();
                        self.emit(r"\noindent()");
                        self.paragraph();
                    }
                }
                "appendix" if self.slides => {
                    self.layout.screen.appendix.get_or_insert(self.frame_number);
                    if let Some(theme) = self.layout.theme.as_mut() {
                        theme.appendix.get_or_insert(self.frame_number);
                    }
                    self.paragraph();
                }
                "smallskip" | "medskip" | "bigskip"
                    if self.slides && self.layout.styled_frame() =>
                {
                    let before = &input[..input.len() - s.len()];
                    let prior = before.trim_end().trim_end_matches('}').trim_end();
                    if !prior.is_empty()
                        && !prior.ends_with(r"\par")
                        && !before.trim_end().ends_with(r"\end{equation*}")
                        && !after_paragraph(before)
                        && !self.text.trim_end().is_empty()
                        && !after_paragraph(&self.text)
                        && jsclasses::continues_text(t)
                    {
                        // LaTeX's named skips use \vspace. In horizontal
                        // mode this is a \vadjust, not a paragraph break.
                        let pt = match cmd {
                            "smallskip" => 3,
                            "medskip" => 6,
                            _ => 12,
                        };
                        self.emit(format!(r"\after_line({pt}.0)"));
                        next = jsclasses::after_control_word(t);
                    } else {
                        // In a column, an explicit paragraph before the
                        // skip keeps the next graphic off the heading's
                        // line and out of the column's reference height.
                        if self.picture_width.is_some() && after_paragraph(before) {
                            self.display_paragraph();
                        }
                        self.paragraph();
                        self.emit(format!(r"\{cmd}()"));
                        self.paragraph();
                    }
                }
                "smallskip" | "medskip" | "bigskip" if self.layout.js.is_some() => {
                    self.paragraph();
                    self.emit(format!("\\{cmd}()"));
                    self.paragraph();
                }
                "appendix" if !self.slides => {
                    self.paragraph();
                    let level = if self.chapters {
                        "chapter"
                    } else if self.layout.js.as_ref().is_some_and(|js| !js.english) {
                        "ja"
                    } else {
                        "section"
                    };
                    let option = if level != "ja" {
                        ""
                    } else if let Some(rest) = statements::appendix_heading_settings(t) {
                        next = rest;
                        "heading_only=true, "
                    } else if self.statements.heading_appendix() {
                        "heading_only=true, "
                    } else if self.statements.short_appendix(t) {
                        "short=true, "
                    } else {
                        ""
                    };
                    self.emit(format!(r#"\appendix({option}"{level}")"#));
                    self.paragraph();
                }
                "\\" if (!self.slides || self.stock_deck() && self.picture_width.is_some())
                    && !self.ams_manual
                    && !self.centered
                    && self.lists.is_empty()
                    && !self.text.trim_end().is_empty()
                    && !after_paragraph(&self.text)
                    && spaced_break(t, self.slides).is_some() =>
                {
                    let (code, tail) = spaced_break(t, self.slides).unwrap();
                    self.text
                        .truncate(self.text.trim_end_matches([' ', '\t', '\r', '\n']).len());
                    self.emit(code);
                    next = jsclasses::after_control_word(tail);
                }
                "\\" | "newline" | "linebreak"
                    if (!self.slides
                        || (depth == 0
                            && cmd != "linebreak"
                            && self.layout.styled_frame()
                            && self.slide_lists.is_empty()
                            && self.inside_frame()))
                        && !self.ams_manual
                        && !self.centered
                        && self.lists.is_empty()
                        && !self.text.trim_end().is_empty()
                        && !after_paragraph(&self.text)
                        && (cmd == "newline" || !t.trim_start().starts_with(['*', '[']))
                        && jsclasses::continues_text(t) =>
                {
                    // Distinguish an authored break from a soft source wrap.
                    // It stays in the same paragraph in both projections.
                    let end = self.text.trim_end_matches([' ', '\t', '\r', '\n']).len();
                    self.text.truncate(end);
                    self.emit(r"\newline()");
                    next = jsclasses::after_control_word(t);
                }
                "linebreak" if option(t).is_some() => {
                    let (priority, tail) = option(t).unwrap();
                    // Lower priorities are discretionary. Do not print
                    // the bracketed number as part of the author's prose.
                    if priority.trim() == "4" {
                        if !self.slides && jsclasses::continues_text(tail) {
                            self.emit(r"\newline()");
                        } else {
                            self.paragraph();
                        }
                        next = jsclasses::after_control_word(tail);
                    } else {
                        if !self.slides && !tail.starts_with(char::is_whitespace) {
                            self.emit(r"\allowbreak()");
                        }
                        next = tail;
                    }
                }
                "par" | "clearpage" | "newpage" | "cleardoublepage" | "linebreak" | "newline"
                | "medskip" | "smallskip" | "bigskip" | "vfill" | "appendix" | "breakline" => {
                    self.paragraph()
                }
                "\\" => {
                    self.paragraph();
                    let t = t.strip_prefix('*').unwrap_or(t);
                    if let Some((v, tail)) = option(t) {
                        self.vertical_space(v);
                        next = tail;
                    } else {
                        next = t;
                    }
                }
                "begingroup" => {
                    ensure!(groups.len() < 256, "TeX のグループが深すぎます");
                    groups.push((
                        self.table.clone(),
                        self.body_face,
                        self.listing_defaults.clone(),
                    ));
                    self.scopes.push(BTreeMap::new());
                    // The newline after this control word is not a
                    // second end-of-line when the group is on its own line.
                    next = jsclasses::after_control_word(t);
                }
                "endgroup" => {
                    if let Some((table, face, listings)) = groups.pop() {
                        self.restore_bindings();
                        self.table = table;
                        self.listing_defaults = listings;
                        if self.body_face != face {
                            // A text paragraph still open at \endgroup is
                            // broken at the restored baseline skip, just
                            // as for { ... } with a size declaration.
                            let before = &input[..input.len() - s.len()];
                            let size = |n| if n == 0 { 10 } else { n };
                            if self.layout.js.is_some()
                                && size(self.body_face.0) != size(face.0)
                                && !after_paragraph(before)
                                && !self.text.ends_with("\n\n")
                                && !self.text.trim_end().is_empty()
                            {
                                let n = size(face.0);
                                self.paragraph();
                                self.emit(format!(r"\end_size({n})"));
                            }
                            self.set_body_face(face);
                        }
                    }
                }
                "centering" | "raggedleft" | "raggedright"
                    if self.picture_width.is_some()
                        || (self.slides
                            && self.layout.measured_frame()
                            && (t.trim_start().starts_with(r"\includegraphics")
                                || self.layout.screen.classic
                                    && (t.trim_start().starts_with(r"\begin{tikzpicture}")
                                        || diagram::before_panel(t)))) =>
                {
                    self.table.centered = cmd == "centering";
                    self.paragraph();
                    self.emit(match cmd {
                        "centering" => r"\centering()",
                        "raggedleft" => r"\raggedleft()",
                        _ => r"\flush_left()",
                    });
                    self.paragraph();
                    next = jsclasses::after_control_word(t);
                }
                "centering" => self.table.centered = true,
                "bfseries" | "normalfont" | "gtfamily" | "sffamily" | "itshape" | "rmfamily"
                | "noindent" | "selectfont" | "nobreak" | "raggedright" | "raggedleft"
                | "protect" | "midrule" | "bottomrule" | "toprule" | "hline" | "phantomsection"
                | "printbibliography" => {}
                "allowbreak" | "quad" | "qquad" | "enspace" | "thinspace" | "medspace"
                | "thickspace" => {
                    self.emit(format!(r"\{cmd}()"));
                    next = jsclasses::after_control_word(t);
                }
                // Control symbols do not swallow the following interword space.
                "," => self.emit(r"\thinspace()"),
                ":" | ">" => self.emit(r"\medspace()"),
                ";" => self.emit(r"\thickspace()"),
                "S" | "textsection" => {
                    self.emit(r"\section_sign;");
                    next = jsclasses::after_control_word(t);
                }
                "enlargethispage" if group(t.trim_start_matches('*')).is_some() => {
                    let (size, after) = group(t.trim_start_matches('*')).unwrap();
                    next = after;
                    self.adjust_page(t.starts_with('*'), size);
                }
                "goodbreak" => self.paragraph(),
                "ndash" => self.text.push('–'),
                "LaTeXe" => self.text.push_str("LaTeX2ε"),
                "AA" => self.text.push('Å'),
                "aa" => self.text.push('å'),
                "spx" if self.ams_manual && group(t).is_some() => {
                    let (v, tail) = group(t).unwrap();
                    self.text.push('⇒');
                    self.render(v, depth + 1)?;
                    self.text.push('⇐');
                    next = tail;
                }
                "errexa" | "errexpl" if self.ams_manual => self.paragraph(),
                "relax" | "ignorespaces" | "@" => (),
                "ctagsplit@true" | "ctagsplit@false" => {
                    self.paragraph();
                    self.notes.insert("分割式の番号位置を確認".into());
                }
                "delimiterfactor" | "penalty"
                    if t.trim_start().starts_with(|c: char| c.is_ascii_digit()) =>
                {
                    next = t
                        .trim_start()
                        .trim_start_matches(|c: char| c.is_ascii_digit());
                    self.paragraph();
                    self.notes.insert(format!("組版指定を省略: \\{cmd}"));
                }
                "thesection" | "thesubsection" | "makeatletter" | "makeatother" => {
                    self.notes.insert(format!("番号・書式を確認: \\{cmd}"));
                }
                "parbox" if group(skip_option(t)).is_some() => {
                    next = group(skip_option(t)).unwrap().1
                }
                "includegraphics" if group(skip_option(t)).is_some() => {
                    let (path, after) = group(skip_option(t)).unwrap();
                    next = after;
                    let original = &s[..s.len() - next.len()];
                    let resolved =
                        self.resource_path(path)
                            .filter(|name| name != path)
                            .map(|name| {
                                format!(
                                    "{}{{{name}}}",
                                    &original[..original.len() - path.len() - 2]
                                )
                            });
                    let raw = resolved.as_deref().unwrap_or(original);
                    if let Some(name) = self
                        .images
                        .get(raw)
                        .filter(|_| !self.slides || self.layout.measured_frame())
                        .cloned()
                    {
                        self.placed_images.insert(name.clone());
                        let options = option(t).map_or("", |p| p.0);
                        let args = self.graphic_args(options, &name);
                        self.paragraph();
                        self.emit(format!(r"\graphic({})", args.join(", ")));
                        self.paragraph();
                    } else if let Some(name) = self
                        .images
                        .get(raw)
                        .filter(|_| self.slides && !self.attached)
                    {
                        self.placed_images.insert(name.clone());
                        self.notes.insert(format!(
                            "スライド下部に画像を配置。本文との重なりを確認: {name}"
                        ));
                        let ruled = self
                            .layout
                            .theme
                            .as_ref()
                            .is_some_and(|t| t.rules.is_some());
                        let (x, y, width, height) = self
                            .layout
                            .screen
                            .image_box(option(t).map_or("", |p| p.0), ruled);
                        let image = format!(
                            "\\place(x={x},y={y},width={width},height={height},wrap=false){{\n\n\\image(\"{name}\")\n\n}}"
                        );
                        self.paragraph();
                        self.emit(image);
                        self.paragraph();
                        self.attached = true;
                    } else {
                        self.unresolved(raw);
                    }
                }
                "strut" | "ttfamily" => {
                    self.notes.insert(format!("文字組みを確認: \\{cmd}"));
                }
                "dotfill" | "hrulefill" => {
                    self.emit(if cmd == "dotfill" {
                        r"\dotfill()"
                    } else {
                        r"\rulefill()"
                    });
                    next = jsclasses::after_control_word(t);
                }
                "hfill"
                    if self.talkstyle
                        || self.layout.js.is_some()
                        || self.layout.flowing
                        || self.slides && self.layout.screen.classic =>
                {
                    self.emit(r"\hfill()");
                    next = jsclasses::after_control_word(t);
                }
                "\r" | "\n" | "\t" => {
                    self.text.push('\u{a0}');
                    if cmd == "\r" {
                        next = t.strip_prefix('\n').unwrap_or(t);
                    }
                }
                "hfill" | "and" => self.text.push('　'),
                "_" | "%" => self.emit(cmd),
                "$" => self.emit(r"\$"),
                "&" | "#" | "{" | "}" => self.emit(format!(r#"\chars("{cmd}")"#)),
                "today" => {
                    self.emit(r"\today()");
                    self.notes.insert("日付は変換時点の表示に固定".into());
                    next = jsclasses::after_control_word(t);
                }
                "label"
                    if group(t)
                        .is_some_and(|(key, _)| self.crossrefs.aliases.contains_key(key)) =>
                {
                    next = group(t).unwrap().1;
                }
                "label" | "ref" | "autoref"
                    if !self.captions.live
                        && group(t).is_some_and(|p| self.captions.get(p.0).is_some()) =>
                {
                    let (key, tail) = group(t).unwrap();
                    let (kind, number) = self.captions.get(key).unwrap();
                    if cmd != "ref" {
                        self.text.push_str(kind);
                        self.text.push(' ');
                    }
                    self.text.push_str(number);
                    if cmd == "label" {
                        self.text.push('　');
                    }
                    self.notes.insert(
                        "図表の番号と参照は原稿順で固定。並べ替えた場合は番号を確認".into(),
                    );
                    next = tail;
                }
                "label"
                    if group(t).is_some_and(|(key, _)| {
                        (self.layout.js.is_some()
                            && (self.crossrefs.prose_labels.contains(key)
                                || self.expanded_key(key).is_some())
                            || self.captions.live && self.crossrefs.inline_labels.contains(key))
                            && self.page_anchor(key)
                    }) =>
                {
                    next = group(t).unwrap().1;
                    self.notes.insert("本文中の独立したラベルをページ参照の位置として保持。番号参照は対応先を確認".into());
                }
                "ref" | "eqref" | "autoref" | "pageref"
                    if group(t.trim_start_matches('*')).is_some() =>
                {
                    let (key, tail) = group(t.trim_start_matches('*')).unwrap();
                    if self.external_ref(key, cmd == "eqref", cmd == "pageref") {
                        s = tail;
                        continue;
                    }
                    if t.starts_with('*') && cmd == "pageref" {
                        self.reference_marker(key, Some(r"\page_number"));
                        s = tail;
                        continue;
                    }
                    if (!self.slides && matches!(cmd, "ref" | "eqref"))
                        || (cmd == "ref" && t.starts_with('*'))
                    {
                        self.emit(if cmd == "eqref" {
                            r"\paren_ref"
                        } else if t.starts_with('*') {
                            r"\plain_ref"
                        } else {
                            r"\number_ref"
                        });
                    }
                    if cmd == "autoref" || (cmd == "eqref" && self.slides) {
                        let key = self.crossrefs.aliases.get(key).map_or(key, String::as_str);
                        self.text.push_str(&format!("\\{cmd}{{{key}}}"));
                    } else {
                        self.reference(key, cmd == "pageref");
                    }
                    next = tail;
                }
                _ if self.layout.js.is_some()
                    && font(cmd).is_some()
                    && (depth == 0
                        && (self.text[self.preamble_end..].trim().is_empty()
                            || self.text.trim_end_matches([' ', '\t']).ends_with("\n\n"))
                        || t.trim_start().starts_with(r"\setlength")
                        || t.trim_start_matches([' ', '\t', '\r']).starts_with('\n')) =>
                {
                    let size = font(cmd).unwrap();
                    if let Some(prior) = input[..input.len() - s.len()]
                        .trim_end()
                        .strip_suffix(r"\begingroup")
                    {
                        // If the group starts before \par, the previous
                        // line adopts this size's leading and xkanjiskip.
                        if !after_paragraph(prior)
                            && !self.text[self.preamble_end..].trim().is_empty()
                            && !self.text.trim_end_matches([' ', '\t']).ends_with("\n\n")
                        {
                            self.paragraph();
                            self.emit(format!(r"\end_size({size})"));
                        }
                    }
                    self.set_body_face((size, self.body_face.1));
                    next = jsclasses::after_control_word(t);
                }
                _ if font(cmd).is_some() => {
                    if self.slides {
                        self.slide_spacing.select(cmd);
                        self.text.push_str(&s[..s.len() - t.len()]);
                        self.text.push(' ');
                    } else {
                        let (scope, rest) = slide_spacing::point_scope(t);
                        let text = scope.trim();
                        // A declaration after text on the same TeX paragraph
                        // first changes that line. Do not force a new paragraph
                        // merely because the scope includes a later display.
                        let in_line = depth == 0
                            && self.layout.js.as_ref().is_some_and(|j| !j.xe)
                            && !self.text[self.preamble_end..].trim().is_empty()
                            && !after_paragraph(&self.text)
                            && text
                                .lines()
                                .next()
                                .is_some_and(|v| !v.is_empty() && display_edges(v).is_none());
                        if !in_line
                            && !text.is_empty()
                            && !text.starts_with(r"\resizebox")
                            && (display_edges(text).is_some()
                                || command(rest)
                                    .is_some_and(|(k, _)| font(k).is_some() || k == "fontsize")
                                || text.starts_with('{')
                                    && group(text).is_some_and(|(_, t)| t.trim().is_empty()))
                        {
                            self.render(&format!(r"{{\{cmd} {text}}}"), depth + 1)?;
                            s = rest;
                            continue;
                        }
                        let tail = t.trim_start();
                        let end = ["\n", r"\end{document}"]
                            .iter()
                            .filter_map(|p| tail.find(p))
                            .min()
                            .unwrap_or(tail.len());
                        let text = &tail[..end];
                        if !text.is_empty()
                            && !self.breaks_phrase(text)
                            && ![r"\end", r"\\", r"\section", "$$"]
                                .iter()
                                .any(|p| text.contains(p))
                        {
                            let size = font(cmd).unwrap();
                            let rest = &tail[end..];
                            let following = rest.trim_start();
                            let persist = depth == 0
                                && self.layout.js.as_ref().is_some_and(|js| !js.xe)
                                && (jsclasses::new_paragraph(rest)
                                    || math(following).is_some_and(|(l, _, _, _)| {
                                        !matches!(l, "$" | r"\(" | r"\begin{math}")
                                    }));
                            if persist
                                && self
                                    .text
                                    .strip_suffix('\n')
                                    .and_then(|t| t.chars().next_back())
                                    .is_some_and(jsclasses::japanese)
                            {
                                self.text.pop();
                            }
                            self.emit(format!("{}[", type_size(size)));
                            self.render(text, depth + 1)?;
                            self.emit("]");
                            if persist {
                                self.set_body_face((size, self.body_face.1));
                            }
                            next = rest;
                        } else {
                            self.notes.insert(format!("本文の文字サイズ: \\{cmd}"));
                        }
                    }
                }
                _ if self.macros.contains_key(cmd) || self.aliases.contains_key(cmd) => {
                    let alias = self.aliases.get(cmd).cloned();
                    let name = alias
                        .as_deref()
                        .filter(|k| self.macros.contains_key(*k))
                        .unwrap_or(cmd);
                    let read = if self.macros.contains_key(name)
                        && self.expanding.insert(name.to_owned())
                    {
                        let result = self.wrapper(name, t, depth);
                        self.expanding.remove(name);
                        result?
                    } else if let Some((choice, rest)) = self.selected_argument(name, t) {
                        // A nested selector consumes its own arguments. Its
                        // declaration is a projection, so evaluating just the
                        // chosen argument cannot recurse into the declaration.
                        self.render(choice, depth + 1)?;
                        Some(rest)
                    } else {
                        None
                    };
                    if let Some(tail) = read {
                        next = tail;
                    } else {
                        if self.defaults.contains_key(name) {
                            next = skip_option(next);
                        }
                        for _ in usize::from(self.defaults.contains_key(name))
                            ..self.macros.get(name).map_or(0, |v| v.0.min(9))
                        {
                            if let Some((_, tail)) = group(next) {
                                next = tail;
                            } else {
                                break;
                            }
                        }
                        self.text.push_str(&s[..s.len() - next.len()]);
                    }
                }
                _ if self.missing_inputs
                    && cmd.len() > 1
                    && cmd.as_bytes()[0].is_ascii_uppercase() =>
                {
                    // Keep the invocation in the review map, including any
                    // empty delimiter group. Never fabricate measured values.
                    let end = group(t).filter(|(v, _)| v.is_empty()).map_or(t, |(_, u)| u);
                    self.unresolved(&s[..s.len() - end.len()]);
                    next = end;
                }
                _ => {
                    if let Some((label, tail)) = self.source_locator(cmd, t) {
                        self.notes.insert(format!(
                            "出典の表示名だけを使用（定義不明のため装飾・リンクを確認）: {}",
                            &s[..s.len() - tail.len()]
                        ));
                        self.render(label, depth + 1)?;
                        next = tail;
                    } else {
                        let after = group(skip_option(t)).map_or(t, |p| p.1);
                        self.text.push_str(&s[..s.len() - after.len()]);
                        next = after;
                    }
                }
            }
            s = next;
        }
        self.picture = outer_picture;
        self.table = outer_table;
        self.listing_defaults = outer_listings;
        while self.scopes.len() > inherited_scopes {
            self.restore_bindings();
        }
        Ok(())
    }
    // Forward only a plain label. The other Beamer frame options are
    // translated separately into layout, overlays, and the title.
    fn frame_label(&mut self, input: &str) {
        if let Some((options, _)) = option(input) {
            for option in options.split(',') {
                if let Some((name, value)) = option.split_once('=') {
                    let key = value.trim();
                    if name.trim() == "label"
                        && !key.is_empty()
                        && key.len() <= 180
                        && key
                            .chars()
                            .all(|c| c.is_alphanumeric() || ":._-+".contains(c))
                    {
                        self.text.push_str(&format!("[label={key}]"));
                        break;
                    }
                }
            }
        }
    }

    fn inside_frame(&self) -> bool {
        self.text.rfind(r"\begin{frame}") > self.text.rfind(r"\end{frame}")
    }
    fn record_frame(&mut self, tail: &str) {
        let frame = paper::Frame::read(tail);
        self.layout.flowing = frame.fraction.is_some();
        if self.layout.measured_frame() {
            self.layout.frames.insert(self.frame_number, frame);
        }
    }
    fn start_frame(&mut self) {
        self.layout.flowing = false;
        let skip = self.layout.theme.as_ref().map_or(0, theme::Theme::parskip);
        self.slide_spacing = slide_spacing::Spacing::new(self.layout.screen.size, skip);
        self.frame_number += 1;
        self.attached = false;
        self.overlay_step = 1;
        self.relative_step = 1;
    }
    // Several list items and onslide blocks may share one reveal.
    // Yumark can accumulate content, but cannot hide earlier items again.
    fn reveal(&mut self, spec: &str) {
        if spec.is_empty() {
            return;
        }
        let first = spec.split('-').next().unwrap_or("").trim();
        let start = match first {
            "+" => {
                let next = self.relative_step;
                self.relative_step += 1;
                next
            }
            "." => self.relative_step.saturating_sub(1),
            "" => 1,
            n => match n.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    self.notes
                        .insert("複雑なオーバーレイは段階表示を確認".into());
                    return;
                }
            },
        };
        if !spec.ends_with('-')
            || start < self.overlay_step
            || start > self.overlay_step.saturating_add(1)
        {
            self.notes
                .insert("複雑なオーバーレイは段階表示を確認".into());
        }
        if start > self.overlay_step {
            self.pause();
            self.overlay_step = start;
        }
    }
    fn pause(&mut self) {
        self.overlay_step = self.overlay_step.saturating_add(1);
        self.relative_step = self.relative_step.max(self.overlay_step);
        self.paragraph();
        self.emit(r"\pause()");
        self.paragraph();
    }
}

fn is_page_break(cmd: &str) -> bool {
    matches!(cmd, "clearpage" | "newpage" | "cleardoublepage")
}

// Match the definition, not a manuscript name. The arguments of a heading,
// navigation link or coloured box can themselves contain formulae.
impl Document {
    /// Keep the author's index command when possible. A locally redefined
    /// layout keeps a separate alias instead of changing earlier entries.
    fn index_style(&mut self, cmd: &str, style: String) -> String {
        let familiar = cmd.len() <= 64
            && cmd.starts_with(|c: char| c.is_ascii_lowercase())
            && cmd.bytes().all(|b| b.is_ascii_alphabetic())
            && !matches!(
                cmd,
                "entry" | "row" | "item" | "index" | "formula" | "symbol"
            )
            && ["idx", "entry", "item", "row", "index", "formula", "symbol"]
                .iter()
                .any(|s| cmd.to_ascii_lowercase().contains(s));
        let base = if familiar {
            cmd
        } else if style.starts_with("formula_entry") {
            "formulaitem"
        } else {
            "indexitem"
        };
        let mut name = base.to_string();
        let mut count = 1;
        while self.local_styles.get(&name).is_some_and(|s| *s != style)
            || self.stacks.values().any(|old| old == &name)
            || self.aliases.contains_key(&name)
            || name != cmd && self.macros.contains_key(&name)
        {
            count += 1;
            name = format!("{base}{count}");
        }
        self.local_styles.insert(name.clone(), style);
        format!("\\{name}")
    }

    fn index_separator(&mut self, fields: bool) {
        if fields {
            self.emit("][");
        } else {
            self.text.push('　');
        }
    }

    // Preserve a single link around the complete caption. A starred
    // reference inside it supplies the live digits without a nested link.
    fn styled_number_link(&mut self, body: &str, key: &str) -> Result<bool> {
        if self.layout.js.is_none() && self.layout.ams.is_none() {
            return Ok(false);
        }
        let Some((caption, "")) = body.trim().strip_prefix(r"\hyperref[#1]").and_then(group) else {
            return Ok(false);
        };
        let page = match caption {
            r"\textsf{p.\pageref*{#1}}" => true,
            r"\textsf{(\ref*{#1})}" => false,
            _ => return Ok(false),
        };
        self.field_link(body, caption, key, caption, |doc| {
            doc.emit(r"\sans_serif[");
            if page {
                doc.text.push_str("p.");
                doc.reference_marker(key, Some(r"\page_number"));
            } else {
                doc.text.push('(');
                doc.emit(r"\plain_ref");
                doc.reference(key, false);
                doc.text.push(')');
            }
            doc.emit("]");
            Ok(())
        })?;
        Ok(true)
    }

    fn index_page(&mut self, body: &str, key: &str) -> Result<()> {
        if !self.styled_number_link(body, key)? {
            if body.contains(r"p.\pageref") {
                self.text.push_str("p.");
            }
            self.reference(key, true);
        }
        Ok(())
    }

    fn wrapper<'a>(&mut self, cmd: &str, tail: &'a str, depth: usize) -> Result<Option<&'a str>> {
        let (n, body) = self.macros[cmd].clone();
        if n == 0
            && (self.layout.js.is_some() || self.captions.live)
            && body.trim_start().starts_with(r"\let")
            && self.switch_statement(&body)
        {
            return Ok(Some(tail.trim_start_matches([' ', '\t'])));
        }
        // Generated results are often written as bare control words before
        // punctuation in English and with an empty delimiter in Japanese.
        // Keep the spelling, including trailing zeroes and version segments.
        if n == 0
            && body.len() <= 128
            && body.bytes().any(|c| c.is_ascii_digit())
            && body
                .bytes()
                .all(|c| c.is_ascii_digit() || b".+-eE".contains(&c))
        {
            self.text.push_str(&body);
            return Ok(Some(tail.strip_prefix("{}").unwrap_or(tail)));
        }
        // A fixed bilingual annotation is still a call to the author's
        // selector. Keep its actual branch, including nested emphasis.
        if n == 0
            && cmd != "T"
            && self.macros.get("T").is_some_and(|(n, _)| *n == 2)
            && command(body.trim()).is_some_and(|(name, t)| {
                name == "T"
                    && group(t)
                        .and_then(|(_, t)| group(t))
                        .is_some_and(|(_, rest)| rest.is_empty())
            })
            && !body.contains(&format!("\\{cmd}"))
        {
            self.render(&body, depth + 1)?;
            return Ok(Some(tail));
        }
        if n == 0 && self.layout.js.is_some() && scene::picture::empty_top_line(&body) {
            // A zero-height picture starts at the first baseline, even
            // when the author establishes it with an empty preceding box.
            return Ok(Some(tail));
        }
        if n == 0 && body.trim() == r"\end{document}" {
            self.paragraph();
            self.text.push_str(r"\end{document}");
            return Ok(Some(tail));
        }
        if n == 1 && body == r"{\protect\ntt\bslash#1}" {
            if let Some((a, t)) = group(tail) {
                self.emit(r#"\chars("\\")"#);
                self.render(a, depth + 1)?;
                return Ok(Some(t));
            }
        }
        if n == 1 && body == r"{\protect\ntt#1}" {
            if let Some((a, t)) = group(tail) {
                self.render(a, depth + 1)?;
                return Ok(Some(t));
            }
        }
        if n == 1 && body.ends_with(r"\ref{#1}") && group(tail).is_some() {
            let prefix = body.trim_end_matches(r"\ref{#1}");
            if prefix.chars().all(|c| c.is_alphabetic() || c == '~') || prefix == r"\S" {
                let (key, t) = group(tail).unwrap();
                self.text
                    .push_str(&prefix.replace('~', " ").replace(r"\S", "§"));
                self.reference(key, false);
                return Ok(Some(t));
            }
        }
        if n == 1 && body.contains(r"\qrcode") && body.contains(r"\begin{tikzpicture}") {
            if let Some((links, after)) = group(tail) {
                if !qr::is_corner_loop(&body)
                    || self
                        .qr_panel(&links.split(',').take(5).collect::<Vec<_>>(), 32, true)
                        .is_none()
                {
                    self.unresolved(&format!("\\{cmd}{{{links}}}"));
                }
                return Ok(Some(after));
            }
        }
        if n == 0
            && (body.starts_with(r"\par\noindent\textbf")
                || body.starts_with(r"\par\smallskip\noindent"))
            && body.len() < 256
        {
            self.render(&body, depth + 1)?;
            return Ok(Some(tail));
        }
        if (self.layout.js.is_some() || self.captions.live && body.contains(r"\cite{"))
            && n == 0
            && (body.is_empty()
                || body.contains(r"\gdef")
                || body.contains(r"\part*")
                || body.len() <= 2048
                    && !body.contains(&format!("\\{cmd}"))
                    && (body.contains(r"\cite{")
                        || body.starts_with(r"\paragraph{")
                        || body.starts_with(r"\par\") && body.contains(r"\hrule")))
        {
            self.render(&body, depth + 1)?;
            return Ok(Some(tail));
        }
        if n > 9 || body.len() > 16384 {
            return Ok(None);
        }
        let mut args = vec![];
        let mut rest = tail;
        let default = self.defaults.get(cmd).cloned();
        if let Some(value) = &default {
            let (first, t) = option(rest).unwrap_or((value, rest));
            args.push(first);
            rest = t;
        }
        for _ in args.len()..n {
            let Some((a, t)) = arg(rest) else {
                return Ok(None);
            };
            args.push(a);
            rest = t;
        }
        if self.slides
            && self.inside_frame()
            && cmd == "crumb"
            && n == 1
            && body
                .trim()
                .strip_prefix(r"\gdef")
                .and_then(|s| command(s.trim_start()))
                .is_some_and(|(_, t)| group(t) == Some(("#1", "")))
        {
            // The template normally paints this global value in a
            // header. Keep rich labels visible in a standalone frame.
            self.snapshot(&environments::substitute(&body, &args).unwrap_or_default());
            self.paragraph();
            self.emit(r"\fontsize(leading=9.0, 7.5)[");
            self.render_title(args[0], depth + 1)?;
            self.emit("]");
            self.paragraph();
            return Ok(Some(rest));
        }
        if self.layout.theme.as_ref().is_some_and(|theme| theme.flow)
            && self.flow_command(cmd, &body, &args, depth)?
        {
            return Ok(Some(rest));
        }
        if matches!(n, 2 | 3)
            && (self.layout.js.is_some() || self.slides)
            && body.contains(r"\@startsection")
        {
            if let Some(end) = self.local_heading(cmd, &body, &args, rest, depth)? {
                return Ok(Some(end));
            }
        }
        // Resolve these wrappers before generic expansion drops the
        // surrounding link on a number pointing to the same label.
        if n == 1 && self.styled_number_link(&body, args[0])? {
            return Ok(Some(rest));
        }
        if self.reading_wrapper(cmd, &body, &args, depth)? {
            return Ok(Some(rest));
        }
        if self.layout.js.is_some()
            && n == 2
            && body.contains(r"\begin{minipage}")
            && body.contains(r"\hfill")
            && body.contains("#1")
            && body.contains("#2")
            && !body.contains(&format!("\\{cmd}"))
        {
            if let Some(expanded) = environments::substitute(&body, &args) {
                self.render(&expanded, depth + 1)?;
                return Ok(Some(rest));
            }
        }
        if n == 2
            && self.layout.custom_head
            && body.contains(r"\colorbox{")
            && body.contains(r"\parbox")
            && body.contains(r"\mini{#1}")
            && body.contains("#2")
        {
            self.paragraph();
            if self.layout.js.is_some() {
                self.emit("\\boxed_text{\n\n");
            }
            self.emit(r"\box_label[");
            self.render(args[0], depth + 1)?;
            self.emit("]　");
            self.render(args[1], depth + 1)?;
            self.paragraph();
            if self.layout.js.is_some() {
                self.emit("}");
                self.paragraph();
            } else {
                self.notes
                    .insert("色付きの段落は見出しの文字色で強調".into());
            }
        } else if n >= 2 && body.contains(r"\refstepcounter{") && body.contains(r"\label{#1}") {
            if body.contains(r"\refstepcounter{claim}") && body.contains("補題") {
                if self.layout.js.is_some() {
                    self.claims += 1;
                    self.claim_numbers.insert(args[0].into(), self.claims);
                    self.paragraph();
                    self.emit(format!("\\claim({}){{\n\n", self.claims));
                }
                self.text
                    .push_str(&format!("\n\\begin{{lemma}}\\label{{{}}}\n", args[0]));
                self.render(args[1], depth + 1)?;
                if self.layout.js.is_some() {
                    if let Some(action) = rest
                        .trim_start()
                        .strip_prefix(r"\hfill")
                        .map(str::trim_start)
                    {
                        if let Some((_, tail)) = action
                            .strip_prefix(r"\go")
                            .and_then(group)
                            .and_then(|(_, s)| group(s))
                        {
                            self.text.push('　');
                            self.render(&action[..action.len() - tail.len()], depth + 1)?;
                            rest = tail;
                        }
                    }
                }
                self.text.push_str("\n\\end{lemma}\n");
                if self.layout.js.is_some() {
                    self.paragraph();
                    self.emit("}");
                    self.paragraph();
                }
            } else if self.numbered_step(cmd, &body, &args, rest, depth)? {
                return Ok(Some(rest));
            } else if body.contains(r"\refstepcounter{section}")
                || body.contains(r"\refstepcounter{subsection}")
            {
                let new_page = !self.slides
                    && command(body.trim_start()).is_some_and(|(name, _)| is_page_break(name));
                let marked = new_page
                    && self.layout.js.is_some()
                    && body.contains(r"\markboth{#3}")
                    && n >= 3;
                let mark = marked
                    .then(|| jsclasses::running_mark(args[2], &self.claim_numbers))
                    .flatten();
                if let Some(mark) = &mark {
                    self.paragraph();
                    self.emit(format!("\\marked(\"{mark}\"){{\n\n"));
                }
                self.heading(
                    if body.contains(r"\refstepcounter{section}") {
                        "section"
                    } else {
                        "subsection"
                    },
                    args[1],
                    Some(args[0]),
                    depth,
                    new_page,
                )?;
                if mark.is_some() {
                    self.emit("}");
                    self.paragraph();
                }
            } else {
                return Ok(None);
            }
        } else if n == 1
            && body.contains(r"\hyperref[#1]")
            && (body.contains(r"\ref*{#1}") || body.contains(r"\pageref*{#1}"))
        {
            if body.contains(r"p.\pageref") {
                self.text.push_str("p.");
            }
            if self.layout.js.is_some() && !body.contains(r"\pageref") {
                self.emit(if body.contains(r"(\ref") {
                    r"\paren_ref"
                } else {
                    r"\number_ref"
                });
            }
            self.reference(args[0], body.contains(r"\pageref"));
        } else if n == 1 && (body == r"\cite{#1}" || body == r"[\citeauthor{#1}]") {
            // A citation macro must follow the same bibliography
            // resolution as a literal citation, even in frame titles.
            if body != r"[\citeauthor{#1}]" || !self.manual_author("byline", args[0]) {
                self.render(&format!("\\cite{{{}}}", args[0]), depth + 1)?;
            }
        } else if n == 1 && body.contains(r"\addvspace") && body.contains("#1") {
            self.paragraph();
            if args[0].contains(r"\result") {
                self.render(args[0], depth + 1)?;
            } else {
                self.subheading();
                // A phantom section supplies a destination only. Inserting
                // a numbered heading here would advance the subsection
                // counter and add an extra line to the PDF outline.
                if let Some(tail) = rest
                    .trim_start()
                    .strip_prefix(r"\phantomsection")
                    .and_then(|s| s.trim_start().strip_prefix(r"\label"))
                    .and_then(group)
                    .and_then(|(id, tail)| self.page_anchor(id).then_some(tail))
                {
                    rest = tail;
                }
                self.render(args[0], depth + 1)?;
                self.emit(if self.layout.custom_head {
                    "\n\n}"
                } else {
                    "]"
                });
            }
            self.paragraph();
        } else if n == 2 && body.contains(r"\hyperref[#1]{#2}") {
            self.field_link(&body, "#2", args[0], args[1], |doc| {
                doc.render(args[1], depth + 1)
            })?;
            let tiny = self.layout.js.is_some()
                && body.contains(r"\scriptsize")
                && body.contains(r"\pageref*{#1}");
            let tinted = tiny && self.layout.custom_head;
            if tiny {
                if body.contains(r"\,") {
                    self.emit(r"\thinspace()");
                }
                if tinted {
                    self.emit(r"\ref_text[");
                }
                self.emit(r"\scriptsize[");
            }
            if body.contains(r"\pageref*{#1}") {
                if !tiny {
                    self.text.push(' ');
                }
                if body.contains(r"p.\pageref") {
                    self.text.push_str("p.");
                }
                self.reference_marker(args[0], Some(r"\page_number"));
            } else if body.contains(r"\ref{#1}") || body.contains(r"\ref*{#1}") {
                self.text.push_str(&format!("（\\ref{{{}}}）", args[0]));
            }
            if tiny {
                self.emit("]");
                if tinted {
                    self.emit("]");
                }
            }
        } else if n >= 3 && body.contains("$#2$") && body.contains(r"\makebox") {
            self.paragraph();
            // Index rows often put a page link in the first column.
            let equation = body.contains("eq:#1");
            let numbered = equation
                || body
                    .match_indices('\\')
                    .filter_map(|(i, _)| command(&body[i..]))
                    .any(|(cmd, t)| {
                        group(t.strip_prefix('*').unwrap_or(t)).is_some_and(|(s, _)| s == "#1")
                            && (matches!(cmd, "eqref" | "ref")
                                || self.macros.get(cmd).is_some_and(|(n, b)| {
                                    *n == 1 && (b.contains(r"\ref") || b.contains(r"\eqref"))
                                }))
                    });
            let page_column = body
                .match_indices('\\')
                .filter_map(|(i, _)| command(&body[i..]))
                .filter(|(_, t)| {
                    group(t).is_some_and(|(s, _)| s == if equation { "eq:#1" } else { "#1" })
                })
                .filter_map(|(cmd, _)| self.macros.get(cmd))
                .find(|(n, b)| *n == 1 && b.contains(r"\pageref"))
                .map(|(_, b)| b.clone());
            let columns = self
                .layout
                .js
                .as_ref()
                .and_then(|_| jsclasses::index_columns(&body));
            let tail_page = columns.is_some_and(|c| c.2 > 0);
            let first_page = page_column.as_deref().filter(|_| !equation && !tail_page);
            let width = 2
                + usize::from(first_page.is_some())
                + usize::from(n == 4)
                + if tail_page {
                    1
                } else if equation || numbered && page_column.is_none() {
                    1 + usize::from(page_column.is_some())
                } else {
                    0
                };
            let fields = width == 4 && columns.is_some();
            if let Some((left, math, right)) = columns {
                if fields {
                    let command = self.index_style(cmd, jsclasses::index_row(left, math, right));
                    self.emit(format!("{command}["));
                } else {
                    self.emit(format!("\\index_line({left},{math},{right}){{\n\n"));
                    self.paragraph();
                }
            }
            if let Some(template) = first_page {
                self.index_page(template, args[0])?;
                self.index_separator(fields);
            }
            self.field_link(&body, "$#2$", args[0], args[1], |doc| {
                doc.text.push('$');
                doc.math_text(args[1], 0)?;
                doc.text.push('$');
                Ok(())
            })?;
            self.index_separator(fields);
            self.field_link(&body, "#3", args[0], args[2], |doc| {
                doc.render(args[2], depth + 1)
            })?;
            if n == 4 {
                self.index_separator(fields);
                self.render(args[3], depth + 1)?;
            }
            if tail_page {
                self.index_separator(fields);
                self.index_page(page_column.as_deref().unwrap_or(""), args[0])?;
            } else if equation || numbered && page_column.is_none() {
                let key = format!("{}{}", if equation { "eq:" } else { "" }, args[0]);
                self.index_separator(fields);
                if self.layout.js.is_some() {
                    self.emit(r"\paren_ref");
                }
                self.reference(&key, false);
                if let Some(template) = page_column {
                    self.index_separator(fields);
                    self.index_page(&template, &key)?;
                }
            }
            if fields {
                self.emit("]");
            } else if columns.is_some() {
                self.paragraph();
                self.emit("}");
            }
            self.paragraph();
        } else if n == 0 && body.contains(r"$\square$") {
            // A hand-written proof mark can include stretchable glue
            // and a color wrapper. Render them as at the call site.
            if self.layout.js.is_some() && matches!(command(body.trim_start()), Some(("hfill", _)))
            {
                self.render(&body, depth + 1)?;
            } else {
                self.text.push_str(r"　$\square$");
            }
        } else if (n > 0 || body.contains(r"\fbox{") && !body.contains(&format!("\\{cmd}")))
            && (body.contains("color")
                || body
                    .strip_prefix('{')
                    .and_then(|s| command(s.trim_start()))
                    .is_some_and(|(name, t)| {
                        font(name).is_some() || self.leading_font(name, t).is_some()
                    })
                || body.contains("text")
                || body.contains("scriptsize")
                || body.starts_with(r"\stackon")
                || (body.starts_with(r"\par\smallskip")
                    && body.contains("#1")
                    && !body.contains(&format!("\\{cmd}")))
                || body.contains("itshape")
                || body.contains("bfseries")
                || body.contains("href")
                || body.contains(r"\noindent")
                || body.contains(r"\fbox")
                || body.contains(r"\pageref{")
                || body.contains(r"\eqref{")
                || body.contains(r"\ref{")
                || command(body.trim_start()).is_some_and(|(name, _)| {
                    name.strip_prefix("if")
                        .is_some_and(|key| self.switches.contains_key(key))
                })
                || self.layout.js.is_some()
                    && (body.contains(r"\gdef")
                        || body.contains(r"\begin{minipage}")
                        || body.starts_with(r"\if")
                        || body.contains(r"\Cref{")))
            && !body.contains("tikzpicture")
            && !body.contains("newcommand")
        {
            let Some(expanded) = environments::substitute(&body, &args) else {
                return Ok(None);
            };
            let label = self.enter_annotation(cmd, &expanded);
            self.render(&expanded, depth + 1)?;
            self.stack_macro = label;
        } else {
            return Ok(None);
        }
        self.notes.insert(format!("命令定義を展開: \\{cmd}"));
        Ok(Some(rest))
    }
}

// A size/weight group can enclose multiple cover paragraphs. Keep
// spacing outside the inline face and do not split an argument at \par.
fn title_lines(mut s: &str) -> Option<Vec<(Option<&str>, &str)>> {
    let mut lines = vec![];
    while !s.trim_start().is_empty() {
        s = s.trim_start();
        let mut gap = None;
        if let Some(("vspace", t)) = command(s) {
            let (v, t) = group(t.trim_start_matches('*'))?;
            gap = Some(v);
            s = t.trim_start();
        }
        let start = s;
        let mut stop = start.len();
        while !s.is_empty() {
            if s.starts_with('{') {
                s = group(s)?.1;
            } else if let Some((c, t)) = command(s) {
                if c == "par" {
                    stop = start.len() - s.len();
                    s = t;
                    break;
                }
                if matches!(c, "begin" | "end" | "vspace" | "vfill" | "[" | "\\" | "]") {
                    return None;
                }
                s = t;
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        let text = &start[..stop];
        if text.trim().is_empty() || text.contains("\n\n") {
            return None;
        }
        lines.push((gap, text.trim()));
    }
    (lines.len() >= 2).then_some(lines)
}

fn type_size(n: u8) -> String {
    let cmd = match n {
        6 => "tiny",
        7 => "scriptsize",
        8 => "footnotesize",
        9 => "small",
        10 => "normalsize",
        12 => "large",
        14 => "Large",
        17 => "LARGE",
        20 => "huge",
        22 => "Huge",
        30 => "HUGE",
        _ => return format!("\\size({n})"),
    };
    format!("\\{cmd}")
}

#[derive(Default)]
struct SlideCounter {
    last: u32,
    restart: bool,
}
