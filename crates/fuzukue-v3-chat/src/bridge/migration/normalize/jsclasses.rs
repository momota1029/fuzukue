//! Horizontal Japanese classes. Keep TeX dimensions in PDF points until the
//! legacy integer text grid is emitted. The typesetter can use the unrounded
//! measure, JFM em, baseline skip and top skip alongside that grid.
//!
//! Derived from jsclasses.dtx (2025-04-27), "大きさの指定", "レイアウト".
//! Also follows ltjsclasses' scaled dimensions and BXjscls' geometry
//! postprocessing (whole-zw-lines, textwidth limit, top skip).
//! Source dimensions only. Nothing here opens or executes a .cls or .tex file.
use super::{group, layout::points, option, skip_option, strip_comments, theme};
use std::fmt::Write;

const PT: f64 = 72. / 72.27;
const MM: f64 = 72. / 25.4;
const JA: f64 = 0.924690;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    Article,
    Book,
    Report,
}

#[derive(Debug)]
pub(super) struct Japanese {
    pub class: Class,
    pub english: bool,
    pub xe: bool,
    pub ptex: bool,
    lua_engine: bool,
    design: u8,
    pub columns: bool,
    pub secnumdepth: i8,
    document_equations: bool,
    pub(super) mathtools: bool,
    pub abstract_name: String,
    pub reference_name: String,
    pub paragraph_mark: String,
    pub proof_name: Option<String>,
    pub proof_bold: bool,
    pub dimensions: Dimensions,
    pub leading: f64,
    pub body: f64,
    pub title: f64,
    pub link: [u8; 3],
    writer: String,
    args: Vec<String>,
    foot_keys: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Dimensions {
    pub measure: f64,
    pub depth: f64,
    units: Units,
}

impl std::ops::Deref for Japanese {
    type Target = Dimensions;
    fn deref(&self) -> &Dimensions {
        &self.dimensions
    }
}

// Round only the public unit, e.g. a 23 mm margin should remain 23.
pub(super) fn decimal(v: f64) -> String {
    let text = format!("{v:.6}");
    let n = text.trim_end_matches('0').trim_end_matches('.');
    if n == "-0" {
        "0".into()
    } else {
        n.to_owned()
    }
}
fn close(x: f64, y: f64) -> bool {
    (x - y).abs() < 0.00001
}
fn param(args: &mut Vec<String>, key: &str, n: f64, default: f64) {
    if !close(n, default) {
        args.push(format!("{key}={}", decimal(n)));
    }
}

fn scale(option: &str) -> Option<f64> {
    Some(match option {
        "8pt" => 0.833,
        "9pt" => 0.913,
        "10pt" => 1.,
        "11pt" => 1.095,
        "12pt" => 1.2,
        "14pt" => 1.44,
        "17pt" => 1.728,
        "20pt" => 2.,
        "21pt" => 2.074,
        "25pt" => 2.488,
        "30pt" => 2.986,
        "36pt" => 3.583,
        "43pt" => 4.3,
        "12Q" => 0.923,
        "14Q" => 1.077,
        "10ptj" => 1.085,
        "10.5ptj" => 1.139,
        "11ptj" => 1.194,
        "12ptj" => 1.302,
        _ => return None,
    })
}

fn paper(option: &str) -> Option<(f64, f64)> {
    let (w, h) = match option {
        "a3paper" => (297., 420.),
        "a4paper" => (210., 297.),
        "a5paper" => (148., 210.),
        "a6paper" => (105., 148.),
        "b4paper" => (257., 364.),
        "b5paper" => (182., 257.),
        "b6paper" => (128., 182.),
        "letterpaper" => return Some((612., 792.)),
        "legalpaper" => return Some((612., 1008.)),
        _ => return None,
    };
    Some((w * MM, h * MM))
}

// The geometry package re-reads paper options (ISO B vs JS' JIS B)
// when it is loaded. Its own paper lengths are subject to \mag.
fn stock(option: &str) -> Option<(f64, f64)> {
    let name = option.strip_prefix("paper=").unwrap_or(option);
    let (w, h) = match name {
        "b4paper" => (250., 353.),
        "b5paper" => (176., 250.),
        "b6paper" => (125., 176.),
        "b4j" => (257., 364.),
        "b5j" => (182., 257.),
        "b6j" => (128., 182.),
        _ => return paper(name),
    };
    Some((w * MM, h * MM))
}

pub(super) fn key_values(s: &str) -> impl Iterator<Item = &str> {
    let mut level = 0usize;
    s.split(move |c| match c {
        '{' => {
            level += 1;
            false
        }
        '}' => {
            level = level.saturating_sub(1);
            false
        }
        ',' => level == 0,
        _ => false,
    })
    .map(str::trim)
}

pub(super) fn contents_depth(class: &str) -> u8 {
    match class {
        "jsbook" | "ltjsbook" | "bxjsbook" | "jsreport" | "ltjsreport" | "bxjsreport" => 1,
        "amsart" | "jsarticle" | "bxjsarticle" | "ltjsarticle" | "book" | "report" => 2,
        _ => 3,
    }
}

// Only literal headings can be transported as a Yumark string. Do not
// run control sequences found in author-defined class hooks.
pub(super) fn heading_name(value: &str) -> Option<&str> {
    let name = value.trim();
    (!name.is_empty()
        && name.len() <= 512
        && !name.contains(['\\', '{', '}', '\n', '\r', '$', '#']))
    .then_some(name)
}

pub(super) fn setting<'a>(s: &'a str, cmd: &str, name: &str) -> Option<&'a str> {
    s.split(cmd)
        .skip(1)
        .filter_map(group)
        .filter(|(k, _)| k.trim() == name)
        .filter_map(|(_, rest)| group(rest))
        .map(|(value, _)| value)
        .last()
}

fn definition<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    s.split(r"\newcommand")
        .skip(1)
        .filter_map(group)
        .find(|(k, _)| k.trim() == name)
        .and_then(|(_, rest)| group(skip_option(rest)))
        .map(|(body, _)| body)
}

// After a display or list environment a single end of line continues
// the preceding paragraph. Comments consume their own end of line.
pub(super) fn after_block(mut s: &str) -> (bool, &str) {
    let mut newline = false;
    let mut paragraph = false;
    loop {
        s = s.trim_start_matches([' ', '\t', '\r']);
        if let Some(t) = s.strip_prefix('\n') {
            paragraph |= newline;
            newline = true;
            s = t;
        } else if s.starts_with('%') {
            let Some((_, t)) = s.split_once('\n') else {
                return (paragraph, "");
            };
            s = t;
        } else if let Some(("par", rest)) = super::command(s) {
            paragraph = true;
            s = rest;
        } else {
            return (paragraph, s);
        }
    }
}

pub(super) fn new_paragraph(s: &str) -> bool {
    after_block(s).0
}

// LaTeX's \@endpetrue suppresses a paragraph indent only when prose
// continues. Do not leave a pending \noindent in front of a heading,
// a display, another environment or the end of the document.
pub(super) fn continues_text(s: &str) -> bool {
    list_paragraph(s) == Some(false)
}

// None means there is no following prose to carry an indent signal.
pub(super) fn list_paragraph(s: &str) -> Option<bool> {
    let (new, rest) = after_block(s);
    starts_text(rest).then_some(new)
}

fn starts_text(rest: &str) -> bool {
    if rest.starts_with('\\') {
        // Reference commands produce ordinary inline text. An initial
        // reference must not hide the paragraph after a list.
        let Some((cmd, _)) = super::command(rest) else {
            return false;
        };
        return super::crossrefs::clever_command(cmd)
            || matches!(
                cmd,
                "textbf"
                    | "textit"
                    | "emph"
                    | "textrm"
                    | "texttt"
                    | "textcolor"
                    | "href"
                    | "hyperref"
                    | "hyperlink"
                    | "url"
                    | "nolinkurl"
                    | "path"
                    | "today"
                    | "ref"
                    | "eqref"
                    | "pageref"
                    | "autoref"
                    | "cite"
                    | "("
            );
    }
    !rest.is_empty() && !rest.starts_with(['{', '}']) && !rest.starts_with("$$")
}

#[test]
fn paragraph_after_a_list_respects_blank_lines_and_comments() {
    for s in [
        "\n\n本文",
        "\n\n\\Cref{first,second}",
        "\n% prose\n\n\\cref{first}",
        r"\par\Crefrange{first}{second}",
        r"\par \pageref{first}",
        r"\par \autoref{first}",
        "\r\n% comment\r\n \r\n次",
        r"\par \textbf{Text}",
    ] {
        assert_eq!(list_paragraph(s), Some(true), "{s:?}");
    }
    for s in ["\n\n\\begin{align}", "\n\\par\\section{Title}", "\n\n% end"] {
        assert_eq!(list_paragraph(s), None, "{s:?}");
    }
    for s in [
        "本文",
        "\r\nText.",
        "% line\n次",
        "\n% comment\n$ x $",
        "\n\\textbf{A}",
        "\n\\cref{one}",
        "\n\\Cref{one}",
        "\n\\href{mailto:a@example.org}{Email}",
        "\n\\hyperref[sec:intro]{Introduction}",
        "\n\\hyperlink{intro}{Introduction}",
        "\n\\path{draft.tex}",
        "\n\\today",
        "\n\\(a\\)",
    ] {
        assert!(continues_text(s), "{s:?}");
    }
    for s in [
        "\n\nText.",
        "\n% comment\n \n次",
        "\n\\par A",
        "\n\\paragraph{Title}",
        "$$x$$",
        "\\[x\\]",
        "\n\\begin{center}",
        "\\noindent X",
        "}",
        "",
        "% end",
    ] {
        assert!(!continues_text(s), "{s:?}");
    }
}

/// pTeX ignores the endline after a full-width Japanese character.
/// An empty line, on the other hand, ends the paragraph.
pub(super) fn after_control_word(s: &str) -> &str {
    let t = s.trim_start_matches([' ', '\t', '\r']);
    if let Some(line) = t.strip_prefix('\n') {
        let rest = line.trim_start_matches([' ', '\t', '\r']);
        if !rest.starts_with('\n') {
            return rest;
        }
    }
    t
}

pub(super) fn japanese(c: char) -> bool {
    matches!(c,'\u{3000}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{ff01}'..='\u{ff60}'|'\u{20000}'..='\u{323af}')
}

fn number(n: &str) -> Option<f64> {
    let v = n.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

// In usemag, TeX's explicit lengths are scaled by the DVI magnification.
// With nomag or nomag*, only the class dimensions and font sizes scale.
#[derive(Debug)]
struct Units {
    mag: f64,
    em: f64,
    zw: f64,
}

impl Units {
    // parskip.sty reads the class baseline skip at package load time.
    // Preserve the natural widths in article() in declaration order.
    fn article_paragraphs(&self, preamble: &str, pitch: f64) -> (Option<f64>, Option<f64>) {
        let length = |s: &str| {
            let s = group(s)
                .filter(|(_, tail)| tail.trim().is_empty())
                .map_or(s, |(v, _)| v);
            let first = s.split_ascii_whitespace().next()?;
            let value = if let Some(n) = first.strip_suffix(r"\baselineskip") {
                if n.is_empty() {
                    pitch
                } else {
                    number(n)? * pitch
                }
            } else {
                self.length(first)?
            };
            (0.0..=144.).contains(&value).then_some(value)
        };
        let (mut skip, mut indent) = (None, None);
        // A literal AtBeginDocument hook runs after all package defaults
        // and ordinary assignments, even when registered before them.
        let hooks = preamble_commands(preamble)
            .filter(|(cmd, _)| *cmd == "AtBeginDocument")
            .filter_map(|(_, tail)| group(tail))
            .flat_map(|(body, _)| preamble_commands(body))
            .filter(|(cmd, _)| *cmd == "setlength");
        for (cmd, tail) in preamble_commands(preamble).chain(hooks) {
            match cmd {
                "usepackage" | "RequirePackage" => {
                    let (opts, tail) = option(tail).unwrap_or(("", tail));
                    if !group(tail)
                        .is_some_and(|(s, _)| s.split(',').any(|p| p.trim() == "parskip"))
                    {
                        continue;
                    }
                    let previous = indent;
                    skip = Some(0.5 * pitch);
                    indent = Some(0.);
                    for opt in key_values(opts) {
                        let (key, value) = opt.split_once('=').unwrap_or((opt, ""));
                        match key.trim() {
                            "skip" if !value.trim().is_empty() => skip = length(value),
                            "indent" if !opt.contains('=') || value.trim() == r"\parindent" => {
                                indent = previous
                            }
                            "indent" => indent = length(value),
                            _ => {}
                        }
                    }
                }
                "setlength" => {
                    // \setlength takes a single token or a braced register.
                    let Some((key, tail)) = group(tail)
                        .and_then(|(key, tail)| Some((key.trim().strip_prefix('\\')?, tail)))
                        .or_else(|| super::command(tail.trim_start()))
                    else {
                        continue;
                    };
                    let Some((value, _)) = group(tail) else {
                        continue;
                    };
                    match key {
                        "parskip" => skip = length(value),
                        "parindent" => indent = length(value),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        (skip, indent)
    }

    fn length(&self, text: &str) -> Option<f64> {
        let s = text.split_ascii_whitespace().next()?;
        for (end, factor) in [
            ("zw", self.zw),
            ("em", self.em),
            ("pc", 12. * PT * self.mag),
            ("ex", self.em * 0.43055556),
        ] {
            if let Some(d) = s.strip_suffix(end) {
                return number(d).map(|n| n * factor).filter(|v| v.is_finite());
            }
        }
        if let Some((n, unit)) = s.split_once("true") {
            return points(&format!("{n}{unit}"));
        }
        points(s).map(|v| v * self.mag).filter(|v| v.is_finite())
    }
}

fn gap(u: &Units, s: &str, name: &str) -> f64 {
    s.split_once(name)
        .and_then(|(_, rest)| group(rest))
        .and_then(|(v, _)| u.length(v))
        .filter(|v| (0.0..=144.).contains(v))
        .unwrap_or(0.)
}

// Exclude escapes, quotes, control characters and percent-encoded text.
fn plain(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 512
        || value.contains(['{', '}', '\\', '$', '#', '%', '"'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value)
}

// Page settings are whitespace-delimited fields in one Yumark string.
pub(super) fn literal(value: &str) -> Option<String> {
    Some(plain(value)?.replace(' ', "\u{a0}"))
}

// A theorem caption, note or proof title has its own quoted argument.
// Ordinary word spaces can break there. Only TeX's tilde binds a pair.
pub(super) fn heading(value: &str) -> Option<String> {
    let mut s = plain(value)?;
    let mut title = String::with_capacity(s.len());
    while let Some(c) = s.chars().next() {
        if s.starts_with("https://") || s.starts_with("http://") || s.starts_with("www.") {
            let end = s.find(char::is_whitespace).unwrap_or(s.len());
            title.push_str(&s[..end]);
            s = &s[end..];
        } else if let Some((mark, n)) = super::text_ligature(s) {
            title.push(mark);
            s = &s[n..];
        } else if c == ' ' {
            title.push(' ');
            s = s.trim_start_matches(' ');
        } else {
            title.push(if c == '~' { '\u{a0}' } else { c });
            s = &s[c.len_utf8()..];
        }
    }
    Some(title)
}

/// Resolve literal, previously declared counters even inside a running
/// head. Unsupported commands must never be copied into a Yumark string.
pub(super) fn running_mark(
    mut s: &str,
    claims: &std::collections::BTreeMap<String, usize>,
) -> Option<String> {
    let mut out = String::new();
    while let Some((before, tail)) = s.split_once(r"\ref") {
        let (key, rest) = group(tail.strip_prefix('*').unwrap_or(tail))?;
        write!(out, "{before}{}", claims.get(key)?).ok()?;
        s = rest;
    }
    out.push_str(s);
    text(&out)
}

// A printed running title is independent of the chapter and its TOC.
// An empty argument deliberately clears one side of the spread.
pub(super) fn page_titles(even: Option<&str>, odd: &str) -> Option<String> {
    fn title(value: &str) -> Option<String> {
        if value.trim().is_empty() {
            return Some(String::new());
        }
        Some(text(value)?.replace('\u{a0}', " "))
    }
    let right = title(odd)?;
    let Some(even) = even else {
        return Some(format!(r#"\odd_title("{right}")"#));
    };
    let left = title(even)?;
    Some(if left == right {
        format!(r#"\page_titles(both="{left}")"#)
    } else {
        format!(r#"\page_titles(even="{left}", odd="{right}")"#)
    })
}

fn text(s: &str) -> Option<String> {
    running_text(s).map(|(s, _)| s)
}

fn running_style(mut s: &str) -> Option<(&str, bool)> {
    let mut normal = true;
    while let Some((cmd, tail)) = super::command(s.trim_start()) {
        s = match cmd {
            "small" | "footnotesize" | "normalsize" => {
                normal = cmd == "normalsize";
                tail
            }
            "sffamily" | "gtfamily" | "bfseries" => tail,
            "color" => group(tail)?.1,
            "textcolor" => group(group(tail)?.1)?.0,
            _ => break,
        };
    }
    Some((s.trim(), normal))
}

fn running_text(s: &str) -> Option<(String, bool)> {
    let (mut s, normal) = running_style(s)?;
    let mut out = String::new();
    while !s.is_empty() {
        if let Some(tail) = s.strip_prefix(r"$\ell^1$") {
            out.push_str("ℓ¹");
            s = tail;
            continue;
        }
        if let Some((cmd, tail)) = super::command(s) {
            match cmd {
                "hyperref" => {
                    let (label, tail) = group(skip_option(tail))?;
                    out.push_str(label);
                    s = tail;
                }
                "quad" | "qquad" => {
                    out.push('\u{2003}');
                    if cmd == "qquad" {
                        out.push('\u{2003}');
                    }
                    s = tail.trim_start();
                }
                _ => return None,
            }
        } else {
            let ch = s.chars().next()?;
            out.push(ch);
            s = &s[ch.len_utf8()..];
        }
    }
    Some((literal(&out)?, normal))
}

// Use the same math reader as the body, in a single bounded request for
// this head. Only its converted inline ranges enter the quoted phrase.
fn mixed_head(s: &str) -> Option<(String, bool)> {
    let (s, normal) = running_style(s)?;
    if s.len() > 512 || !(s.contains('$') || s.contains(r"\(")) {
        return None;
    }
    let mut text = String::new();
    let mut input = String::from("\\documentclass{article}\n\\begin{document}\n");
    let mut ranges = Vec::new();
    let mut tail = s;
    while !tail.is_empty() {
        if let Some(("$" | r"\(", body, _, rest)) = super::math(tail) {
            if body.trim().is_empty() || body.contains(['$', '%', '\n', '\r']) {
                return None;
            }
            input.push_str(" x ");
            let start = input.len();
            write!(input, "${body}$").ok()?;
            ranges.push((start, input.len()));
            text.push('\u{fffc}');
            tail = rest;
        } else {
            let ch = tail.chars().next()?;
            if matches!(
                ch,
                '[' | ']' | '*' | '_' | '\u{fffc}' | '\u{2028}' | '\u{2029}' | '`'
            ) {
                return None;
            }
            text.push(ch);
            tail = &tail[ch.len_utf8()..];
        }
    }
    let mut chunks = plain(&text)?.split('\u{fffc}');
    let mut out = chunks.next()?.to_owned();
    input.push_str("\n\\end{document}");
    let reply = super::super::convert(&input, "head.tex", None, Some("head.yu".into())).ok()?;
    let yu = reply["source"].as_str()?;
    let formulas = reply["map"]["math"]["formulas"].as_array()?;
    if ranges.is_empty() || formulas.len() != ranges.len() {
        return None;
    }
    for ((start, end), entry) in ranges.into_iter().zip(formulas) {
        if entry["start"] != start
            || entry["end"] != end
            || entry["kind"] != "inline"
            || !entry["reason"].is_null()
            || !entry["uses"].as_array()?.is_empty()
        {
            return None;
        }
        let math =
            yu.get(entry["yu_start"].as_u64()? as usize..entry["yu_end"].as_u64()? as usize)?;
        out.push_str(math);
        out.push_str(chunks.next()?);
    }
    Some((format!("running_title('[{out}])"), normal))
}

// A setting inside an unused macro or a local group does not apply to
// the whole manuscript. Keep the order of top-level declarations.
pub(super) fn preamble_commands(s: &str) -> impl Iterator<Item = (&str, &str)> {
    super::document_commands(s).map(|(_, name, tail)| (name, tail))
}

// jsarticle emits a DVI paper special only on request. With \mag != 1000
// hyperref's hdvipdfm driver also leaves the paper to dvipdfmx. Preserve
// that arrangement only for a document using the ordinary hyperref setup.
fn implicit_hyperref_paper(s: &str) -> bool {
    let mut loaded = false;
    let mut enabled = true;
    for (cmd, tail) in preamble_commands(s) {
        match cmd {
            "usepackage" | "RequirePackage" => {
                let Some((names, _)) = group(skip_option(tail)) else {
                    continue;
                };
                for name in names.split(',').map(str::trim) {
                    match name {
                        "geometry" => return false,
                        "hyperref" => loaded = true,
                        _ => {}
                    }
                }
            }
            "geometry" => return false,
            "PassOptionsToClass" => {
                if group(tail).is_some_and(|(opts, rest)| {
                    group(rest).is_some_and(|p| p.0.trim() == "jsarticle")
                        && key_values(opts).any(|v| {
                            matches!(v, "papersize" | "landscape")
                                || paper(v).is_some() && v != "a4paper"
                        })
                }) {
                    return false;
                }
            }
            "special" | "AtBeginDvi" if group(tail).is_some_and(|p| p.0.contains("papersize")) => {
                return false;
            }
            _ => {}
        }
        let keys = if cmd == "documentclass" {
            option(tail).map(|p| p.0)
        } else {
            super::hyperref::options(cmd, tail)
        };
        for setting in keys.into_iter().flat_map(key_values) {
            let (key, value) = setting.split_once('=').unwrap_or((setting, "true"));
            if key.trim() == "setpagesize" {
                let value = value.trim();
                enabled = group(value)
                    .filter(|(_, s)| s.trim().is_empty())
                    .map_or(value, |p| p.0.trim())
                    .eq_ignore_ascii_case("true");
            }
        }
    }
    loaded && enabled
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CaptionStyle {
    Colon,
    Custom,
}

/// caption.sty's default uses the normal body font and a colon.
/// A separate listing setup must not override the figure style.
pub(super) fn caption_package(s: &str) -> Option<CaptionStyle> {
    let mut loaded = false;
    let mut plain = true;
    for (cmd, tail) in preamble_commands(s) {
        if matches!(cmd, "usepackage" | "RequirePackage") {
            let (args, rest) = option(tail).unwrap_or(("", tail));
            if group(rest).is_some_and(|(names, _)| {
                names
                    .split(',')
                    .any(|p| matches!(p.trim(), "caption" | "subcaption"))
            }) {
                loaded = true;
                plain &= args.trim().is_empty();
            }
        } else if cmd == "captionsetup"
            && option(tail).is_none_or(|(kind, _)| matches!(kind.trim(), "figure" | "table"))
        {
            plain = false;
        }
    }
    loaded.then_some(if plain {
        CaptionStyle::Colon
    } else {
        CaptionStyle::Custom
    })
}

fn empty_pages(s: &str) -> bool {
    preamble_commands(s)
        .filter(|(cmd, _)| *cmd == "pagestyle")
        .filter_map(|(_, tail)| group(tail))
        .last()
        .is_some_and(|(style, _)| style.trim() == "empty")
}

// TeX's last line-breaking pass may use this much extra space per line.
// Keep the author's value in em, independently of baseline stretch.
fn emergency_stretch(s: &str, units: &Units) -> Option<f64> {
    let mut value = None;
    for (cmd, tail) in preamble_commands(s) {
        let raw = match cmd {
            "sloppy" | "fussy" => {
                value = Some(if cmd == "sloppy" { 3. } else { 0. });
                continue;
            }
            "setlength" | "addtolength" => {
                let Some((name, rest)) = group(tail) else {
                    continue;
                };
                if name.trim() != r"\emergencystretch" {
                    continue;
                }
                group(rest).map(|(v, _)| v.trim())
            }
            "emergencystretch" => super::parameters::layout_assignment(cmd, tail).map(|after| {
                tail[..tail.len() - after.len()]
                    .trim()
                    .trim_start_matches('=')
                    .trim()
            }),
            _ => continue,
        };
        value = raw
            .and_then(|v| {
                units.length(
                    &v.split_ascii_whitespace()
                        .collect::<String>()
                        .replace(',', "."),
                )
            })
            .map(|v| v / units.em)
            .and_then(|v| {
                if cmd == "addtolength" {
                    value.map(|old| old + v)
                } else {
                    Some(v)
                }
            })
            .filter(|v| (0.0..=14400.).contains(v));
    }
    value
}

fn furniture(args: &mut Vec<String>, s: &str, custom: bool, units: &Units) {
    let empty = empty_pages(s);
    if empty {
        args.push("folio=\"none\"".into());
    }
    let mut heads = Vec::new();
    for (token, key) in [
        (r"\fancyhead[L]", "left_head"),
        (r"\fancyhead[R]", "right_head"),
        (r"\fancyfoot[L]", "left_foot"),
    ] {
        if empty {
            break;
        }
        if let Some((content, _)) = s.rsplit_once(token).and_then(|(_, t)| group(t)) {
            let phrase = (key != "left_foot").then(|| mixed_head(content)).flatten();
            if let Some((encoded, normal)) = phrase.or_else(|| {
                running_text(content).map(|(label, size)| (format!(r#""{label}""#), size))
            }) {
                args.push(format!("{key}={encoded}"));
                if key != "left_foot" {
                    heads.push((key, normal));
                }
            }
        }
    }
    if !heads.is_empty() {
        if !custom {
            if heads.iter().all(|(_, normal)| *normal) {
                args.push("head_size=\"normal\"".into());
            } else if let Some((key, _)) = heads.iter().find(|(_, normal)| *normal) {
                args.push(format!(r#"{key}_size="normal""#));
            }
        }
        // fancyhdr draws a 0.4 TeX pt rule by default. An explicit zero
        // disables it. Respect the same magnification as the other lengths.
        let rule = match s.rsplit_once(r"\headrulewidth") {
            Some((_, rest)) => {
                let value = rest.trim_start();
                group(value.strip_prefix('}').unwrap_or(value))
                    .and_then(|(value, _)| units.length(value))
                    .map(|bp| bp / (units.mag * PT))
                    .filter(|n| (0.0..=16.).contains(n))
                    .unwrap_or(0.)
            }
            None => 0.4,
        };
        param(args, "head_rule", rule, 0.);
        if s.contains(r"\fancyfoot[R]") {
            args.push("folio=\"right\"".into());
        } else if s.contains(r"\fancyhf{}") && !s.contains(r"\fancyfoot") {
            args.push("folio=\"none\"".into());
        }
    }
    if !custom && !s.contains(r"\fancyfoot") {
        return;
    }
    for name in ["ink", "muted", "blueink", "mint", "teal"] {
        if let Some([r, g, b]) = theme::color(s, name) {
            let key = if name == "ink" { "text_ink" } else { name };
            args.push(format!(r#"{key}="{r:02x}{g:02x}{b:02x}""#));
        }
    }
}

/// Recognize both a centered, wrapping title and a one-line title.
/// All three arguments must be printed exactly once on either branch.
/// The renderer, not the importer, chooses the branch after shaping.
pub(super) fn formula_entry(body: &str) -> Option<String> {
    fn fraction(s: &str) -> Option<f64> {
        number(s.strip_suffix(r"\linewidth")?)
    }
    let compact: String = body.split_whitespace().collect();
    let s = compact.strip_prefix(r"\par\noindent\begin{minipage}{\linewidth}\setbox")?;
    let (reg, s) = s.split_once(r"=\hbox{")?;
    if reg.is_empty() || !reg.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let s = s
        .strip_prefix(r"$\textstyle#2$}")
        .or_else(|| s.strip_prefix("$#2$}"))?;
    let s = s.strip_prefix(&format!(r"\ifdim\wd{reg}>"))?;
    let (limit, s) = s.split_once(r"#1\hfill#3\par\nobreak\noindent\hspace{1em}")?;
    let limit = fraction(limit)?;
    let s = s.strip_prefix(&format!(r"\box{reg}\else"))?;
    let (label, column, s) = if let Some(s) = s.strip_prefix(r"\parbox[c]") {
        let (w, s) = group(s)?;
        let label = fraction(w)?;
        let (gutter, s) = group(s.strip_prefix(r"{\raggedright#1}\hspace")?)?;
        (label, label + fraction(gutter)?, s)
    } else {
        let (w, s) = option(s.strip_prefix(r"\makebox")?)?;
        (0., fraction(w)?, s.strip_prefix("[l]{#1}")?)
    };
    let s = s.strip_prefix(&format!(r"\box{reg}\hfill#3\fi\end{{minipage}}\par"))?;
    let spacing = if s.is_empty() {
        0.
    } else {
        number(s.strip_prefix(r"\vspace{")?.strip_suffix("pt}")?)?
    };
    if !(0.05..=0.95).contains(&column)
        || label < 0.
        || label > column
        || (label > 0. && label < 0.05)
        || !(0.01..=0.95).contains(&limit)
        || column + limit > 1.
        || !(0.0..=60.).contains(&spacing)
    {
        return None;
    }
    let mut args = Vec::new();
    for (key, value, default) in [
        ("label", label, 0.345),
        ("column", column, 0.365),
        ("limit", limit, 0.568),
        ("spacing", spacing, 6.),
    ] {
        if !close(value, default) {
            args.push(format!("{key}={}", theme::native::number(value)));
        }
    }
    Some(if args.is_empty() {
        "formula_entry {}".into()
    } else {
        format!("formula_entry({})", args.join(", "))
    })
}

pub(super) fn index_row(page: u16, symbol: u16, tail: u16) -> String {
    let mut args = Vec::new();
    for (key, value, default) in [
        ("page", page, 0),
        ("symbol", symbol, 300),
        ("tail", tail, 0),
    ] {
        if value != default {
            let fraction = theme::native::number(f64::from(value) / 1000.);
            args.push(format!("{key}={fraction}"));
        }
    }
    if args.is_empty() {
        "index_row {}".into()
    } else {
        format!("index_row({})", args.join(", "))
    }
}

/// Index macros use an optional page column, a formula, a description,
/// and references aligned by \hfill. Read column widths from the macro
/// itself so that the same layout survives changes to paper or margins.
pub(super) fn index_columns(body: &str) -> Option<(u16, u16, u16)> {
    let mut page = 0;
    let mut symbol = None;
    let mut tail = 0;
    for rest in body.split(r"\makebox").skip(1) {
        let (length, rest) = option(rest)?;
        let (align, rest) = option(rest).unwrap_or(("", rest));
        let (content, _) = group(rest)?;
        let fraction = |unit: &str, hi: f64| {
            number(length.trim().strip_suffix(unit)?)
                .filter(|v| *v > 0. && *v <= hi)
                .map(|v| (v * 1000.).round() as u16)
        };
        if align == "r" {
            tail = fraction("em", 12.)?;
        } else if align == "l" {
            if content.contains("$#2$") {
                symbol = fraction(r"\linewidth", 0.9);
            } else if symbol.is_none() && content.contains("#1") {
                page = fraction(r"\linewidth", 0.3)?;
            }
        }
    }
    let symbol = symbol?;
    (symbol + page < 950 && body.contains(r"\hfill")).then_some((page, symbol, tail))
}

impl Dimensions {
    pub(super) fn emergency_stretch(&self, source: &str) -> Option<f64> {
        emergency_stretch(source, &self.units)
    }

    pub(super) fn tex_points(&self, literal: &str) -> Option<f64> {
        let literal = literal
            .split_ascii_whitespace()
            .collect::<String>()
            .replace(',', ".");
        self.units.length(&literal).map(|v| v / PT)
    }

    pub(super) fn article(measure: f64, depth: f64, size: f64) -> Self {
        let em = size * PT;
        Self {
            measure,
            depth,
            units: Units {
                mag: 1.,
                em,
                zw: em,
            },
        }
    }
    // amsart's 11pt option selects 10.95pt text. Use the same em
    // for paragraph and document settings without resizing drawings.
    pub(super) fn ams_text(&self) -> Self {
        let size = self.em() / PT;
        let size = if close(size, 11.) { 10.95 } else { size };
        Self::article(self.measure, self.depth, size)
    }

    pub fn em(&self) -> f64 {
        self.units.em
    }
    pub fn zw(&self) -> f64 {
        self.units.zw
    }
    pub fn mag(&self) -> f64 {
        self.units.mag
    }
    // A JS document magnifies both axes and all absolute TikZ dimensions
    // together. Keep that factor on the sketch, not in each coordinate.
    pub fn unmagnified(&self) -> Self {
        let m = self.mag();
        Self {
            measure: self.measure / m,
            depth: self.depth / m,
            units: Units {
                mag: 1.,
                em: self.em() / m,
                zw: self.zw() / m,
            },
        }
    }
    pub fn axis(&self, length: &str) -> Option<f64> {
        self.units
            .length(length)
            .filter(|n| (0.0..=288.0).contains(n))
            .map(|v| v * 1000.)
    }
    pub fn column_width(&self, length: &str) -> Option<i32> {
        let length = length.trim();
        let v = if let Some(n) = length
            .strip_suffix(r"\linewidth")
            .or_else(|| length.strip_suffix(r"\textwidth"))
        {
            (if n.is_empty() { 1. } else { number(n)? }) * self.measure
        } else {
            self.units.length(length)?
        };
        (1.0..=self.measure)
            .contains(&v)
            .then_some((v * 1000.).round() as i32)
    }
    pub fn front_space(&self, length: &str, size: u8) -> Option<i32> {
        self.front_length(length, size)
            .map(|v| (v * 1000.).round() as i32)
    }
    pub(super) fn front_length(&self, length: &str, size: u8) -> Option<f64> {
        let (scale, quad) = match size {
            9 => (0.9, 1.027771),
            12 => (1.2, 0.9791565),
            14 => (1.44, 0.9791565),
            17 => (1.728, 0.917237),
            20 => (2.074, 0.917237),
            22 => (2.488, 0.917237),
            n => (n as f64 / 10., 1.),
        };
        let u = Units {
            mag: self.units.mag,
            em: self.units.em * scale * quad,
            zw: self.units.zw * scale,
        };
        let v = u.length(length)?;
        (-72.0..=288.).contains(&v).then_some(v)
    }
    pub fn space(&self, length: &str) -> Option<i32> {
        let v = self.units.length(length)?;
        (-72.0..=288.)
            .contains(&v)
            .then_some((v * 1000.).round() as i32)
    }
}
impl Japanese {
    // In \title{...\\[.6em]...} LaTeX reads the optional skip at the
    // previous line's font size, before a possible \large on the next
    // line. size10/11/12.clo select different optical designs. The TFM
    // quad of cmr17 (also used for 20.74 and 24.88 pt) is not one em
    // of the corresponding OpenType face.
    pub(super) fn title_gap(&self, length: &str, size: u8) -> Option<i32> {
        if !self.xe {
            return self.front_space(length, size);
        }
        let length = length.trim();
        let (value, ex) = if let Some(n) = length.strip_suffix("em") {
            (number(n)?, false)
        } else if let Some(n) = length.strip_suffix("ex") {
            (number(n)?, true)
        } else {
            return self.space(length);
        };
        let (pt, quad) = match (self.design, size) {
            (10, 6) => (5., 6.80556),
            (_, 6) => (6., 7.33325),
            (10, 7) => (7., 7.97224),
            (_, 7) | (10, 8) => (8., 8.50012),
            (11, 8) | (10, 9) => (9., 9.2499),
            (12, 8) | (11, 9) | (10, 10) => (10., 10.),
            (12, 9) | (11, 10) => (10.95, 10.95),
            (12, 10) | (10 | 11, 12) => (12., 11.74988),
            (12, 12) | (10 | 11, 14) => (14.4, 14.09984),
            (12, 14) | (10 | 11, 17) => (17.28, 15.84985),
            (12, 17) | (10 | 11, 20) => (20.74, 19.0235),
            (12, 20) | (_, 22) => (24.88, 22.82086),
            _ => return None,
        };
        let unit = match (self.writer.as_str(), ex) {
            ("xearticle", false) => pt,
            ("xearticle", true) => pt * 0.431,
            (_, false) => quad,
            (_, true) => pt * 0.43055556,
        };
        let skip = value * unit * PT;
        (-72.0..=288.)
            .contains(&skip)
            .then(|| (skip * 1000.).round() as i32)
    }

    // Standard size10/11/12.clo. \linespread takes effect on the next
    // font selection. Keep a local switch inside its original group.
    pub(super) fn spread<'a>(
        &self,
        cmd: &str,
        tail: &'a str,
    ) -> Option<(f64, f64, &'a str, &'a str)> {
        if !self.xe {
            return None;
        }
        let ("linespread", tail) = super::command(tail.trim_start())? else {
            return None;
        };
        let (factor, tail) = group(tail)?;
        let factor = number(factor).filter(|f| (0.65..=3.).contains(f))?;
        let ("selectfont", tail) = super::command(tail.trim_start())? else {
            return None;
        };
        let (size, pitch) = match (self.design, cmd) {
            (10, "footnotesize") => (8., 9.5),
            (10, "small") | (11, "footnotesize") => (9., 11.),
            (10, "normalsize") | (11, "small") | (12, "footnotesize") => (10., 12.),
            (11, "normalsize") | (12, "small") => (10.95, 13.6),
            (12, "normalsize") => (12., 14.5),
            _ => return None,
        };
        let (body, rest) = super::slide_spacing::point_scope(tail);
        (!body.trim().is_empty()).then_some((size, pitch * factor, body.trim(), rest))
    }
    pub fn read(preamble: &str, body: &str) -> Option<Self> {
        let clean = strip_comments(preamble);
        let s = clean.as_str();
        let decl = s.split_once(r"\documentclass")?.1;
        let (opts, rest) = option(decl).unwrap_or(("", decl));
        let name = group(rest)?.0.trim();
        let lua = name.starts_with("ltjs");
        let bx = name.starts_with("bxjs");
        // Both article templates use size10/11/12.clo and article.cls.
        // The Latin font bank is independent of page size and labels.
        let xe = name == "article";
        let class = match name {
            "article" => Class::Article,
            "jsarticle" | "ltjsarticle" | "bxjsarticle" => Class::Article,
            "jsreport" | "ltjsreport" | "bxjsreport" => Class::Report,
            "jsbook" | "ltjsbook" | "bxjsbook" => Class::Book,
            _ => return None,
        };
        let options = || opts.split(',').map(str::trim);
        let flag = |name| options().any(|o| o == name);
        let columns = options()
            .filter(|o| matches!(*o, "onecolumn" | "twocolumn"))
            .next_back()
            == Some("twocolumn");
        if ["slide", "tate"].into_iter().any(flag) {
            return None;
        }
        let book = class == Class::Book;
        let report = class == Class::Report || (book && flag("report"));
        let book_layout = book && !report;
        let value = |key: &str| {
            options()
                .filter_map(|o| o.split_once('='))
                .filter(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim())
                .next_back()
        };
        let lua_engine = lua || (bx && (flag("lualatex") || flag("luatex") || flag("luahbtex")));
        let ratio = options()
            .filter_map(|o| {
                scale(o).or_else(|| {
                    if !bx {
                        return None;
                    }
                    let base = o.strip_prefix("base=")?.strip_suffix("pt")?;
                    Some(number(base).filter(|n| (6.0..=50.).contains(n))? / 10.)
                })
            })
            .next_back()
            .unwrap_or(1.);
        let nomag = flag("nomag")
            || flag("nomag*")
            || matches!(
                value("magstyle"),
                Some("nomag" | "nomag*" | "real" | "xreal")
            );
        let design = if flag("12pt") {
            12
        } else if flag("11pt") {
            11
        } else {
            10
        };
        let mag = if xe || lua_engine || nomag { 1. } else { ratio };
        let em = 10. * ratio * PT;
        let mut lmodern = false;
        let mut mathtools = false;
        let mut xurl = false;
        let mut cjk = false;
        let mut fontspec = false;
        let mut ptex_driver = flag("dvipdfmx") || flag("uplatex") || flag("platex");
        let mut japanese_metadata = false;
        let mut custom_cjk = false;
        if !bx {
            for (cmd, tail) in preamble_commands(s) {
                match cmd {
                    "usepackage" | "RequirePackage" => {
                        let (args, rest) = option(tail).unwrap_or(("", tail));
                        if let Some((names, _)) = group(rest) {
                            ptex_driver |= args.split(',').any(|v| v.trim() == "dvipdfmx");
                            for package in names.split(',').map(str::trim) {
                                match package {
                                    "lmodern" => lmodern = true,
                                    "mathtools" => mathtools = true,
                                    "xurl" => xurl = true,
                                    "xeCJK" => cjk = true,
                                    "luatexja" | "luatexja-preset" | "CJK" | "CJKutf8"
                                    | "pxchfon" | "otf" => custom_cjk = true,
                                    "fontspec" | "unicode-math" | "luatexja-fontspec" => {
                                        fontspec = true
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    "setmainfont" | "setmathfont" | "setsansfont" | "setmonofont" => {
                        fontspec = true
                    }
                    "setCJKmainfont" | "setCJKsansfont" | "setCJKmonofont" => cjk = true,
                    "title" | "author" | "date" if xe => {
                        japanese_metadata |= group(skip_option(tail))
                            .is_some_and(|(text, _)| text.chars().any(japanese));
                    }
                    _ => {}
                }
            }
        }
        let standard = xe && !cjk;
        let latin = standard && !fontspec;
        // In a plain (u)pLaTeX article, the standard Mincho em is
        // 0.962216 of the Latin em (jy2mc.fd). A DVI driver alone is
        // also common in Latin-only papers. An explicit editor directive
        // takes precedence over the driver, as it does for AMS documents.
        let ptex_article = latin
            && !custom_cjk
            && match super::super::engine::program(preamble).as_deref() {
                Some("uplatex" | "uptex" | "platex" | "ptex") => true,
                Some(_) => false,
                None => ptex_driver,
            }
            && (japanese_metadata || strip_comments(body).chars().any(japanese));
        let ja = if ptex_article {
            (0.962216_f64 * 65536.).round() / 65536.
        } else if xe {
            1.
        } else if bx {
            value("scale")
                .and_then(number)
                .filter(|v| (0.6..=1.4).contains(v))
                .unwrap_or(0.924715)
        } else if lua {
            0.924715
        } else {
            JA
        };
        let zw = em * ja;
        let units = Units { mag, em, zw };
        let len = |v| units.length(v);
        let cv = if xe {
            PT * match design {
                11 => 13.6,
                12 => 14.5,
                _ => 12.,
            }
        } else if flag("8pt") || flag("9pt") {
            1.5 * em
        } else {
            1.6 * em
        };
        let stretch = setting(s, r"\renewcommand", r"\baselinestretch")
            .or_else(|| {
                s.split_once(r"\linespread")
                    .and_then(|(_, t)| group(t))
                    .map(|x| x.0)
            })
            .and_then(number)
            .filter(|n| (0.65..=3.).contains(n))
            .unwrap_or(1.);
        let leading = cv * stretch;
        let topskip = if xe {
            f64::from(design) * PT
        } else if bx {
            em
        } else {
            1.38 * zw
        };
        let explicit = |name| {
            setting(s, r"\setlength", name)
                .and_then(len)
                .filter(|v| (0.0..=144.).contains(v))
        };
        let set = |name, fallback: f64| explicit(name).unwrap_or(fallback);
        let (paragraph_gap, paragraph_indent) = if xe {
            units.article_paragraphs(s, cv)
        } else {
            (explicit(r"\parskip"), explicit(r"\parindent"))
        };
        let indent = paragraph_indent.unwrap_or(if xe {
            PT * match design {
                11 => 17.,
                12 => 18.,
                _ => 15.,
            }
        } else {
            zw
        });
        let parskip = paragraph_gap.unwrap_or(0.);
        let mut geom = Vec::new();
        let mut layout_at = s.len();
        for (at, _) in s.match_indices('\\') {
            let tail = &s[at..];
            if let Some(rest) = tail.strip_prefix(r"\usepackage") {
                let (args, rest) = option(rest).unwrap_or(("", rest));
                if !group(rest).is_some_and(|x| x.0.split(',').any(|v| v.trim() == "geometry")) {
                    continue;
                }
                geom.extend(key_values(args));
            } else if let Some((args, _)) = tail.strip_prefix(r"\geometry").and_then(group) {
                geom.extend(key_values(args));
            } else {
                continue;
            }
            layout_at = at;
        }
        // The lecture template owns the manuscript grid for its custom
        // heading and rule. Do not replace it with default article margins.
        if latin
            && geom.is_empty()
            && s.contains(r"\newcommand{\parthead}")
            && !options().any(|v| paper(v).is_some() || matches!(v, "10pt" | "11pt" | "12pt"))
        {
            return None;
        }
        // article.cls names the ISO B5 sheet. jsclasses names JIS B5.
        let class_paper = |opt| {
            if xe && opt == "b5paper" {
                stock(opt)
            } else {
                paper(opt)
            }
        };
        let (mut width, mut height) =
            options()
                .filter_map(class_paper)
                .next_back()
                .unwrap_or(if xe {
                    (612., 792.)
                } else {
                    (210. * MM, 297. * MM)
                });
        if flag("landscape") || geom.contains(&"landscape") {
            std::mem::swap(&mut width, &mut height);
        }
        let mut foot = if book_layout {
            0.
        } else {
            (0.03367 * height).max(cv)
        };
        let mut sep = if book_layout {
            6. * ratio * MM + em - topskip
        } else {
            foot - topskip
        };
        let usable = if book_layout {
            width - 36. * ratio * MM
        } else {
            0.76 * width
        };
        let textwidth = if bx {
            value("textwidth")
                .or_else(|| value("line_length"))
                .and_then(len)
                .or_else(|| value("textwidth-limit").and_then(number).map(|n| n * zw))
        } else {
            None
        };
        let quantum = if columns { 2. * zw } else { zw };
        let round = |w: f64| {
            if bx && value("whole-zw-lines") == Some("false") {
                w
            } else {
                ((w + if bx { 0.005 * PT } else { 0. }) / quantum).floor() * quantum
            }
        };
        let full = round(if book_layout {
            usable
        } else {
            textwidth.unwrap_or(usable)
        });
        let mut measure = if book_layout && !columns {
            full.min(textwidth.map_or(40. * zw, round))
        } else {
            full
        };
        let mut depth = ((0.83 * height - em - sep - foot - topskip) / cv).floor() * cv
            + topskip
            + if bx { 0. } else { em * 0.01 };
        let mut left = (width - full) * 0.5;
        let mut top =
            (height - depth - em - sep - foot) * 0.5 + if bx { em } else { 2. * em } + sep;
        if xe {
            foot = 30. * PT;
            sep = 25. * PT;
            // size10/11/12.clo cap the full text block at two measures
            // for two columns, then truncate in TeX points. Side margins
            // are signed lengths relative to the one-inch origin.
            let single = match design {
                11 => 360.,
                12 => 390.,
                _ => 345.,
            };
            let limit = if columns { 2. * single } else { single };
            measure = ((width - 144.) / PT).floor().min(limit) * PT;
            depth = ((height - 252.) / cv).floor() * cv + topskip;
            left = (width - measure) * if flag("twoside") { 0.4 } else { 0.5 };
            left = 72. + ((left - 72.) / PT).trunc() * PT;
            let space = height - 144. - 12. * PT - sep - foot - depth;
            top = 72. + (space / (2. * PT)).floor() * PT + 12. * PT + sep;
        }
        if !geom.is_empty() {
            if let Some((mut w, mut h)) = options()
                .chain(geom.iter().copied())
                .filter_map(stock)
                .last()
            {
                if flag("landscape") || geom.contains(&"landscape") {
                    std::mem::swap(&mut w, &mut h);
                }
                let adjust = if flag("truedimen")
                    || geom
                        .iter()
                        .any(|o| matches!(*o, "truedimen" | "truedimen=true"))
                {
                    1.
                } else {
                    mag
                };
                width = w * adjust;
                height = h * adjust;
            }
            let component = |keys: &[&str], second: bool| {
                geom.iter()
                    .rev()
                    .filter_map(|arg| arg.split_once('='))
                    .find(|p| keys.contains(&p.0.trim()))
                    .and_then(|(_, v)| {
                        let value = group(v).map_or(v, |p| p.0).trim();
                        let value = value
                            .split_once(',')
                            .map_or(value, |(a, b)| if second { b } else { a });
                        len(value.trim())
                    })
            };
            let dim = |keys: &[&str]| component(keys, false);
            width = dim(&["paperwidth", "papersize"]).unwrap_or(width);
            height = component(&["paperheight", "papersize"], true).unwrap_or(height);
            let a = dim(&["left", "inner", "lmargin", "hmargin", "margin"]);
            let b = component(&["right", "outer", "rmargin", "hmargin", "margin"], true);
            let c = component(&["top", "tmargin", "vmargin"], false)
                .or_else(|| component(&["margin"], true));
            let d = component(&["bottom", "bmargin", "vmargin", "margin"], true);
            measure = dim(&["textwidth", "width"]).unwrap_or_else(|| match (a, b) {
                (Some(l), Some(r)) => width - l - r,
                _ => width * 0.7,
            });
            left = a.unwrap_or_else(|| b.map_or((width - measure) / 2., |r| width - measure - r));
            let (before, after) = s.split_at(layout_at);
            let length = |name, fallback| set_length(before, name, &units).unwrap_or(fallback);
            foot = dim(&["footskip"]).unwrap_or_else(|| length(r"\footskip", foot));
            sep = dim(&["headsep"]).unwrap_or_else(|| length(r"\headsep", sep));
            let head_height = dim(&["headheight"])
                .unwrap_or_else(|| length(r"\headheight", if xe { 12. * PT } else { 2. * em }));
            let head = if geom.contains(&"includehead") || geom.contains(&"includeheadfoot") {
                head_height + sep
            } else {
                0.
            };
            let feet = if geom.contains(&"includefoot") || geom.contains(&"includeheadfoot") {
                foot
            } else {
                0.
            };
            depth = dim(&["textheight", "height"]).unwrap_or_else(|| match (c, d) {
                (Some(t), Some(b)) => height - t - b - head - feet,
                _ => height * 0.7 - head - feet,
            });
            top = c.unwrap_or_else(|| {
                d.map_or((height - depth - head - feet) * 0.4, |b| {
                    height - depth - b - head - feet
                })
            }) + head;
            // geometry fixes \topmargin and \textheight. Later changes to
            // the header dimensions move the entire text area unchanged.
            let new_head = set_length(after, r"\headheight", &units).unwrap_or(head_height);
            let new_sep = set_length(after, r"\headsep", &units).unwrap_or(sep);
            top += (new_head - head_height) + (new_sep - sep);
            sep = new_sep;
            foot = set_length(after, r"\footskip", &units).unwrap_or(foot);
        } else if !bx && !xe {
            // jsclasses sets the line grid before these preamble commands.
            // They move the body relative to the header without calculating
            // a new text height or loading geometry.
            let new_sep = set(r"\headsep", sep);
            top += set(r"\headheight", 2. * em) - 2. * em + (new_sep - sep);
            sep = new_sep;
            foot = set(r"\footskip", foot);
        }
        measure = set_length(s, r"\textwidth", &units).unwrap_or(measure);
        depth = set_length(s, r"\textheight", &units).unwrap_or(depth);
        if !(100.0..=width).contains(&measure)
            || !(120.0..=height).contains(&depth)
            || !(0.0..=width - measure + 0.001).contains(&left)
            || !(0.0..=height - depth + 0.001).contains(&top)
            || !(0.0..=200.).contains(&foot)
            || !(-32.0..=200.).contains(&sep)
            || indent >= measure
        {
            return None;
        }
        let part = definition(s, r"\parthead").unwrap_or("");
        let rule = definition(s, r"\breakline").unwrap_or("");
        let custom = !part.is_empty();

        let title = if part.contains(r"\LARGE") {
            zw * 1.728
        } else if part.contains(r"\large") {
            zw * 1.2
        } else {
            zw * 1.44
        };
        let rule_only = gap(&units, rule, r"\vspace");
        let before = gap(&units, part, r"\vspace") + rule_only;
        let after = rule
            .split_once(r"\hrule")
            .map_or(0., |(_, v)| gap(&units, v, r"\vspace"));
        let sub = definition(s, r"\sub").unwrap_or("");
        let sub_before = gap(&units, sub, r"\addvspace");
        let sub_after = gap(&units, sub, r"\vspace");
        let initial = &body[..body.floor_char_boundary(body.len().min(8192))];
        let display = |name, default: f64| {
            setting(initial, r"\setlength", name)
                .and_then(len)
                .filter(|v| (0.0..=120.).contains(v))
                .unwrap_or_else(|| set(name, default))
        };
        let above = display(r"\abovedisplayskip", if xe { topskip } else { 1.1 * em });
        let below = display(r"\belowdisplayskip", if xe { topskip } else { 0.9 * em });
        let above_short = display(r"\abovedisplayshortskip", 0.);
        let below_short = display(
            r"\belowdisplayshortskip",
            if xe {
                PT * if design == 10 { 6. } else { 6.5 }
            } else {
                0.9 * em
            },
        );
        let opening = if flag("openleft") {
            2
        } else if flag("openright") || (book && !flag("openany")) {
            1
        } else {
            0
        };
        let cover = flag("titlepage") || (class != Class::Article && !flag("notitlepage"));
        // Public class arguments follow the author's choices. The standard
        // library derives the baseline grid and the default text frame.
        let writer = if xe && !latin {
            "xearticle".to_owned()
        } else if report && book {
            name.replace("book", "report")
        } else {
            name.to_owned()
        };
        let mut args = Vec::new();
        let default_stock = if xe { "letter" } else { "a4" };
        let landscape = flag("landscape") || geom.contains(&"landscape");
        let (short, long) = if landscape {
            (height, width)
        } else {
            (width, height)
        };
        let paper_kind = [
            "a4", "a5", "a6", "a3", "b4", "b5", "b6", "letter", "legal", "iso-b4", "iso-b5",
            "iso-b6",
        ]
        .into_iter()
        .find_map(|name| {
            let (w, h) = if let Some(iso) = name.strip_prefix("iso-") {
                stock(&format!("{iso}paper"))?
            } else {
                paper(&format!("{name}paper"))?
            };
            [1., mag]
                .into_iter()
                .find(|m| close(short, w * m) && close(long, h * m))
                .map(|m| (name, m))
        });
        if let Some((name, factor)) = paper_kind {
            if name != default_stock {
                args.push(format!(r#"stock="{name}""#));
            }
            // jsbook computes \fullwidth before geometry reads the
            // paper options. Only emit a separate class stock when needed.
            if book_layout && !geom.is_empty() {
                let class = options()
                    .filter(|opt| paper(opt).is_some())
                    .filter_map(|opt| opt.strip_suffix("paper"))
                    .next_back()
                    .unwrap_or(default_stock);
                if class != name.strip_prefix("iso-").unwrap_or(name) {
                    args.push(format!(r#"class_stock="{class}""#));
                }
            }
            param(&mut args, "sheetscale", factor, 1.);
        } else {
            param(&mut args, "sheet_width", width / MM, -1.);
            param(&mut args, "sheet_height", height / MM, -1.);
        }
        if landscape {
            args.push("landscape=true".into());
        }
        let base = [8, 9, 10, 11, 12, 14, 17, 20, 21, 25, 30, 36, 43]
            .into_iter()
            .find(|n| scale(&format!("{n}pt")) == Some(ratio));
        if let Some(n) = base {
            if n != 10 {
                args.push(format!("size={n}"));
            }
        } else {
            param(&mut args, "scale", ratio, 1.);
        }
        // Never rely on the driver's default for landscape or a non-A4 stock.
        if name == "jsarticle"
            && !close(mag, 1.)
            && !flag("papersize")
            && !flag("platex")
            && !landscape
            && paper_kind == Some(("a4", 1.))
            && super::super::engine::program(preamble)
                .is_none_or(|engine| matches!(engine.as_str(), "uplatex" | "uptex"))
            && implicit_hyperref_paper(s)
        {
            args.push("papersize=false".into());
        }
        let pt = mag * PT;
        if !geom.is_empty() {
            let (l, r, t, b) = (
                left / MM,
                (width - measure - left) / MM,
                top / MM,
                (height - depth - top) / MM,
            );
            if close(l, r) && close(l, t) && close(l, b) {
                param(&mut args, "margin", l, -1.);
            } else {
                if close(l, r) {
                    param(&mut args, "horizontal", l, -1.)
                } else {
                    param(&mut args, "left", l, -1.);
                    param(&mut args, "right", r, -1.);
                }
                if close(t, b) {
                    param(&mut args, "vertical", t, -1.)
                } else {
                    param(&mut args, "top", t, -1.);
                    param(&mut args, "bottom", b, -1.);
                }
            }
        } else {
            if textwidth.is_some()
                || set_length(s, r"\textwidth", &units).is_some()
                || bx && value("whole-zw-lines") == Some("false")
            {
                param(&mut args, "width", measure / MM, -1.);
                if !book_layout {
                    param(&mut args, "left", left / MM, -1.);
                }
            }
            if set_length(s, r"\textheight", &units).is_some() {
                param(&mut args, "height", depth / MM, -1.);
            }
        }
        if latin && paragraph_gap.is_some() {
            // article.cls gives the default zero skip a point of stretch.
            // Keep an explicit, rigid zero distinct from an omitted skip.
            param(&mut args, "parskip", parskip / pt, -1.);
        } else {
            param(&mut args, "parskip", parskip / pt, 0.);
        }
        if paragraph_indent.is_some() {
            param(&mut args, "parindent", indent / pt, -1.);
        }
        param(&mut args, "stretch", stretch, 1.);
        if !xe && !bx {
            super::parameters::break_settings(s, false, &mut args);
        }
        if !bx {
            if let Some(extra) = emergency_stretch(s, &units) {
                param(&mut args, "emergency_stretch", extra, -1.);
            }
        }
        if !close(ratio, 1.) && (mag != 1.) != (!lua && !bx && !xe) {
            args.push(format!("magnify={}", mag != 1.));
        }
        if !lua
            && (lua_engine
                || flag("nomag*")
                || matches!(value("magstyle"), Some("xreal" | "nomag*")))
            && !close(ratio, mag)
        {
            args.push("fixed=true".into());
        }
        if latin && lmodern {
            args.push("lmodern=true".into());
        } else if (bx && (lua_engine || flag("xelatex"))) || (!xe && !lua && lmodern) {
            args.push("modern=true".into());
        }
        if latin {
            if let Some(mode) = super::layout::optical(s, preamble, opts, None) {
                args.push(mode.into());
            }
        }
        if xurl {
            args.push("xurl=true".into());
        }
        if bx && flag("xelatex") {
            args.push("bx_xe=true".into());
        }
        if bx {
            param(&mut args, "japanese_scale", ja, 0.924715);
        } else if ptex_article {
            args.push(r#"japanese="ptex""#.into());
        }
        if xe
            && s.split_once(r"\setCJKmainfont")
                .and_then(|(_, t)| group(skip_option(t)))
                .is_some_and(|(name, _)| name.trim() == "IPAexMincho")
        {
            args.push("ipaex=true".into());
        }
        if !latin && (standard || flag("english")) {
            args.push("english=true".into());
        }
        let twoside = (book && !flag("oneside") && !flag("vartwoside")) || flag("twoside");
        if twoside != book_layout {
            args.push(format!("twoside={twoside}"));
        }
        if opening != i32::from(book_layout) {
            args.push(format!("opening={opening}"));
        }
        if cover != (class != Class::Article) {
            args.push(format!("cover={cover}"));
        }
        let default_foot = if xe {
            30. * PT
        } else if book_layout {
            0.
        } else {
            (0.03367 * height).max(cv)
        };
        let default_sep = if xe {
            25. * PT
        } else if book_layout {
            6. * ratio * MM + em - topskip
        } else {
            default_foot - topskip
        };
        if geom.is_empty() && !bx && !xe {
            let head = set(r"\headheight", 2. * em);
            param(&mut args, "headheight", head / pt, 2. * em / pt);
        }
        param(&mut args, "headsep", sep / pt, default_sep / pt);
        param(&mut args, "footskip", foot / pt, default_foot / pt);
        if columns {
            let default_gap = if xe { 10. * PT } else { 2. * zw };
            let gutter = set(r"\columnsep", default_gap);
            if measure - gutter < 12. * zw {
                return None;
            }
            args.push("columns=2".into());
            param(&mut args, "gutter", gutter / pt, default_gap / pt);
            param(
                &mut args,
                "column_rule",
                set(r"\columnseprule", 0.).min(gutter) / pt,
                0.,
            );
        }
        let section_equations = super::numbering::by_section(&clean);
        if class != Class::Article && section_equations {
            args.push("section_equations=true".into());
        }
        if s.split_once(r"\def\tagform@").is_some_and(|(_, t)| {
            t.lines()
                .next()
                .is_some_and(|line| line.contains(r"\small\sffamily"))
        }) {
            args.push("sans_tags=true".into());
        }
        param(&mut args, "jot", set(r"\jot", 3. * pt) / pt, 3.);
        let elastic = |name| {
            let raw = setting(initial, r"\setlength", name)
                .or_else(|| setting(s, r"\setlength", name))?;
            display_flex(raw, &units)
        };
        let pair = elastic(r"\abovedisplayskip")
            .zip(elastic(r"\belowdisplayskip"))
            .filter(|((plus, minus), (p, m))| {
                !xe && close(above, below) && close(*plus, *p) && close(*minus, *m)
            });
        if let Some(((plus, minus), _)) = pair {
            args.push(format!(
                "display_spacing=({}, {}, {})",
                decimal(above / pt),
                decimal(plus / pt),
                decimal(minus / pt)
            ));
        } else {
            param(
                &mut args,
                "display_above",
                above / pt,
                (if xe { topskip } else { 1.1 * em }) / pt,
            );
            param(
                &mut args,
                "display_below",
                below / pt,
                (if xe { topskip } else { 0.9 * em }) / pt,
            );
        }
        param(&mut args, "short_above", above_short / pt, 0.);
        param(
            &mut args,
            "short_below",
            below_short / pt,
            if xe {
                if design == 10 {
                    6.
                } else {
                    6.5
                }
            } else {
                0.9 * em / pt
            },
        );
        if custom {
            args.push("custom=true".into());
            // Custom headings turn off TeX display placement by default.
            // The source still reserves space for a nearby equation number.
            args.push(r#"display_breaks="tex""#.into());
            param(&mut args, "title_scale", title / zw, 1.44);
            param(&mut args, "rule_before", before / pt, 0.);
            param(&mut args, "rule_only", rule_only / pt, 0.);
            param(&mut args, "rule_after", after / pt, 0.);
            param(&mut args, "sub_before", sub_before / pt, 0.);
            param(&mut args, "sub_after", sub_after / pt, 0.);
        }
        furniture(&mut args, s, custom, &units);
        let foot_keys = s
            .split_once(r"\fancyfoot[L]")
            .and_then(|(_, v)| group(v))
            .map_or_else(Vec::new, |(foot, _)| {
                foot.split(r"\hyperref")
                    .skip(1)
                    .filter_map(option)
                    .take(64)
                    .map(|(key, _)| key.to_owned())
                    .collect()
            });
        let link = theme::color(s, "blueink").unwrap_or([34, 92, 143]);
        let abstract_name = setting(s, r"\renewcommand", r"\abstractname")
            .unwrap_or(if standard || flag("english") {
                "Abstract"
            } else {
                "概要"
            })
            .to_owned();
        let book = matches!(class, Class::Book | Class::Report);
        let reference_name = setting(
            s,
            r"\renewcommand",
            if book { r"\bibname" } else { r"\refname" },
        )
        .and_then(heading_name)
        .unwrap_or(if standard || flag("english") {
            if book {
                "Bibliography"
            } else {
                "References"
            }
        } else {
            "参考文献"
        })
        .to_owned();
        let paragraph_mark = setting(s, r"\renewcommand", r"\jsParagraphMark")
            .unwrap_or(if xe { "" } else { "■" })
            .to_owned();
        let proof =
            setting(s, r"\renewcommand", r"\proofname").or_else(|| definition(s, r"\proofname"));
        let bold_name = proof
            .and_then(|s| s.trim().strip_prefix(r"\textbf"))
            .and_then(group)
            .filter(|(_, tail)| tail.trim().is_empty())
            .and_then(|(name, _)| heading(name));
        let proof_bold = bold_name.is_some();
        let proof_name = bold_name
            .or_else(|| proof.and_then(heading))
            .or_else(|| s.contains("amsthm").then(|| "Proof".into()));
        let secnumdepth = setting(s, r"\setcounter", "secnumdepth")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(if class == Class::Article { 3 } else { 2 });
        Some(Self {
            class,
            english: standard || flag("english"),
            xe,
            ptex: ptex_article || !xe && !lua_engine && (!bx || flag("uplatex") || flag("platex")),
            lua_engine,
            design,
            columns,
            secnumdepth,
            document_equations: class == Class::Article && !section_equations,
            mathtools: mathtools && super::layout::mathtools_braces(s, body),
            abstract_name,
            reference_name,
            paragraph_mark,
            proof_name,
            proof_bold,
            dimensions: Dimensions {
                measure,
                depth,
                units,
            },
            leading,
            body: zw,
            title,
            link,
            writer,
            args,
            foot_keys,
        })
    }
}

fn set_length(s: &str, name: &str, u: &Units) -> Option<f64> {
    setting(s, r"\setlength", name).and_then(|x| u.length(x))
}

/// A symmetric, finite TeX glue is one editable length in Yumark. Do not
/// manufacture elasticity for rigid skips or partially read infinite glue.
fn display_flex(raw: &str, units: &Units) -> Option<(f64, f64)> {
    let mut fields = raw.split_ascii_whitespace();
    let natural = units.length(fields.next()?)?;
    if !(0.0..=120.).contains(&natural) {
        return None;
    }
    let mut grow = None;
    let mut shrink = None;
    while let Some(op) = fields.next() {
        let slot = match op {
            "plus" if grow.is_none() && shrink.is_none() => &mut grow,
            "minus" if shrink.is_none() => &mut shrink,
            _ => return None,
        };
        *slot = Some(
            units
                .length(fields.next()?)
                .filter(|v| (0.0..=120.).contains(v))?,
        );
    }
    (grow.is_some() || shrink.is_some()).then_some((grow.unwrap_or(0.), shrink.unwrap_or(0.)))
}

#[test]
fn global_hyphen_page_penalty_keeps_the_author_value() {
    for class in ["jsarticle", "ltjsarticle", "jsbook", "jsreport"] {
        let writer = |preamble: &str| {
            Japanese::read(&format!("\\documentclass{{{class}}}\n{preamble}"), "")
                .unwrap()
                .writer(&serde_json::Value::Null)
        };
        let out = writer(
            r"\brokenpenalty=0
            \brokenpenalty = 250 % priority
            \newcommand{\local}{\brokenpenalty=0}
            {\brokenpenalty=-50}
            \iffalse \brokenpenalty=1 \fi",
        );
        assert!(out.contains("broken_penalty=250,"), "{out}");
        assert!(!out.contains("hyphen_pages"));
        let out = writer(
            r"
            \clubpenalty=10000\widowpenalty=10000 % same line
            \displaywidowpenalty=0
            \newcommand{\local}{\widowpenalty=0}
            \begingroup\clubpenalty=-2\endgroup
            \iffalse\displaywidowpenalty=50\fi",
        );
        assert!(
            out.split_whitespace()
                .collect::<String>()
                .contains("club_penalty=10000,widow_penalty=10000,display_widow_penalty=0,"),
            "{out}"
        );
        assert_eq!(
            writer(r"\clubpenalty 150\widowpenalty=150\displaywidowpenalty=50"),
            writer("")
        );
        assert!(writer(r"\brokenpenalty -25").contains("broken_penalty=-25,"));
        assert!(writer(r"\brokenpenalty=0").contains("hyphen_pages=true,"));
        for reset in ["10000", "250pt", r"\count0"] {
            let out = writer(&format!("\\brokenpenalty=75\\brokenpenalty={reset}"));
            assert!(
                !out.contains("broken_penalty") && !out.contains("hyphen_pages"),
                "{out}"
            );
        }
    }
}

#[test]
fn last_explicit_emergency_stretch_is_independent_of_line_spacing() {
    let class = r"\documentclass[uplatex,11pt]{jsarticle}";
    let writer = |preamble: &str| {
        Japanese::read(&format!("{class}\n{preamble}"), "")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    for (preamble, value) in [
        (r"\setlength{\emergencystretch}{1.5em}", "1.5"),
        (
            r"\emergencystretch=2em\setlength{\emergencystretch}{0pt}",
            "0",
        ),
        (
            r"\setlength{\emergencystretch}{5pt}\addtolength{\emergencystretch}{1em}",
            "1.5",
        ),
        (
            r"\emergencystretch = 1.25 em {\emergencystretch=3em}",
            "1.25",
        ),
    ] {
        let out = writer(preamble);
        assert!(
            out.contains(&format!("emergency_stretch={value},")),
            "{preamble} -> {out}"
        );
    }
    for preamble in [
        "",
        r"\newcommand{\wide}{\setlength{\emergencystretch}{3em}}",
        r"\setlength{\emergencystretch}{\linewidth}",
        r"\setlength{\emergencystretch}{-1em}",
        r"\emergencystretch=2emu",
    ] {
        assert!(
            !writer(preamble).contains("emergency_stretch"),
            "{preamble}"
        );
    }
}

#[test]
fn paired_display_glue_preserves_stretch_and_shrink() {
    let class = r"\documentclass[uplatex,nomag*,11pt]{jsarticle}";
    let body = r"\setlength{\abovedisplayskip}{7pt plus 2pt minus 1pt}
\setlength{\belowdisplayskip}{7pt plus 2pt minus 1pt}";
    let writer = |body: &str| {
        Japanese::read(class, body)
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let out = writer(body);
    assert!(
        out.contains("display_spacing=(7, 2, 1)")
            && !out.contains("display_above=")
            && !out.contains("display_breaks="),
        "{out}"
    );
    for unsupported in [
        body.replacen("2pt", "3pt", 1),
        body.replace("2pt", "1fil"),
        body.replace("2pt", "-2pt"),
        body.replace("2pt", "600pt"),
    ] {
        let out = writer(&unsupported);
        assert!(
            !out.contains("display_spacing=") && out.contains("display_above=7"),
            "{out}"
        );
    }
}

#[test]
fn equation_reference_joins_a_japanese_group_across_a_soft_endline() {
    let macros = std::collections::BTreeMap::new();
    let join = |s| Japanese::joined_line(None, r"\emph{例。}", "]", s, &macros);
    assert_eq!(join("\n  \\eqref{x}"), Some(r"\eqref{x}"));
    assert_eq!(join("\r\n\\eqref{x}"), Some(r"\eqref{x}"));
    assert_eq!(join("\r\n  \\cref{x}"), Some(r"\cref{x}"));
    assert_eq!(join("\n\\Cref{x}"), Some(r"\Cref{x}"));
    assert_eq!(join("\n  \\cite[Prop.~1]{x}"), Some(r"\cite[Prop.~1]{x}"));
    assert_eq!(join("\n\n\\cite{x}"), None);
    assert_eq!(join("\n\\cite"), None);
    assert_eq!(
        join("\n{\\color[RGB]{1,2,3}次}"),
        Some(r"{\color[RGB]{1,2,3}次}")
    );
    assert_eq!(join("\n{\\color{blue}\\hrule}"), None);
    assert_eq!(join("\n\n{\\color{blue}別の段落}"), None);
    assert_eq!(join("\n\\label{x}"), None);
    assert_eq!(join("\n\n\\eqref{x}"), None);
}

#[test]
fn japanese_soft_endline_before_linked_caption() {
    let macros = std::collections::BTreeMap::from([
        (
            "jump".into(),
            (
                2,
                r"\hyperref[#1]{#2}\,{\scriptsize p.\pageref*{#1}}".into(),
            ),
        ),
        ("plain".into(), (2, r"\hyperref [#1] {#2}".into())),
        ("block".into(), (2, r"\par\hyperref[#1]{#2}".into())),
        ("end".into(), (2, r"\hyperref[#1]{#2}\par".into())),
    ]);
    let join = |s| Japanese::joined_line(None, "末尾．", "末尾．", s, &macros);
    assert_eq!(join("\n  \\jump{s}{次}"), Some(r"\jump{s}{次}"));
    assert_eq!(join("\r\n\\jump{s}{次}"), Some(r"\jump{s}{次}"));
    assert_eq!(join("\n\n\\jump{s}{次}"), None);
    assert_eq!(join("\n\\plain{s}{次}"), Some(r"\plain{s}{次}"));
    assert_eq!(join("\n\\block{s}{次}"), None);
    assert_eq!(join("\n\\end{s}{次}"), None);
    assert_eq!(
        Japanese::joined_line(None, "末尾． ", "末尾． ", "\n\\jump{s}{次}", &macros),
        None
    );
}

#[test]
fn japanese_soft_endline_before_linked_number() {
    let macros = std::collections::BTreeMap::from([
        (
            "see".into(),
            (1, r"\hyperref[#1]{\textsf{(\ref*{#1})}}".into()),
        ),
        (
            "page".into(),
            (1, r"\hyperref[#1]{\textsf{p.\pageref*{#1}}}".into()),
        ),
        ("plain".into(), (1, r"\hyperref[#1]{\ref*{#1}}".into())),
        ("block".into(), (1, r"\hyperref[#1]{\ref*{#1}}\par".into())),
        ("nested".into(), (1, r"\hyperref[#1]{\par\ref*{#1}}".into())),
    ]);
    let join = |s| Japanese::joined_line(None, "末尾．", "末尾．", s, &macros);
    assert_eq!(join("\n  \\see{eq}"), Some(r"\see{eq}"));
    assert_eq!(join("\r\n\\page{sec}"), Some(r"\page{sec}"));
    assert_eq!(join("\n\\plain{eq}"), Some(r"\plain{eq}"));
    assert_eq!(join("\n\n\\page{sec}"), None);
    assert_eq!(join("\n\\block{s}"), None);
    assert_eq!(join("\n\\nested{s}"), None);
    assert_eq!(
        Japanese::joined_line(None, "末尾． ", "末尾． ", "\n\\see{eq}", &macros),
        None
    );
}

// A one-argument number or page link stays inline even when its
// caption wraps the number in a font command. Require the entire
// body to be a link, including the absence of any trailing block.
fn linked_number(body: &str) -> bool {
    let Some((caption, "")) = body.trim().strip_prefix(r"\hyperref[#1]").and_then(group) else {
        return false;
    };
    let value = match caption.trim().strip_prefix(r"\textsf").and_then(group) {
        Some((text, "")) => text,
        _ => caption,
    };
    matches!(
        value.trim(),
        r"\ref*{#1}" | r"(\ref*{#1})" | r"\pageref*{#1}" | r"p.\pageref*{#1}"
    )
}

impl Japanese {
    /// pTeX also drops a soft endline after a Japanese character at
    /// the end of a group. Inspect the input before a font command
    /// becomes a marker. A literal space after the group is different.
    pub fn joined_line<'s>(
        js: Option<&Self>,
        input: &str,
        rendered: &str,
        line: &'s str,
        macros: &std::collections::BTreeMap<String, (usize, String)>,
    ) -> Option<&'s str> {
        if !rendered.ends_with(japanese) {
            let input = input.trim_end_matches([' ', '\t', '\r']);
            let last = if js.is_some_and(|doc| doc.lua_engine) {
                input.trim_end_matches(['{', '}'])
            } else if !js.is_some_and(|doc| doc.xe) && input.ends_with('}') {
                input.trim_end_matches('}')
            } else {
                return None;
            };
            if !last.ends_with(japanese) {
                return None;
            }
        }
        let rest = after_control_word(line);
        if rest.len() == line.len() {
            return None;
        }
        // Retain the boundary for blocks, labels and blank lines. A
        // one-argument wrapper like \newcommand{\key}[1]{\textbf{#1}}
        // starts the same inline run as the wrapped command. Check its
        // definition without expanding arbitrary macros during lookahead.
        let style = |name: &str| {
            matches!(
                name,
                "textup"
                    | "textbf"
                    | "textit"
                    | "textsf"
                    | "texttt"
                    | "textrm"
                    | "textnormal"
                    | "emph"
                    | "underline"
                    | "mbox"
            )
        };
        let inline = rest.starts_with(|c: char| c.is_ascii_alphanumeric())
            || rest.starts_with(r"\(")
            || rest.starts_with('$') && !rest.starts_with("$$")
            // A colour declaration need not start a block. Inspect only
            // the arguments and the first character after the colour.
            || rest.strip_prefix('{')
                .and_then(|s| super::command(s.trim_start()))
                .is_some_and(|(cmd, args)| cmd == "color"
                    && group(skip_option(args)).is_some_and(|(_, s)| s.trim_start().starts_with(japanese)))
            || super::command(rest).is_some_and(|(name, args)| {
                style(name)
                    || super::citations::read(name, args).is_some()
                    || matches!(
                        name,
                        "nolinkurl" | "url" | "href" | "hyperref" | "pageref" | "ref" | "eqref" | "cref" | "Cref"
                    )
                    || macros.get(name).is_some_and(|(arity, body)| {
                        // A linked caption, optionally followed by a page
                        // number, also begins an inline run. Keep the break
                        // if the link occurs inside a block-level wrapper.
                        if *arity == 2 {
                            return body.contains(r"\hyperref")
                                && super::Document::linked_caption_has_page(body).is_some();
                        }
                        *arity == 1
                            && (linked_number(body) || super::command(body.trim())
                                .is_some_and(|(cmd, arg)| style(cmd) && arg.trim() == "{#1}"))
                    })
            });
        (rest.starts_with(japanese) || inline && !js.is_some_and(|doc| doc.xe)).then_some(rest)
    }

    /// Keep the public span representation. The old renderer ignores layout
    /// annotations, and still renders the ordinary page, headings and rule.
    #[cfg(test)]
    pub fn writer(&self, map: &serde_json::Value) -> String {
        self.writer_for(map, false, self.mathtools)
    }

    pub(super) fn is_jsclass(&self) -> bool {
        matches!(self.writer.as_str(), "jsarticle" | "jsbook" | "jsreport")
    }

    pub(super) fn statement_equations(&mut self, series: &str) {
        self.document_equations = false;
        self.args.retain(|s| s != "section_equations=true");
        self.args.push(format!(r#"equations="{series}""#));
    }

    pub(super) fn writer_for(
        &self,
        map: &serde_json::Value,
        kernel_accents: bool,
        mathtools: bool,
    ) -> String {
        let mut args = self.args.clone();
        if self.is_jsclass() && mathtools {
            args.push("mathtools=true".into());
        }
        if kernel_accents
            && matches!(
                self.writer.as_str(),
                "article" | "jsarticle" | "jsbook" | "jsreport"
            )
        {
            args.push("amsfonts=false".into());
        }
        if self.document_equations
            && map["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| matches!(item["kind"].as_str(), Some("equation" | "subequations")))
        {
            args.push(r#"equations="document""#.into());
        }
        if !self.foot_keys.is_empty() {
            let mut labels = std::collections::BTreeMap::new();
            for item in map["items"].as_array().into_iter().flatten() {
                if let (Some(name), Some(id)) = (item["label"].as_str(), item["target"].as_str()) {
                    if !id.is_empty()
                        && id.len() <= 96
                        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        labels.insert(name, id);
                    }
                }
            }
            let links = self
                .foot_keys
                .iter()
                .map(|key| labels.get(key.as_str()).copied().unwrap_or("-"))
                .collect::<Vec<_>>();
            args.push(format!(r#"foot_links="{}""#, links.join(",")));
        }
        args.push("manuscript::get()".into());
        let options = args.join(", ");
        if self.writer.len() + options.chars().count() <= 92 {
            format!("{}({options})", self.writer)
        } else {
            format!("{}(\n    {}\n)", self.writer, args.join(",\n    "))
        }
    }

    pub fn colon_captions(&mut self) {
        let option = r#"captions="colon""#;
        if !self.xe && !self.args.iter().any(|arg| arg == option) {
            self.args.push(option.into());
        }
    }

    /// A missing listing is shown as its path so it can be found later.
    /// Plain url.sty can leave the entire path on one overfull line,
    /// particularly when it contains an unbroken revision identifier.
    pub(super) fn missing_listing_path(&mut self, path: &str) {
        let measure = if self.columns {
            self.measure * 0.5
        } else {
            self.measure
        };
        // The ASCII advance of cmtt10 and LM Mono is 0.525 em.
        if path.len() as f64 * 0.525 * self.em() > measure
            && path.contains(['/', '_', '.'])
            && path
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"./_:-".contains(&c))
            && !self.args.iter().any(|arg| arg == "xurl=true")
        {
            self.args.push("xurl=true".into());
        }
    }
}

#[test]
fn caption_package_distinguishes_the_class_and_local_overrides() {
    assert_eq!(
        caption_package(r"\newcommand{\note}{\usepackage{caption}}"),
        None
    );
    assert_eq!(
        caption_package(r"\RequirePackage{float, caption}\captionsetup[lstlisting]{font=small}"),
        Some(CaptionStyle::Colon)
    );
    assert_eq!(
        caption_package(r"\usepackage[labelsep=quad]{caption}"),
        Some(CaptionStyle::Custom)
    );
    assert_eq!(
        caption_package(r"\usepackage{subcaption}\captionsetup[figure]{font=small}"),
        Some(CaptionStyle::Custom)
    );
}

#[test]
fn js_latin_fonts_and_url_breaks_follow_loaded_packages() {
    let writer = |packages: &str| {
        Japanese::read(&format!(r"\documentclass{{jsarticle}}{packages}"), "Café")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let plain = writer(r"\newcommand{\setup}{\usepackage{lmodern,xurl}}");
    assert!(
        !plain.contains("modern=") && !plain.contains("xurl="),
        "{plain}"
    );
    let both = writer(r"\RequirePackage{amsmath, lmodern}\usepackage[hyphens]{xurl}");
    assert!(
        both.contains("modern=true") && both.contains("xurl=true"),
        "{both}"
    );
    let one = writer(r"\usepackage{url, lmodern}");
    assert!(
        one.contains("modern=true") && !one.contains("xurl="),
        "{one}"
    );
}

#[test]
fn empty_pagestyle_suppresses_the_running_folio() {
    let doc = Japanese::read(r"\documentclass{jsarticle}\pagestyle{empty}", "ABC").unwrap();
    assert!(doc
        .writer(&serde_json::Value::Null)
        .contains(r#"folio="none""#));
    assert!(!empty_pages(r"\newcommand{\cover}{\pagestyle{empty}}"));
    assert!(!empty_pages(r"\pagestyle{empty}\pagestyle{plain}"));
    assert!(empty_pages(r"\pagestyle {empty}{\pagestyle{plain}}"));
}

#[test]
fn mixed_running_heads_do_not_turn_plain_text_into_source() {
    for unsafe_head in [
        r"[$x$]",
        r"\input{other}$x$",
        r"$x$] \other[",
        r"$$a$$",
        r"trailing $",
    ] {
        assert!(mixed_head(unsafe_head).is_none(), "{unsafe_head}");
    }
    assert_eq!(running_text("ℓ¹"), Some(("ℓ¹".into(), true)));
    assert_eq!(
        running_text(r"\small Plain text"),
        Some(("Plain\u{a0}text".into(), false))
    );
    if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_some() {
        assert_eq!(
            mixed_head(r"\small\textcolor{muted}{\gtfamily 重み$\ell^1$積と\(x_2\)}"),
            Some(("running_title('[重み$ ℓ^1 $積と$ x_2 $])".into(), false))
        );
        assert!(mixed_head(r"未定義$\missing{}$").is_none());
    }
}

#[test]
fn running_head_rule_follows_fancyhdr_and_respects_an_explicit_zero() {
    let read = |extra: &str| {
        let source = format!(
            r"\documentclass[11pt]{{article}}\usepackage{{fancyhdr}}\pagestyle{{fancy}}
\fancyhf{{}}\fancyhead[R]{{\small\color{{muted}}Right head}}{extra}"
        );
        Japanese::read(&source, "body")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    assert!(read("").contains("head_rule=0.4"));
    assert!(read("").contains("right_head=\"Right\u{a0}head\""));
    assert!(!read(r"\renewcommand{\headrulewidth}{0pt}").contains("head_rule="));
    assert!(read(r"\def\headrulewidth{1.25pt}").contains("head_rule=1.25"));
    assert!(!read(r"\pagestyle{empty}").contains("head_rule="));
}

#[test]
fn header_length_after_geometry_moves_the_body_but_preserves_its_height() {
    let read = |before: &str, after: &str| {
        let source = format!(
            r"\documentclass[11pt,a4paper]{{article}}{before}
\usepackage[margin=25mm]{{geometry}}{after}"
        );
        Japanese::read(&source, "body")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let header = r"\setlength{\headheight}{14pt}";
    assert!(read(header, "").contains("margin=25"));
    let shifted = read("", header);
    assert!(
        shifted.contains("top=25.70") && shifted.contains("bottom=24.29"),
        "{shifted}"
    );
}

#[test]
fn magnified_jsarticle_retains_implicit_a4_with_hyperref_only() {
    let writer = |class: &str, options: &str, setup: &str| {
        let preamble = format!("\\documentclass[{options}]{{{class}}}\n{setup}");
        Japanese::read(&preamble, "本文")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let class = "jsarticle";
    let opts = "uplatex,dvipdfmx,11pt";
    let hyper = r"\usepackage[dvipdfmx,hidelinks]{hyperref}";
    let source = writer(class, opts, hyper);
    assert!(source.contains("size=11, papersize=false"), "{source}");
    let twelve = writer(class, "uplatex,12pt", r"\RequirePackage{hyperref}");
    assert!(twelve.contains("papersize=false"), "{twelve}");
    for (name, options) in [
        ("jsbook", opts),
        ("jsreport", opts),
        ("ltjsarticle", "11pt"),
        (class, "uplatex,10pt"),
        (class, "uplatex,11pt,nomag*"),
        (class, "uplatex,11pt,papersize"),
        (class, "uplatex,11pt,landscape"),
        (class, "uplatex,11pt,b5paper"),
        (class, "platex,11pt"),
    ] {
        let source = writer(name, options, hyper);
        assert!(!source.contains("papersize="), "{options}: {source}");
    }
    for setup in [
        "",
        r"% \usepackage{hyperref}",
        r"\newcommand{\foo}{\usepackage{hyperref}}",
        r"\usepackage{geometry,hyperref}",
        r"\RequirePackage{geometry}\usepackage{hyperref}",
        r"\geometry{margin=24mm}\usepackage{hyperref}",
        r"\usepackage[setpagesize=false]{hyperref}",
        r"\PassOptionsToPackage{setpagesize={false}}{hyperref}\usepackage{hyperref}",
        r"\usepackage{hyperref}\hypersetup{setpagesize=false}",
        r"\special{papersize=210mm,297mm}\usepackage{hyperref}",
    ] {
        let source = writer(class, opts, setup);
        assert!(!source.contains("papersize="), "{setup}: {source}");
    }
}

#[test]
fn class_header_overrides_do_not_request_geometry() {
    let doc = Japanese::read(
        r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{fancyhdr}
\pagestyle{fancy}\fancyhf{}\fancyhead[L]{\small 実験}
\setlength{\headheight}{14pt}
\setlength{\footskip}{28pt}",
        "本文",
    )
    .unwrap();
    let writer = doc.writer(&serde_json::Value::Null);
    assert!(writer.contains("headheight=14"), "{writer}");
    assert!(writer.contains("footskip=28"), "{writer}");
    assert!(writer.contains("left_head=\"実験\""), "{writer}");
    for key in ["margin=", "top=", "headsep="] {
        assert!(!writer.contains(key), "{writer}");
    }
}

#[test]
fn article_parskip_package_uses_class_pitch_and_declaration_order() {
    let writer = |size, setup: &str| {
        let source = format!(r"\documentclass[{size}pt]{{article}}{setup}");
        Japanese::read(&source, "Text.")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    for (size, gap) in [(10, "6"), (11, "6.8"), (12, "7.25")] {
        let opt = if size == 10 {
            String::new()
        } else {
            format!("size={size}, ")
        };
        assert_eq!(
            writer(size, r"\usepackage{amsmath, parskip}"),
            format!("article({opt}parskip={gap}, parindent=0, manuscript::get())")
        );
    }
    assert_eq!(
        writer(
            10,
            r"\setlength{\parskip}{1pt}\RequirePackage[skip={8pt plus 2pt},indent=3pt]{parskip}"
        ),
        "article(parskip=8, parindent=3, manuscript::get())"
    );
    assert_eq!(
        writer(
            10,
            r"\setlength{\parindent}{2pt}\usepackage[skip=.25\baselineskip,indent]{parskip}"
        ),
        "article(parskip=3, parindent=2, manuscript::get())"
    );
    assert_eq!(
        writer(
            10,
            r"\setlength\parindent{4pt}\usepackage[indent=\parindent]{parskip}\setlength\parskip{7pt}"
        ),
        "article(parskip=7, parindent=4, manuscript::get())"
    );
    assert_eq!(
        writer(
            11,
            r"\AtBeginDocument{\setlength{\parskip}{5pt}\setlength{\parindent}{1pt}}
              \usepackage{parskip}\setlength{\parskip}{7pt}
              \AtBeginDocument{\setlength{\parindent}{0pt}}"
        ),
        "article(size=11, parskip=5, parindent=0, manuscript::get())"
    );
    assert_eq!(
        writer(
            10,
            r"\usepackage{parskip}\setlength{\parskip}{0pt}\setlength{\parindent}{5pt}"
        ),
        "article(parskip=0, parindent=5, manuscript::get())"
    );
    assert_eq!(
        writer(
            10,
            r"\newcommand{\unused}{\usepackage{parskip}}\iffalse\usepackage{parskip}\fi"
        ),
        "article(manuscript::get())"
    );
}

#[test]
fn jsclasses_article_chooses_fonts_from_active_declarations_only() {
    let writer = |setup: &str| {
        let source = format!(r"\documentclass{{article}}{setup}");
        Japanese::read(&source, "Text.")
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let cm = "article(manuscript::get())";
    assert_eq!(writer(""), cm);
    assert_eq!(
        writer(r"\setlength{\parskip}{0pt}"),
        "article(parskip=0, manuscript::get())"
    );
    assert_eq!(writer(r"\usepackage[T1]{fontenc}"), cm);
    assert_eq!(
        writer(r"\newcommand{\unused}{\usepackage{lmodern,fontspec,xeCJK}}"),
        cm
    );
    assert_eq!(
        writer(r"\usepackage{amsmath, lmodern}"),
        "article(lmodern=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\RequirePackage{lmodern, xurl}"),
        "article(lmodern=true, xurl=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\usepackage{lmodern,microtype}"),
        "article(lmodern=true, microtype=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\usepackage[expansion=false]{microtype}"),
        "article(protrusion=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\usepackage{microtype}\microtypesetup{protrusion=false}"),
        "article(expansion=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\usepackage{microtype}\usepackage[dvipdfmx]{graphicx}"),
        cm
    );
    assert_eq!(writer(r"\newcommand{\unused}{\usepackage{microtype}}"), cm);
    assert_eq!(
        writer(r"\usepackage{xeCJK,microtype}"),
        "xearticle(manuscript::get())"
    );
    assert_eq!(
        writer(r"\RequirePackage[no-math]{fontspec}\usepackage{lmodern}"),
        "xearticle(english=true, manuscript::get())"
    );
    assert_eq!(
        writer(r"\usepackage[AutoFakeBold]{xeCJK}"),
        "xearticle(manuscript::get())"
    );
    assert_eq!(
        writer(r"\setmainfont{Latin Modern Roman}"),
        "xearticle(english=true, manuscript::get())"
    );
}

#[test]
fn jsclasses_article_selects_ptex_only_for_japanese_text() {
    let writer = |class: &str, setup: &str, body: &str| {
        let source = format!(r"\documentclass{class}{{article}}{setup}");
        Japanese::read(&source, body)
            .unwrap()
            .writer(&serde_json::Value::Null)
    };
    let ptex = r#"article(japanese="ptex", manuscript::get())"#;
    let cm = "article(manuscript::get())";
    let driver = r"\usepackage[dvipdfmx,unicode,hidelinks]{hyperref}";
    assert_eq!(writer("", driver, "本文。"), ptex);
    assert_eq!(writer("[uplatex]", "", "本文。"), ptex);
    assert_eq!(writer("[dvipdfmx]", "", "本文。"), ptex);
    assert_eq!(writer("", driver, "Text."), cm);
    assert_eq!(writer("", driver, "Text. % 日本語の注記\nMore."), cm);
    assert_eq!(
        writer("[dvipdfmx]", r"\title{和文}", r"\maketitle Text."),
        ptex
    );
    assert_eq!(writer("", "\n% !TeX program = uplatex\n", "本文。"), ptex);
    assert_eq!(
        writer("[dvipdfmx]", "\n% !TeX program = xelatex\n", "本文。"),
        cm
    );
    assert_eq!(writer("", "", "本文。"), cm);
    assert_eq!(
        writer(
            "",
            r"\newcommand{\unused}{\usepackage[dvipdfmx]{graphicx}}",
            "本文。"
        ),
        cm
    );
    assert_eq!(
        writer(
            "",
            r"\usepackage[dvipdfmx]{graphicx}\usepackage{xeCJK}",
            "本文。"
        ),
        "xearticle(manuscript::get())"
    );
    assert_eq!(
        writer(
            "",
            r"\RequirePackage[dvipdfmx]{graphicx}\usepackage{luatexja}",
            "本文。"
        ),
        cm
    );
}

#[test]
fn standard_article_uses_authors_sheet_without_js_magnification() {
    let doc = Japanese::read(
        r"\documentclass[11pt,a4paper]{article}
\usepackage[margin=25mm]{geometry}",
        "A paragraph.",
    )
    .unwrap();
    assert!((doc.measure - 160. * MM).abs() < 0.01);
    assert!((doc.leading - 13.6 * PT).abs() < 0.01);
    assert_eq!(doc.mag(), 1.);
    assert!(doc.english);
    assert_eq!(doc.abstract_name, "Abstract");
    let writer = doc.writer(&serde_json::Value::Null);
    assert!(writer.contains("margin=25"), "{writer}");
    assert!(writer.contains("stock=\"a4\""), "{writer}");
    assert!(!writer.contains("chars="), "{writer}");
    let us = Japanese::read(
        r"\documentclass{article}
\usepackage{geometry}\geometry{margin=0.8in}",
        "A paragraph.",
    )
    .unwrap();
    assert!((us.measure - (612. - 2. * 0.8 * 72.)).abs() < 0.01);
    assert!((us.leading - 12. * PT).abs() < 0.01);
}

#[test]
fn standard_article_preserves_the_class_measure_in_both_column_modes() {
    for (opts, width, expected) in [
        ("a5paper", 276., r#"article(stock="a5", manuscript::get())"#),
        (
            "b5paper",
            345.,
            r#"article(stock="iso-b5", manuscript::get())"#,
        ),
        ("twocolumn", 469., "article(columns=2, manuscript::get())"),
        ("twocolumn,onecolumn", 345., "article(manuscript::get())"),
        (
            "a4paper,twocolumn,twoside",
            452.,
            r#"article(stock="a4", twoside=true, columns=2, manuscript::get())"#,
        ),
    ] {
        let source = format!(r"\documentclass[{opts}]{{article}}");
        let doc = Japanese::read(&source, "Signal.").unwrap();
        assert!((doc.measure - width * PT).abs() < 0.001, "{opts}");
        assert_eq!(doc.writer(&serde_json::Value::Null), expected);
    }
    let doc = Japanese::read(
        r"\documentclass[twocolumn,11pt]{article}
\usepackage{fontspec}
\usepackage[margin=25mm]{geometry}
\setlength{\columnsep}{22pt}
\setlength{\columnseprule}{.4pt}",
        "Signal.",
    )
    .unwrap();
    assert!((doc.measure - (612. - 50. * MM)).abs() < 0.001);
    let writer = doc.writer(&serde_json::Value::Null);
    assert!(writer.starts_with("xearticle("), "{writer}");
    for option in [
        "size=11",
        "margin=25",
        "columns=2",
        "gutter=22",
        "column_rule=0.4",
    ] {
        assert!(writer.contains(option), "{writer}");
    }
}

#[test]
fn article_prints_just_the_authors_options() {
    let doc = Japanese::read(
        r"\documentclass[a4paper,11pt]{ltjsarticle}
\usepackage[margin=23mm]{geometry}
\setlength{\parskip}{6pt}",
        "",
    )
    .unwrap();
    assert_eq!(
        doc.writer(&serde_json::Value::Null),
        "ltjsarticle(size=11, margin=23, parskip=6, manuscript::get())"
    );
}

/// Keep physical spaces short and editable, including the common 2mm,
/// 3mm and 5mm skips. The compositor rounds at the device boundary.
pub(super) fn space_call(mp: i32) -> String {
    let mm = mp as f64 / (1000. * MM);
    let neat = (mm * 100.).round() / 100.;
    if (neat * MM * 1000.).round() as i32 == mp {
        format!("\\vspace({})", decimal(neat))
    } else {
        format!("\\vskip({})", decimal(mp as f64 / 1000.))
    }
}
