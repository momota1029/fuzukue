use super::*;
mod labels;

const SANS_REFERENCE: &str = r"\hyperref[#1]{\textsf{(\ref*{#1})}}";

// Only lift a color that spans the entire formula. A change partway
// through a sum must never tint its other terms or the following text.
fn display_color(preamble: &str, body: &str) -> Option<([u8; 3], String)> {
    let mut body = body.trim();
    if let Some((inside, "")) = group(body) {
        body = inside.trim();
    }
    let (cmd @ ("color" | "textcolor"), tail) = command(body)? else {
        return None;
    };
    let (rgb, tail) = theme::color_argument(preamble, tail)?;
    let (formula, directives) = if cmd == "textcolor" {
        let (inner, suffix) = group(tail.trim())?;
        // The equation number and its destination belong to amsmath.
        // They follow the colored expression in a standalone export.
        let mut rest = suffix.trim();
        while !rest.is_empty() {
            let (name, arg) = command(rest)?;
            let arg = match name {
                "tag" => arg.trim_start_matches('*'),
                "label" => arg,
                _ => return None,
            };
            rest = group(arg)?.1.trim_start();
        }
        (inner.trim(), suffix)
    } else {
        (tail.trim(), "")
    };
    if formula.is_empty() || formula.contains(r"\color") || formula.contains(r"\textcolor") {
        return None;
    }
    Some((rgb?, format!("{formula}{directives}")))
}

#[test]
fn only_a_whole_formula_is_painted_as_a_display() {
    assert_eq!(
        display_color("", r"\textcolor[RGB]{0,0,255}{x=y}"),
        Some(([0, 0, 255], "x=y".into()))
    );
    assert_eq!(
        display_color("", r"{\color{red} a=b.}"),
        Some(([255, 0, 0], "a=b.".into()))
    );
    assert_eq!(
        display_color("", r"\textcolor{red}{a}\tag*{H1}\label{prior}"),
        Some(([255, 0, 0], r"a\tag*{H1}\label{prior}".into()))
    );
    for partial in [
        r"\textcolor{red}{x}+y",
        r"\textcolor{red}{x}\label{term}+y",
        r"{\color{blue} x}+y",
        r"\color{blue}x\color{red}y",
    ] {
        assert_eq!(display_color("", partial), None, "{partial}");
    }
}

/// Some PDF workflows wrap the original ordering relation to make its
/// copied text unambiguous. A native relation already provides that text.
/// Accept only a single saved symbol with a matching ActualText value.
fn accessible_relation(cmd: &str, short: &str) -> Option<&'static str> {
    let (point, symbol) = match cmd {
        "preceq" => ("227C", r"\preccurlyeq "),
        "succeq" => ("227D", r"\succcurlyeq "),
        _ => return None,
    };
    let (inner, "") = group(short.strip_prefix(r"\mathrel")?)? else {
        return None;
    };
    let (saved, after) = if let Some(s) = inner.strip_prefix(r"\BeginAccSupp") {
        let (data, s) = group(s)?;
        if !data
            .split(',')
            .any(|item| item.strip_prefix("ActualText=") == Some(point))
        {
            return None;
        }
        let (name, rest) = command(s)?;
        (name, rest.strip_prefix(r"\EndAccSupp{}")?)
    } else {
        let (data, s) = group(inner.strip_prefix(r"\special")?)?;
        if !data.ends_with(&format!("/ActualText<FEFF{point}>>>BDC")) {
            return None;
        }
        let (name, rest) = command(s)?;
        (name, rest.strip_prefix(r"\special{pdf:codeEMC}")?)
    };
    (after.is_empty() && saved.len() > cmd.len() && saved.ends_with(cmd)).then_some(symbol)
}

/// TeX prints individual delimiters, including [a,b), kets and
/// delimiters spanning rows. Do not ask the expression parser to match
/// those as grammar. Keep real pairs available to automatic sizing.
fn loose_fences(mut s: &str) -> BTreeMap<usize, &'static str> {
    let source = s;
    let mut pending = Vec::new();
    let mut loose = BTreeMap::new();
    let mut last_cell = usize::MAX;
    while let Some(i) = s.find(['\\', '(', ')', '[', ']', '&']) {
        s = &s[i..];
        let at = s.len();
        let (mark, t) = if let Some((cmd, t)) = command(s) {
            if matches!(
                cmd,
                "left"
                    | "right"
                    | "big"
                    | "Big"
                    | "bigg"
                    | "Bigg"
                    | "bigl"
                    | "bigr"
                    | "biggl"
                    | "biggr"
                    | "Bigl"
                    | "Bigr"
                    | "Biggl"
                    | "Biggr"
            ) {
                s = arg(t).map_or(t, |p| p.1);
                continue;
            }
            if matches!(cmd, "text" | "hbox" | "mbox" | "operatorname") {
                s = group(t).map_or(t, |p| p.1);
                continue;
            }
            (cmd, t)
        } else {
            (&s[..1], &s[1..])
        };
        s = t;
        match mark {
            "&" | "\\" | "cr" => last_cell = at,
            "(" => pending.push((at, ")", " paren.l ")),
            "[" => pending.push((at, "]", " bracket.l ")),
            "{" | "lbrace" => pending.push((at, "}", " brace.l ")),
            "langle" => pending.push((at, "rangle", " angle.l ")),
            ")" | "]" | "rangle" | "}" | "rbrace" => {
                let mark = if mark == "rbrace" { "}" } else { mark };
                if let Some((n, right, left_code)) = pending.pop() {
                    // An automatically paired delimiter must never turn
                    // an alignment's column or row separators into content.
                    // Inner matrices own their separators, as in a subscript.
                    if right == mark
                        && (n <= last_cell
                            || !ams::spans_alignment(&source[source.len() - n..source.len() - at]))
                    {
                        continue;
                    }
                    loose.insert(n, left_code);
                }
                loose.insert(
                    at,
                    match mark {
                        "}" => " brace.r ",
                        ")" => " paren.r ",
                        "]" => " bracket.r ",
                        _ => " angle.r ",
                    },
                );
            }
            _ => {}
        }
    }
    for (at, _, left) in pending {
        loose.insert(at, left);
    }
    loose
}

fn math_style(cmd: &str) -> Option<&'static str> {
    match cmd {
        "displaystyle" => Some("display"),
        "textstyle" => Some("inline"),
        "scriptstyle" => Some("script"),
        "scriptscriptstyle" => Some("scriptscript"),
        _ => None,
    }
}

/// Plain \| and \Vert are ordinary atoms in TeX. A style declaration
/// between them outlives the second bar. Turn just these two marks into
/// individual atoms before building the style call, so that the end of
/// the norm cannot close the call (or swallow the next norm's opener).
fn norms_across_styles(input: &str) -> Option<String> {
    if !input.contains("style") || !(input.contains(r"\|") || input.contains(r"\Vert")) {
        return None;
    }
    let mut s = input;
    let mut groups = vec![None];
    let mut ranges = Vec::new();
    while let Some(i) = s.find(['\\', '{', '}', '&']) {
        s = &s[i..];
        let at = input.len() - s.len();
        if let Some((cmd, tail)) = command(s) {
            s = tail;
            let pending = groups.last_mut().unwrap();
            match cmd {
                "|" | "Vert" => {
                    let this = at..input.len() - tail.len();
                    if let Some((left, crossed)) = pending.take() {
                        if crossed {
                            ranges.extend([left, this]);
                        }
                    } else {
                        *pending = Some((this, false));
                    }
                }
                "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "biggl"
                | "biggr" | "Bigl" | "Bigr" | "Biggl" | "Biggr" => {
                    s = arg(tail).map_or(tail, |(_, rest)| rest);
                    if cmd == "left" {
                        groups.push(None);
                    } else if cmd == "right" && groups.len() > 1 {
                        groups.pop();
                    }
                }
                "text" | "hbox" | "mbox" | "operatorname" => {
                    s = group(tail).map_or(tail, |(_, rest)| rest)
                }
                "\\" | "cr" => *pending = None,
                _ if math_style(cmd).is_some() => {
                    if let Some((_, crossed)) = pending {
                        *crossed = true;
                    }
                }
                _ => (),
            }
        } else {
            match s.as_bytes()[0] {
                b'{' => groups.push(None),
                b'}' if groups.len() > 1 => {
                    groups.pop();
                }
                _ => *groups.last_mut().unwrap() = None,
            }
            s = &s[1..];
        }
    }
    if ranges.is_empty() {
        return None;
    }
    ranges.sort_unstable_by_key(|r| r.start);
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    for range in ranges {
        out.push_str(&input[pos..range.start]);
        out.push('‖');
        pos = range.end;
    }
    out.push_str(&input[pos..]);
    Some(out)
}

#[test]
fn only_norms_split_by_a_style_in_the_same_group_need_literal_bars() {
    assert_eq!(
        norms_across_styles(r"\|f-\textstyle\int f\|_2^2\le\|Df\|_2^2").as_deref(),
        Some(r"‖f-\textstyle\int f‖_2^2\le\|Df\|_2^2")
    );
    for s in [
        r"\|{\textstyle\int f}\|",
        r"\textstyle\|x\|",
        r"\left\|\scriptstyle x\right\|",
        r"\|x&\textstyle y\|",
        r"\|x\text{\textstyle y}\|",
    ] {
        assert_eq!(norms_across_styles(s), None, "{s}");
    }
}

/// A style declaration lasts until the end of this group or alignment
/// cell. Skip balanced inner groups, including literal escaped braces.
fn styled_part(mut s: &str) -> (&str, &str) {
    let start = s;
    let loose = loose_fences(s);
    let mut pairs = 0;
    while !s.is_empty() {
        if s.starts_with(['}', '&'])
            || s.starts_with(r"\\")
            || s.starts_with(r"\end{")
            || loose.contains_key(&s.len())
                && (s.starts_with([')', ']'])
                    || s.starts_with(r"\}")
                    || s.starts_with(r"\rbrace")
                    || s.starts_with(r"\rangle"))
        {
            break;
        }
        if let Some((cmd, t)) = command(s) {
            match cmd {
                "left" => pairs += 1,
                "right" if pairs == 0 => break,
                "right" => pairs -= 1,
                "begin" => {
                    if let Some((name, body)) = group(t) {
                        if let Some((_, tail)) = environments::parts(body, name) {
                            s = tail;
                            continue;
                        }
                    }
                }
                _ => (),
            }
            s = t;
        } else if let Some((_, t)) = group(s) {
            s = t;
        } else {
            s = &s[s.chars().next().unwrap().len_utf8()..];
        }
    }
    (&start[..start.len() - s.len()], s)
}

#[test]
fn a_style_owns_closed_inner_fences_arrows_and_matrices() {
    for body in [
        r"\prod_i\left[1+x_i\right]",
        r"a\rightarrow b",
        r"\left[\begin{matrix}a&b\\c&d\end{matrix}\right]",
    ] {
        for end in [r"\right)", "&y", r"\\"] {
            let raw = format!("{body}{end}");
            assert_eq!(styled_part(&raw), (body, end));
        }
    }
}

// Find the closing side of this particular \left. Nested absolute values
// and scalable fences often appear inside a split display.
fn matching_right(input: &str) -> Option<(&str, &str)> {
    let mut s = input;
    let mut depth = 0usize;
    while let Some(i) = s.find('\\') {
        let (name, t) = command(&s[i..])?;
        if name == "left" {
            depth += 1;
        } else if name == "right" {
            if depth == 0 {
                return Some((&input[..input.len() - s.len() + i], t.trim_start()));
            }
            depth -= 1;
        }
        s = t;
    }
    None
}

fn evaluation(input: &str) -> Option<(&str, &str)> {
    let (body, right) = matching_right(input.trim_start().strip_prefix('.')?)?;
    let tail = if let Some(tail) = right.strip_prefix('|') {
        tail
    } else {
        let ("rvert" | "vert", tail) = command(right)? else {
            return None;
        };
        tail
    };
    (!body.trim().is_empty()).then_some((body, tail))
}

/// TeX's explicitly sized delimiters are independent atoms. In particular,
/// an aligned equation may put the two sides in different rows or cells.
fn fixed_fence<'a>(
    doc: &Document,
    cmd: &str,
    input: &'a str,
    operand: bool,
) -> Option<(String, &'a str)> {
    // \mathrel may enclose an arbitrary formula. Consume the wrapper
    // only when its entire argument is a single sized vertical bar.
    let (cmd, input, wrapper) = if cmd == "mathrel" {
        let (body, after) = group(input.trim_start())?;
        let (size, mark) = command(body.trim())?;
        (size, mark, Some(after))
    } else {
        (cmd, input, None)
    };
    let size = cmd.strip_suffix(['l', 'r', 'm']).unwrap_or(cmd);
    if !matches!(size, "big" | "Big" | "bigg" | "Bigg") {
        return None;
    }
    let input = input.trim_start();
    // Keep the size visible to Yuami while it chooses the surrounding
    // fences. A temporary text token would make \abs{\bigl(x\bigr)}
    // indistinguishable from \abs{x} until after that choice.
    let (mark, tail) = arg(input)?;
    let (class, mark) = match mark {
        "(" | "[" | r"\{" | r"\lbrace" | r"\langle" | r"\lfloor" | r"\lceil" => ("mathopen", mark),
        ")" | "]" | r"\}" | r"\rbrace" | r"\rangle" | r"\rfloor" | r"\rceil" => ("mathclose", mark),
        "|" | r"\lvert" | r"\rvert" | r"\vert" if wrapper.is_some() || cmd.ends_with('m') => {
            ("mathrel", "|")
        }
        "|" | r"\lvert" | r"\rvert" | r"\vert" => ("mathord", "|"),
        r"\|" | r"\lVert" | r"\rVert" | r"\Vert" => ("mathord", r"\|"),
        "/" => ("mathord", "/"),
        _ => return None,
    };
    let tail = match wrapper {
        Some(after) if class == "mathrel" && tail.is_empty() => after,
        Some(_) => return None,
        None => tail,
    };
    // Bare \big( is Ord. Translating it as Open drops Op–Ord on
    // the left and Ord–Op on the right, as in \int\!\Big(\cos x.
    let ordinary = cmd == size && class == "mathopen";
    let before = if ordinary && operand { r"\," } else { "" };
    let after = if ordinary
        && command(tail.trim_start())
            .is_some_and(|(next, t)| operator_tail(next, t, doc.operator_suffix(next)).is_some())
    {
        r"\,"
    } else {
        ""
    };
    Some((format!(r"{before}\{class}{{\{size}{mark}}}{after}"), tail))
}

#[test]
fn fixed_mid_keeps_the_relation_class_and_the_rest_of_the_formula() {
    let doc = Document::default();
    for size in ["big", "Big", "bigg", "Bigg"] {
        for mark in ["|", r"\vert"] {
            let suffix = format!("{mark} x");
            let wrapped = format!(r"{{ \{size}{mark} }} x");
            let expected = Some((format!(r"\mathrel{{\{size}|}}"), " x"));
            assert_eq!(
                fixed_fence(&doc, &format!("{size}m"), &suffix, false),
                expected
            );
            assert_eq!(fixed_fence(&doc, "mathrel", &wrapped, false), expected);
            assert_eq!(
                fixed_fence(&doc, size, &suffix, false),
                Some((format!(r"\mathord{{\{size}|}}"), " x"))
            );
        }
    }
    assert_eq!(fixed_fence(&doc, "mathrel", r"{\Big|x}", false), None);
    assert_eq!(fixed_fence(&doc, "mathrel", r"{\Big(}", false), None);
}

#[test]
fn sized_operator_macros_keep_the_gap_only_after_a_single_operator() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass{amsart}
\newcommand{\dist}{\operatorname{dist}}
\newcommand{\best}{\operatorname*{best}}
\newcommand{\other}{\operatorname{dist}x}
\begin{document}
$\dist\big(x\big)$ and $\best_i\Big[y\Big]$.
$\dist\bigl(z\bigr)$ and $\other\big(w\big)$.
\end{document}",
        false,
    )?;
    assert!(
        doc.text.contains(r"\dist\,\mathopen{\big(}"),
        "{}",
        doc.text
    );
    assert!(doc.text.contains(r"\,\mathopen{\Big[}"), "{}", doc.text);
    assert_eq!(doc.text.matches(r"\,\mathopen{").count(), 2, "{}", doc.text);
    Ok(())
}

#[test]
fn plain_sized_fences_preserve_gaps_for_operators_on_either_side() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass{amsart}
\newcommand{\dist}{\operatorname{dist}}
\begin{document}
$\big(\cos x\big)$ and $\int\!\Big(\cos x\Big)$.
$\big[\dist(X)\big]$ and $\bigl(\cos y\bigr)$.
$\Bigl[\sin x\Bigr]$ and $\big( x \big)$.
$\int\!\Bigl(y\Bigr)$.
\end{document}",
        false,
    )?;
    assert!(doc.text.contains(r"\mathopen{\big(}\,"), "{}", doc.text);
    assert!(doc.text.contains(r"\int\mathopen{\Big(}\,"), "{}", doc.text);
    assert!(
        doc.text.contains(r"\int\!\mathopen{\Big(}y"),
        "{}",
        doc.text
    );
    assert!(doc.text.contains(r"\mathopen{\big[}\,"), "{}", doc.text);
    assert_eq!(doc.text.matches(r"}\,").count(), 3, "{}", doc.text);
    Ok(())
}

fn after_highlight_array(tail: &str) -> Option<&str> {
    let ("array", next) = group(tail)? else {
        return None;
    };
    let (spec, content) = group(next)?;
    let (rows, rest) = environments::parts(content, "array")?;
    alignment::Array::read(spec, rows)?;
    Some(rest)
}

// Substacks and parsed arrays keep their rows inside one mathematical atom.
// A separator outside that atom would split the highlight across cells.
fn highlightable(mut body: &str) -> bool {
    while let Some(i) = body.find(['\\', '&']) {
        let Some((name, tail)) = command(&body[i..]) else {
            return false;
        };
        match name {
            "\\" => return false,
            "begin" => {
                let Some(rest) = after_highlight_array(tail) else {
                    return false;
                };
                body = rest;
            }
            "substack" => body = group(tail).map_or(tail, |(_, rest)| rest),
            _ => body = tail,
        }
    }
    true
}

#[test]
fn highlights_keep_only_internal_array_separators() {
    let array = r"\begin{array}{ll}a&b\\[2pt]c&d\end{array}";
    assert!(highlightable(&format!(r"x+{array}+\substack{{p\\q}}")));
    assert!(!highlightable(&format!("{array} & z")));
    assert!(!highlightable(&format!(r"{array}\\z")));
    assert!(!highlightable(r"\begin{array}{ll}a&b"));
    assert!(!highlightable(r"\begin{array}{?}a&b\end{array}"));
    assert!(!highlightable(r"\begin{align}a&=b\end{align}"));
}

// Only emit fixed grammar and a validated operator name. Simple unstarred
// declarations stay with the converter, which preserves macro use sites.
pub(super) fn operator(name: &str, limits: bool) -> Option<String> {
    // The TeX exporter encloses punctuation and digits in a single
    // \text group. Plain alphabetic operators and words separated by
    // thin math spaces already have their own representations.
    if let Some((label, "")) = name.strip_prefix(r"\text").and_then(group) {
        if !label
            .bytes()
            .any(|b| b.is_ascii_digit() || matches!(b, b',' | b'-'))
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b',' | b'-'))
        {
            return None;
        }
        let op = if limits { "limits" } else { "op" };
        return Some(format!(" {op}(\"{label}\") "));
    }
    if let Some((base, sub)) = name.split_once('_') {
        let sub = sub
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .unwrap_or(sub);
        if !base.is_empty()
            && base.bytes().all(|v| v.is_ascii_alphabetic())
            && (1..=16).contains(&sub.len())
            && sub.bytes().all(|v| v.is_ascii_digit())
        {
            let op = if limits { "limits" } else { "op" };
            return Some(format!(r#" {op}("{base}")_{sub} "#));
        }
    }
    let label = name
        .replace(r"\,", " ")
        .replace(r"\ ", " ")
        .replace('~', " ");
    if label.is_empty()
        || !limits && !label.contains([',', ' ', '-'])
        || !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | ',' | '-'))
    {
        return None;
    }
    let op = if limits { "limits" } else { "op" };
    Some(format!(" {op}(\"{label}\") "))
}

#[test]
fn exported_operator_labels_keep_commas_and_limit_placement() {
    assert_eq!(operator(r"\text{conc,G}", false), operator("conc,G", false));
    assert_eq!(
        operator(r"\text{case 1}", true).as_deref(),
        Some(" limits(\"case 1\") ")
    );
    for name in [
        r"\text{plain}",
        r"\text{arg min}",
        r"\text{A,B}x",
        r"\text{a,\foo}",
    ] {
        assert_eq!(operator(name, false), None);
    }
}

// A TeX alignment may omit trailing cells. The drawing engine requires
// rectangular rows. Restrict this to flat matrices with a literal column
// count and preserve every supplied cell, including its original order.
fn pad_matrix(body: &str) -> Option<String> {
    if !body.contains(r"\hdotsfor") || body.contains(r"\begin{") {
        return None;
    }
    let mut width = 0;
    let rows = body
        .split(r"\\")
        .map(|row| {
            let mut count = row.matches('&').count() + 1;
            if let Some((_, t)) = row.split_once(r"\hdotsfor") {
                let span = group(skip_option(t))?.0.parse::<usize>().ok()?;
                if !(1..=24).contains(&span) {
                    return None;
                }
                count += span - 1;
            }
            width = width.max(count);
            Some((row, count))
        })
        .collect::<Option<Vec<_>>>()?;
    if width > 24
        || rows.len() > 64
        || !rows.iter().any(|(s, n)| !s.trim().is_empty() && *n < width)
    {
        return None;
    }
    Some(
        rows.into_iter()
            .map(|(row, n)| {
                let mut s = row.to_owned();
                if !row.trim().is_empty() {
                    s.push_str(&r"&\text{ }".repeat(width - n));
                }
                s
            })
            .collect::<Vec<_>>()
            .join(r"\\"),
    )
}

#[cfg(test)]
#[test]
fn pads_only_omitted_trailing_cells() {
    assert_eq!(
        pad_matrix(r"a&b\\\hdotsfor{3}\\x&y&z").as_deref(),
        Some(r"a&b&\text{ }\\\hdotsfor{3}\\x&y&z")
    );
    assert_eq!(pad_matrix(r"a&b\\c&d"), None);
    assert_eq!(pad_matrix(r"a\\\hdotsfor{65535}"), None);
}

fn annotated_arrow(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "xmapsto" => r"\longmapsto",
        "xrightarrow" => r"\longrightarrow",
        "xleftarrow" => r"\longleftarrow",
        "xleftrightarrow" => r"\longleftrightarrow",
        "xRightarrow" => r"\Longrightarrow",
        "xrightleftharpoons" => r"\rightleftharpoons",
        "xhookrightarrow" => r"\hookrightarrow",
        "xhookleftarrow" => r"\hookleftarrow",
        "xLeftarrow" => r"\Longleftarrow",
        "xLeftrightarrow" => r"\Longleftrightarrow",
        _ => return None,
    })
}

// Keep the negation attached to its relation. An unknown control word
// must remain in the review rather than losing the slash.
fn negated_relation(t: &str) -> Option<(&'static str, &str)> {
    let t = t.trim_start();
    for (c, glyph) in [('=', r"\neq "), ('<', r"\nless "), ('>', r"\ngtr ")] {
        if let Some(next) = t.strip_prefix(c) {
            return Some((glyph, next));
        }
    }
    let (name, tail) = command(t)?;
    let glyph = match name {
        "in" => r"\notin ",
        // Keep \not followed by a long arrow intact for Yuami. The
        // precomposed negated arrows below have shorter shafts.
        "to" | "rightarrow" => r"\nrightarrow ",
        "Rightarrow" | "implies" => r"\nRightarrow ",
        "Leftarrow" | "impliedby" => r"\nLeftarrow ",
        "Leftrightarrow" | "iff" => r"\nLeftrightarrow ",
        "equiv" => r"\nequiv ",
        "cong" => r"\ncong ",
        "sim" => r"\nsim ",
        "simeq" => r"\nsimeq ",
        "approx" => r"\napprox ",
        "lt" => r"\nless ",
        "gt" => r"\ngtr ",
        "le" | "leq" => r"\nleq ",
        "ge" | "geq" => r"\ngeq ",
        "prec" => r"\nprec ",
        "succ" => r"\nsucc ",
        "preceq" => r"\npreceq ",
        "succeq" => r"\nsucceq ",
        "parallel" => r"\nparallel ",
        "mid" => r"\nmid ",
        "subseteq" => r"\nsubseteq ",
        "supseteq" => r"\nsupseteq ",
        _ => return None,
    };
    Some((glyph, tail))
}

struct Rule<'a> {
    // A paragraph or explicit line break starts another display.
    before: Option<&'static str>,
    left: Option<&'a str>,
    right: Option<&'a str>,
    premises: Vec<&'a str>,
    conclusions: Vec<&'a str>,
}

// Parse the complete block before writing anything. Unsupported options
// or material between rules must remain visible for review as one block.
fn inferences(mut input: &str) -> Option<Vec<Rule<'_>>> {
    let mut rules = Vec::new();
    let mut before = None;
    while !input.trim().is_empty() {
        if input[..input.len() - input.trim_start().len()]
            .matches('\n')
            .count()
            > 1
        {
            before = None;
        }
        let (name, s) = command(input.trim_start())?;
        if matches!(name, "quad" | "qquad" | "and" | "\\" | "par") {
            before = match (before, name) {
                (None, _) | (_, "\\" | "par") => None,
                (_, "quad") => Some(" quad "),
                _ => Some(" wide "),
            };
            input = s;
            continue;
        }
        if name != "inferrule" || rules.len() >= 128 {
            return None;
        }
        let (rule, s) = inference(s, before)?;
        rules.push(rule);
        before = Some(" ");
        input = s;
    }
    (!rules.is_empty()).then_some(rules)
}

fn inference<'a>(s: &'a str, before: Option<&'static str>) -> Option<(Rule<'a>, &'a str)> {
    let s = s.strip_prefix('*').unwrap_or(s);
    let (opts, s) = option(s).unwrap_or(("", s));
    let mut left = None;
    let mut right = None;
    for field in fields(opts, ',')?.into_iter().filter(|v| !v.is_empty()) {
        let (side, value) = field.split_once('=').unwrap_or(("left", field));
        let value = value.trim();
        let value = match group(value) {
            Some((v, "")) => v,
            _ => value,
        };
        if value.len() > 100 || value.contains(['\\', '{', '}', '$', '"', '\n']) {
            return None;
        }
        match side.trim() {
            "Right" | "right" if right.is_none() => right = Some(value),
            "Left" | "left" if left.is_none() => left = Some(value),
            _ => return None,
        }
    }
    let (top, s) = group(s)?;
    let (bottom, s) = group(s)?;
    let premises = alignment::rows(top)?;
    let conclusions = alignment::rows(bottom)?;
    if conclusions.is_empty() || premises.len() + conclusions.len() > 48 {
        return None;
    }
    Some((
        Rule {
            before,
            left,
            right,
            premises,
            conclusions,
        },
        s,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathContext {
    Sequence,
    Argument,
    ArrayCell,
    MatrixCell,
    Rule,
}

#[test]
fn binary_operators_keep_their_nucleus_during_normalization() -> Result<()> {
    for (input, expected) in [
        (r"A\mathbin\triangle B", r"A\mathbin{\triangle} B"),
        (r"A\mathbin{\triangle}B", r"A\mathbin{\triangle}B"),
        (r"x\mathbin+y", r"x\mathbin{+}y"),
        (r"\triangle ABC", r"\triangle ABC"),
        (r"\mathbin{\llcorner}A", r"\mathbin{\llcorner}A"),
        (
            r"\mathbin{\mkern-3mu\circ\mkern-3mu}",
            r"\mathbin{\!\circ\!}",
        ),
    ] {
        let mut doc = Document::default();
        doc.math_text(input, 0)?;
        assert_eq!(doc.text, expected, "{input}");
    }
    Ok(())
}

#[test]
fn empty_atom_before_an_alignment_tab_retains_relation_glue() -> Result<()> {
    for (formula, count) in [
        (r"\begin{aligned}a={}&b\\&+c\end{aligned}", 1),
        (r"\begin{split}a= {} &b\\&+c\end{split}", 1),
        (r"\begin{aligned}a=&b\\c&=d\end{aligned}", 0),
        (r"a={}b", 0),
        (r"\begin{aligned}a{}&=b\end{aligned}", 0),
    ] {
        let mut doc = Document::default();
        doc.math_text(formula, 0)?;
        assert_eq!(doc.text.matches(r"\;").count(), count, "{formula}");
    }
    Ok(())
}

#[test]
fn only_a_semicolon_in_an_exposed_row_position_needs_a_name() -> Result<()> {
    for (input, named) in [
        (r"a;b+\text{;}", 0),
        (r"\begin{gathered}f(x;y)\\\text{;}\end{gathered}", 0),
        (r"(\begin{gathered}a;b\\c\end{gathered})", 1),
        (r"\boxed{\begin{aligned}x&=a;b\\y&=c\end{aligned}}", 1),
        (r"\begin{bmatrix}x;y&z\\u&v\end{bmatrix}", 1),
        (r"\begin{cases}a;b&c\\d&e\end{cases}", 0),
    ] {
        let mut doc = Document::default();
        doc.math_text(input, 0)?;
        let count = doc
            .markers
            .iter()
            .filter(|s| s.trim() == "semicolon")
            .count();
        assert_eq!(count, named, "{input} {:?}", doc.markers);
    }
    let mut doc = Document::default();
    doc.rule_group("infer(", &["P;Q", "R"], 0)?;
    assert!(doc.markers.iter().any(|s| s.trim() == "semicolon"));
    assert!(doc.markers.iter().any(|s| s.trim() == ";"));
    Ok(())
}

impl Document {
    fn rule_group(&mut self, prefix: &str, lines: &[&str], depth: usize) -> Result<()> {
        // Macros can introduce a comma at this level. A one-element
        // premises(...) protects it from infer's argument separator
        // without turning mathematical punctuation into quoted text.
        let start = self.markers.len();
        self.atom(prefix);
        if lines.is_empty() {
            self.atom(r#" "" "#);
        }
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                self.atom("; ");
            }
            self.formula_body(line.trim(), depth + 1, MathContext::Rule)?;
        }
        if lines.len() > 1 || self.markers[start + 1..].iter().any(|x| x == ", ") {
            self.markers[start].push_str("premises(");
            self.atom(")");
        }
        Ok(())
    }
    fn write_rule(&mut self, rule: &Rule<'_>, depth: usize) -> Result<()> {
        if let Some(name) = rule.left {
            self.text.push_str(&format!(r"\text{{{name}}}\;"));
        }
        self.rule_group("infer(", &rule.premises, depth)?;
        self.rule_group(", ", &rule.conclusions, depth)?;
        if let Some(name) = rule.right {
            self.atom(&format!(", \"{name}\""));
        }
        self.atom(")");
        Ok(())
    }

    pub(super) fn mathpar(&mut self, body: &str) -> Result<bool> {
        let clean = strip_comments(body);
        let Some(rules) = inferences(&clean) else {
            return Ok(false);
        };
        for (i, rule) in rules.into_iter().enumerate() {
            if let Some(gap) = rule.before {
                self.atom(gap);
            } else {
                if i > 0 {
                    self.text.push_str(r"\]");
                }
                self.paragraph();
                self.text.push_str(r"\[");
            }
            self.write_rule(&rule, 0)?;
        }
        self.text.push_str(r"\]");
        self.paragraph();
        Ok(true)
    }
    pub(super) fn formula(&mut self, l: &str, body: &str, r: &str) -> Result<()> {
        if self.layout.ams.is_some()
            && matches!(
                l,
                r"\[" | "$$" | r"\begin{displaymath}" | r"\begin{equation*}" | r"\begin{equation}"
            )
        {
            if let Some((ink, inner)) = display_color(&self.text[..self.preamble_end], body) {
                return self.color_block(ink, |doc| doc.formula_environment(l, &inner, r));
            }
        }
        self.formula_environment(l, body, r)
    }

    fn formula_environment(&mut self, l: &str, body: &str, r: &str) -> Result<()> {
        let (l, r) = match l {
            r"\begin{math}" => ("$", "$"),
            r"\begin{displaymath}" => (r"\[", r"\]"),
            _ => (l, r),
        };
        if body.trim() == "'" {
            self.text.push_str(l);
            self.text.push_str(r"\prime ");
            self.text.push_str(r);
            return Ok(());
        }
        if !matches!(l, "$" | r"\(") && body.contains(r"\tag") {
            if let Some(rows) = alignment::tagged_rows(body) {
                if self.alignment("align*", rows)? {
                    return Ok(());
                }
            }
        }
        let multi = l.contains("eqnarray")
            || l.contains("align")
            || l.contains("gather")
            || l.contains("multline");
        let body = if l.contains("alignat") {
            if let Some((_, rest)) = arg(body).filter(|(n, _)| n.parse::<usize>().is_ok()) {
                rest
            } else {
                self.notes
                    .insert("alignat の列数がないため区切りから推定".into());
                body
            }
        } else {
            body
        };
        if multi
            && (!l.contains('*')
                || self.layout.js.is_some()
                || !self.slides && body.matches(r"\label{").count() > 1
                || self.slides
                    && (l.contains("align")
                        || l.contains("gather")
                        || numbering::tag(body).is_some()))
            && !l.contains("multline")
            && self.alignment(l, body)?
        {
            return Ok(());
        }
        let unnumbered = l.contains("equation*")
            || multi && l.contains('*')
            || l.contains("equation") && numbering::suppressed(body);
        let tag = numbering::tag(body);
        let explicit =
            tag.is_some() && (unnumbered || matches!(l, r"\[" | "$$" | r"\begin{displaymath}"));
        let (left, right) = if explicit {
            (r"\begin{equation}", r"\end{equation}")
        } else if unnumbered {
            (r"\[", r"\]")
        } else if multi {
            (r"\begin{equation}", r"\end{equation}")
        } else {
            (l, r)
        };
        if left == r"\begin{equation}" {
            if let Some((value, parens)) = tag {
                self.numbering.record(self.text.len(), value, parens);
            } else if let Some((0, tag)) = self.macros.get("theequation") {
                self.numbering.record(self.text.len(), tag.trim(), true);
            }
        }
        self.text.push_str(left);
        let mut body = if body.contains('%') {
            strip_comments(body)
        } else {
            body.to_owned()
        };
        if left == r"\begin{equation}" {
            if let Some((before, label)) = body.split_once(r"\label") {
                if let Some((key, tail)) = group(label) {
                    let tail = self.crossrefs.after_aliases(key, tail);
                    body = format!("\\label{{{key}}}{before}{tail}");
                }
            }
        }
        if body.contains('\n')
            && !body.contains('%')
            && !body.contains("\r\n")
            && (body.contains("\n\n") || body.contains(r"\begin{"))
        {
            body = body.replace('\n', " ");
        }
        let start = self.text.len();
        // A single enclosing group sets the colour or size for the entire
        // display. Its braces must not hide the alignment's own rows.
        let contents = if !matches!(left, "$" | r"\(") && body.contains(r"\\") {
            alignment::display_group(&body)
        } else {
            &body
        };
        let wide = match left {
            r"\[" | "$$" | r"\begin{equation}" => alignment::wide_aligned(contents),
            _ => None,
        };
        if let Some(rows) = wide {
            // Keep the outer tabs and row breaks visible to the TeX
            // importer. Only the cell contents need normalization.
            self.text.push_str(r"\begin{aligned}");
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    self.text.push_str(r"\\");
                }
                for (j, cell) in row.iter().enumerate() {
                    if j > 0 {
                        self.text.push('&');
                    }
                    self.math_text(cell, 1)?;
                }
            }
            self.text.push_str(r"\end{aligned}");
        } else if !self.display_rows(l, contents)? {
            if multi {
                self.notes.insert("複数行の式番号を確認".into());
            }
            self.math_text(contents, 0)?;
        }
        // Removing a wrapper on its own line (e.g. \left. or \tag)
        // can introduce a blank line after the first whitespace pass.
        // The draft reader would split a display into unrelated paragraphs.
        let expanded = &self.text[start..];
        if expanded.lines().skip(1).any(|line| line.trim().is_empty()) {
            let joined = expanded.replace(['\n', '\r'], " ");
            self.text.truncate(start);
            self.text.push_str(&joined);
        }
        self.text.push_str(right);
        Ok(())
    }

    // The equation header owns a multline label. A gather has separate
    // labels per row, so numbered gathers still use the alignment reader.
    fn display_rows(&mut self, kind: &str, body: &str) -> Result<bool> {
        let multline = kind.contains("multline");
        let plain = kind.contains('*');
        if !(multline || kind.contains("gather") && plain)
            || body.contains(r"\tag")
            || body.contains(r"\notag")
            || body.contains(r"\nonumber")
            || !plain
                && (self.layout.ams.is_none()
                    && self.layout.js.is_none()
                    && !self.layout.document_equations
                    || self.macros.contains_key("theequation"))
        {
            return Ok(false);
        }
        let (prefix, body) = if !plain && body.starts_with(r"\label") {
            let Some((_, tail)) = body.strip_prefix(r"\label").and_then(group) else {
                return Ok(false);
            };
            (&body[..body.len() - tail.len()], tail)
        } else {
            ("", body)
        };
        let Some(rows) = alignment::unaligned_rows(body) else {
            return Ok(false);
        };
        if body.contains(r"\label") {
            return Ok(false);
        }
        self.text.push_str(prefix);
        self.atom(if multline { "multline(" } else { "gather(" });
        for (i, line) in rows.iter().enumerate() {
            if i > 0 {
                self.atom(",\n  ");
            }
            self.formula_body(line, 0, MathContext::Argument)?;
        }
        // An equation label already moves the final $$ to its own line.
        self.atom(if plain { ")\n" } else { ")" });
        Ok(true)
    }

    // Use quoted text atoms as temporary separators for older readers that
    // don't yet accept AMS alignments or matrices. finish() replaces only
    // our own tokens, after the engine has translated individual math atoms.
    pub(super) fn atom(&mut self, code: &str) {
        let token = self.mark(code);
        self.text.push_str(&format!("\\text{{{token}}}"));
    }
    // A styled reference follows the local script size. An equation tag
    // uses the document's tag font and size, even inside an arrow label.
    fn sans_reference(&mut self, key: &str) {
        let link = self.math_reference(key, false);
        self.text
            .push_str(&format!(r"\mathsf{{(\text{{{link}}})}}"));
    }
    pub(super) fn math_text(&mut self, s: &str, depth: usize) -> Result<()> {
        self.formula_body(s, depth, MathContext::Sequence)
    }
    pub(super) fn math_cell(&mut self, s: &str, depth: usize) -> Result<()> {
        self.formula_body(s, depth, MathContext::ArrayCell)
    }
    fn evaluation_bar(&mut self, body: &str, depth: usize) -> Result<()> {
        self.atom("lr(");
        self.math_text(body.trim(), depth + 1)?;
        self.atom(" |)");
        Ok(())
    }
    // A name defined as a single operator still takes an Op–Ord gap.
    // Keep the editable macro call and inspect only its active binding.
    fn operator_suffix(&self, cmd: &str) -> Option<&str> {
        if let Some((suffix, _)) = self.operators.get(cmd) {
            return Some(suffix);
        }
        let (0, body) = self.macros.get(cmd)? else {
            return None;
        };
        let ("operatorname", tail) = command(body.trim())? else {
            return None;
        };
        let tail = tail.trim_start();
        let (_, rest) = group(tail.strip_prefix('*').unwrap_or(tail))?;
        rest.is_empty().then_some("")
    }
    fn formula_body(&mut self, s: &str, depth: usize, context: MathContext) -> Result<()> {
        let argument = matches!(context, MathContext::Argument | MathContext::MatrixCell);
        ensure!(depth < 48, "数式の入れ子が深すぎます");
        let norms = norms_across_styles(s);
        let mut s = norms.as_deref().unwrap_or(s);
        let wrap = depth == 0
            && self.layout.ams.is_none()
            && self.layout.js.is_none()
            && !self.slides
            && s.len() > 110
            && s.contains(r"\qquad")
            && !s.contains('&')
            && (self.text.ends_with(r"\begin{equation}") || self.text.ends_with(r"\["));
        if s.trim_start().starts_with(['^', '_']) {
            self.atom(r#" "" "#);
        }
        let loose = loose_fences(s);
        let sized = s.contains(r"\big") || s.contains(r"\Big");
        let mut operands = BTreeSet::new();
        let nested_norm = self.layout.js.is_some() && s.contains(r"\|\|");
        // The enclosing display owns the number, even when a label was
        // moved to its front or a tag follows the box. Keep aligned as a
        // single box with short skips and no internal page break. A tag
        // inside a row is handled separately by nested_alignment.
        let display = depth == 0
            && (self.text.ends_with(r"\[")
                || self.text.ends_with("$$")
                || self.text.ends_with(r"\begin{equation}"));
        let split = display && s.contains("split") && alignment::split_equation(s);
        let inner_display = display
            && (self.layout.ams.is_some()
                || self.layout.js.is_some()
                || self.layout.document_equations)
            && s.contains(r"\begin{aligned}");
        let mut grid = Vec::<(&str, usize)>::new();
        let mut parens = 0usize;
        let mut square_ends = Vec::new();
        let mut fences = vec![];
        let mut braces = 0usize;
        while !s.is_empty() {
            ensure!(self.text.len() < 8 * 1024 * 1024, "Math expansion limit");
            if let Some(rest) = s.strip_prefix('‖') {
                self.atom(" bar.v.double ");
                s = rest;
                continue;
            }
            if let Some(code) = loose.get(&s.len()) {
                self.atom(code);
                s = command(s).map_or(&s[1..], |p| p.1);
                continue;
            }
            // A bracket spanning alignment points must not capture the
            // column separator or line break inside a math group.
            if s.starts_with('[') && depth == 0 {
                if let Some((part, rest)) = option(s) {
                    let crosses_group = ams::crosses_group(part);
                    if crosses_group {
                        self.notes
                            .insert("グループをまたぐ角括弧は文字のまま配置。対応を確認".into());
                    }
                    if crosses_group || ams::spans_alignment(part) {
                        square_ends.push(rest.len() + 1);
                        self.atom(" bracket.l ");
                        s = &s[1..];
                        continue;
                    }
                }
            }
            if square_ends.last() == Some(&s.len()) {
                square_ends.pop();
                self.atom(" bracket.r ");
                s = &s[1..];
                continue;
            }
            let nested = !fences.is_empty() || braces > 0 || parens > 0;
            let grid_kind = grid.last().map(|&(name, _)| name);
            if let Some(rest) = s.strip_prefix("::=") {
                // A grammar production uses three ordinary TeX
                // relations. Do not replace the last two by \coloneqq.
                self.text.push_str(":: =");
                s = rest;
                continue;
            }
            if context == MathContext::Rule {
                if let Some(t) = s.strip_prefix(":=") {
                    // In mathpartir's judgments these are two adjacent
                    // relations. The single := atom means \coloneqq.
                    self.text.push_str(": =");
                    s = t;
                    continue;
                }
                if !nested && grid.is_empty() && s.starts_with(',') {
                    self.atom(", ");
                    s = &s[1..];
                    continue;
                }
                if !nested && grid.is_empty() && s.starts_with(';') {
                    self.atom(" semicolon ");
                    s = &s[1..];
                    continue;
                }
                if s.starts_with(r"\{") {
                    parens += 1;
                } else if s.starts_with(r"\}") {
                    parens = parens.saturating_sub(1);
                }
            }
            if let Some(rest) = s.strip_prefix("_(") {
                // Parenthesized indices without the TeX argument braces
                // are ambiguous. Retain the parentheses as printed symbols.
                if let Some((index, tail)) = rest.split_once(')').filter(|(k, _)| {
                    !k.is_empty() && k.len() <= 64 && !k.contains(['(', ')', '{', '}', '&', '\\'])
                }) {
                    self.text.push_str("_{(");
                    self.math_text(index, depth + 1)?;
                    self.text.push_str(")}");
                    self.notes.insert(
                        "波括弧のない下付きの丸括弧を添字としてまとめたため原本と照合".into(),
                    );
                    s = tail;
                    continue;
                }
            }
            if let Some(rest) = s.strip_prefix('~') {
                self.text.push_str(r"\, ");
                s = rest;
                continue;
            }
            if s.starts_with('(') {
                parens += 1;
            }
            if s.starts_with(')') {
                parens = parens.saturating_sub(1);
            }
            // Only parentheses inside this cell hide punctuation from
            // the row parser. An outer pair around the whole matrix or
            // separate big(paren.l) and big(paren.r) atoms do not.
            if s.starts_with(';')
                && match grid_kind {
                    Some(kind) => kind != "cases",
                    None => matches!(context, MathContext::ArrayCell | MathContext::MatrixCell),
                }
            {
                self.atom(if parens > 0 { "; " } else { " semicolon " });
                s = &s[1..];
                continue;
            }
            if matches!(grid_kind, Some("gathered" | "aligned" | "split"))
                || grid.is_empty() && context == MathContext::ArrayCell
            {
                // Commas delimit neither rows nor cells in aligned and
                // gathered. Hide the punctuation from the enclosing
                // argument parser (e.g. \boxed) until the grid is restored.
                if argument && braces == 0 && !grid.is_empty() && s.starts_with(',') {
                    self.atom(", ");
                    s = s[1..].trim_start();
                    continue;
                }
            } else if (!grid.is_empty() || argument && !nested) && s.starts_with(',') {
                // This comma belongs to the formula, not to the argument
                // list. A text comma would also lose TeX's punctuation glue.
                self.atom(" comma ");
                s = &s[1..];
                continue;
            }
            if let Some(t) = s
                .strip_prefix("{}")
                .filter(|_| !self.text.ends_with(['^', '_']))
            {
                if t.starts_with(['^', '_']) {
                    self.atom(r#" "" "#);
                } else if t.trim_start().starts_with('&') && self.text.trim_end().ends_with('=') {
                    // In ={}& the empty Ord atom supplies the right-hand
                    // thickmuskip before TeX boxes the alignment cell.
                    self.text.push_str(r"\;");
                } else if ends_word(&self.text) {
                    self.text.push(' ');
                } else if self.text.ends_with(r"\text{") {
                    self.text.push_str("{}");
                }
                s = t;
                continue;
            }
            if self.layout.js.is_some()
                && s.starts_with(
                    |c: char| matches!(c,'\u{3041}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'),
                )
            {
                let rest = s.trim_start_matches(jsclasses::japanese);
                self.math_label(&s[..s.len() - rest.len()], depth + 1)?;
                s = rest;
                continue;
            }
            if s.starts_with(['．', '。', '、']) {
                let c = s.chars().next().unwrap();
                self.atom(&format!(r#" "{c}" "#));
                s = &s[c.len_utf8()..];
                continue;
            }
            if let Some(rest) = s.strip_prefix("'") {
                let primes = 1 + rest.bytes().take_while(|b| *b == b'\'').count();
                if primes >= 2 {
                    self.text.push_str("^{");
                    for _ in 0..primes {
                        self.text.push_str(r"\prime ");
                    }
                    self.text.push('}');
                    s = &s[primes..];
                    continue;
                }
            }
            if let Some(([num, den], style, rest)) = ams::square_binomial(s) {
                // Use the same native brack atom as {n\brack k}. Preserve
                // math commas in either argument and group the whole atom
                // before any following subscript or superscript.
                if let Some(open) = style {
                    self.atom(&format!(" {open}"));
                }
                self.text.push('{');
                self.formula_body(num, depth + 1, MathContext::Argument)?;
                self.text.push_str(r"\brack ");
                self.formula_body(den, depth + 1, MathContext::Argument)?;
                self.text.push('}');
                if style.is_some() {
                    self.atom(")");
                }
                s = rest;
                continue;
            }
            if s.starts_with('{') {
                braces += 1;
            }
            if s.starts_with('}') {
                braces = braces.saturating_sub(1);
            }
            if let Some((power, tail)) = s.strip_prefix("'^").and_then(arg) {
                self.text.push_str(r"^{\prime ");
                self.math_text(power, depth + 1)?;
                self.text.push('}');
                s = tail;
                continue;
            }
            if s.starts_with('&') {
                self.atom(match grid_kind {
                    None if nested => " quad ",
                    Some("cases" | "aligned" | "split") | None => " & ",
                    Some(_) => ", ",
                });
                s = &s[1..];
                continue;
            }
            let Some((cmd, t)) = command(s) else {
                // A removed wrapper can leave a control word immediately
                // before a letter, e.g. \mathord{\llcorner}A. Separate
                // tokens at both ends of expansions without splitting runs.
                let letters = s.bytes().take_while(u8::is_ascii_alphabetic).count();
                if letters != 0 && ends_word(&self.text) {
                    self.text.push(' ');
                }
                let len = letters.max(s.chars().next().unwrap().len_utf8());
                self.text.push_str(&s[..len]);
                s = &s[len..];
                continue;
            };
            let raw = &s[..s.len() - t.len()];
            s = t;
            if cmd == "inferrule" {
                if let Some((rule, tail)) = inference(t, None) {
                    if self.text.ends_with(char::is_alphanumeric) || ends_word(&self.text) {
                        self.text.push(' ');
                    }
                    self.write_rule(&rule, depth)?;
                    s = tail;
                    continue;
                }
            }
            if matches!(cmd, "lvert" | "rvert")
                && self.text[..self.preamble_end].contains(&format!(r"\let\{cmd}=|"))
            {
                self.text.push('|');
                continue;
            }
            if self.layout.js.is_some() && nested_norm && cmd == "|" {
                self.atom(" bar.v.double ");
                continue;
            }
            // A style declaration affects the rest of its group or cell,
            // including the size of operators and placement of limits.
            if let Some(name) = math_style(cmd) {
                let (part, rest) = styled_part(t);
                if !part.trim().is_empty() {
                    self.atom(&format!(" {name}("));
                    self.formula_body(part, depth + 1, MathContext::Argument)?;
                    self.atom(") ");
                }
                s = rest;
                continue;
            }
            if matches!(
                cmd,
                "mathbb"
                    | "mathcal"
                    | "mathsf"
                    | "mathrm"
                    | "mathbf"
                    | "mathfrak"
                    | "mathtt"
                    | "mathscr"
                    | "mathit"
                    | "mathnormal"
            ) && self.text.ends_with(['^', '_'])
            {
                if let Some((body, rest)) = arg(t) {
                    self.text.push('{');
                    self.text.push_str(raw);
                    self.text.push('{');
                    self.text.push_str(body);
                    self.text.push_str("}}");
                    s = rest;
                    continue;
                }
            }
            if self.evaluations.contains(cmd) {
                if let Some((v, tail)) = group(skip_option(t)) {
                    if option(t).is_none_or(|(size, _)| size.trim() == r"\right") {
                        self.evaluation_bar(v, depth)?;
                    } else {
                        self.math_text(v, depth + 1)?;
                        self.atom("|");
                    }
                    s = tail;
                    continue;
                }
            }
            if cmd == "stackon" && self.layout.js.is_some() {
                if let Some((base, note, tail)) = group(skip_option(t))
                    .and_then(|(base, next)| group(next).map(|(note, tail)| (base, note, tail)))
                {
                    self.stack_on(base, note, option(t).map(|p| p.0), depth + 1)?;
                    s = tail;
                    continue;
                }
            }
            // An explicitly sized delimiter is an independent atom. Its
            // partner may be on a different line of a multline or matrix.
            if sized {
                let declared = self.operator_suffix(cmd);
                if let Some(at) = sized_operand(cmd, t, declared) {
                    operands.insert(at);
                }
            }
            if let Some((symbol, rest)) = fixed_fence(self, cmd, t, operands.remove(&t.len())) {
                // An adjacent \! cancels the implicit thin space.
                // Avoid emitting a redundant "negthin thin" in Yumark.
                if self.text.ends_with(r"\!") && symbol.starts_with(r"\,") {
                    self.text.truncate(self.text.len() - 2);
                    self.text.push_str(&symbol[2..]);
                } else {
                    self.text.push_str(&symbol);
                }
                s = rest;
                continue;
            }
            if cmd == "langle" && t.trim_start().starts_with(r"\rangle") {
                if let Some(("rangle", tail)) = command(t.trim_start()) {
                    self.atom(" angle.l angle.r ");
                    s = tail;
                    continue;
                }
            }
            if let Some(alias) = self.aliases.get(cmd) {
                self.text.push('\\');
                self.text.push_str(alias);
                self.text.push(' ');
                continue;
            }
            if let Some((suffix, value)) = self.operators.get(cmd) {
                if let Some(after) = t.trim_start().strip_prefix(suffix.as_str()) {
                    let value = value.clone();
                    self.atom(&value);
                    s = after;
                    continue;
                }
            }
            if let Some((link, tail)) = self.caption_link(cmd, t) {
                self.text.push_str(&format!("\\text{{{link}}}"));
                s = tail;
                continue;
            }
            if let Some((chosen, rest)) = self.selected_argument(cmd, t) {
                self.text.push('{');
                self.formula_body(chosen, depth + 1, MathContext::Argument)?;
                self.text.push('}');
                s = rest;
                continue;
            }
            if let Some(after) = self.external_list(cmd, t, true) {
                s = after;
                continue;
            }
            if let Some((n, body)) = self.macros.get(cmd) {
                let short = body.split_whitespace().collect::<String>();
                if *n == 0 {
                    // A direct glyph selection does not need a definition
                    // such as "my epsilon = '$epsilon$" in the manuscript.
                    if matches!(
                        cmd,
                        "epsilon" | "theta" | "phi" | "pi" | "rho" | "sigma" | "kappa"
                    ) && short.strip_prefix(r"\var") == Some(cmd)
                        && !self.macros.contains_key(&short[1..])
                    {
                        self.text.push_str(&short);
                        self.text.push(' ');
                        continue;
                    }
                    if let Some(symbol) = accessible_relation(cmd, &short) {
                        self.text.push_str(symbol);
                        continue;
                    }
                    if cmd == "qed" && short.ends_with(r"\hbox{\qedsymbol}") {
                        self.text.push_str(r"\square ");
                        continue;
                    }
                }
                // Keep native unary macro definitions. Inline the other
                // undelimited math macros after scanning each argument once.
                // The scanner never substitutes into an argument a second time.
                let script = short.strip_prefix("{}").unwrap_or(&short);
                if *n == 0
                    && script.starts_with(['_', '^'])
                    && group(&script[1..]).is_some_and(|(v, t)| t.is_empty() && !v.is_empty())
                    && !short.contains(&format!("\\{cmd}"))
                {
                    if script.len() != short.len() {
                        self.atom(r#" "" "#);
                    }
                    self.text.push_str(&script[..1]);
                    self.text.push('{');
                    self.math_text(&script[2..script.len() - 1], depth + 1)?;
                    self.text.push('}');
                    continue;
                }
                if *n == 1 {
                    if let Some((font, "{#1}")) = command(&short).filter(|(key, _)| {
                        matches!(
                            *key,
                            "mathcal"
                                | "mathbb"
                                | "mathscr"
                                | "mathsf"
                                | "mathit"
                                | "mathtt"
                                | "mathbf"
                                | "mathfrak"
                                | "mathrm"
                        )
                    }) {
                        if let Some((letters, after)) = arg(t).filter(|(v, _)| {
                            !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric())
                        }) {
                            self.text.push_str(&format!(r"\{font}{{{letters}}}"));
                            s = after;
                            continue;
                        }
                    }
                }
                let local = *n == 0 && short.contains(r"\mathrm{") && short.contains(',')
                    || self.inline_definitions.contains(cmd)
                    || *n == 0
                        && (short.contains(r"\overleftarrow")
                            || short.contains(r"\overrightarrow"))
                    || *n == 0
                        && [
                            r"\mathbin",
                            r"\mathord",
                            r"\mathrel",
                            r"\mathop",
                            r"\mathopen",
                            r"\mathclose",
                        ]
                        .iter()
                        .any(|k| short.starts_with(k));
                if *n <= 9
                    && (*n >= 2 && short != r"\langle#1,#2\rangle"
                        || local
                        || cmd.bytes().all(|c| c.is_ascii_digit()))
                    && short.len() <= 4096
                    // A definition like \def\w#1{\widehat{#1}} is not
                    // recursive. Test the whole control word before
                    // stripping the whitespace between TeX tokens.
                    && !environments::replacement_commands(body).any(|name| name == cmd)
                    && !body.contains('$')
                    && ![r"\def", r"\newcommand", r"\if", r"\begin{document}"]
                        .iter()
                        .any(|v| body.contains(v))
                {
                    let mut args = Vec::new();
                    let mut after = t;
                    for _ in 0..*n {
                        let Some((value, next)) = arg(after) else {
                            break;
                        };
                        args.push(value);
                        after = next;
                    }
                    if let Some(expanded) = (args.len() == *n)
                        .then(|| environments::substitute(body, &args))
                        .flatten()
                    {
                        if !self.inline_definitions.contains(cmd) || *n > 0 {
                            self.notes.insert(format!("数式命令を展開: \\{cmd}"));
                        }
                        let label = self.enter_annotation(cmd, &expanded);
                        // Macros can introduce punctuation without the
                        // original grid being visible in the expansion.
                        let ctx = match grid_kind {
                            Some("cases") => MathContext::Argument,
                            Some("gathered" | "aligned" | "split") => MathContext::ArrayCell,
                            Some(_) => MathContext::MatrixCell,
                            None if argument && nested => MathContext::Sequence,
                            None => context,
                        };
                        self.formula_body(&expanded, depth + 1, ctx)?;
                        self.stack_macro = label;
                        if expanded.trim_end().ends_with(char::is_alphabetic)
                            && after.starts_with(|c: char| c.is_ascii_alphabetic())
                        {
                            self.text.push(' ');
                        }
                        s = after;
                        continue;
                    }
                }
                // A delimited empty argument is still an argument. Passing it
                // as an empty atom preserves the unary macro call and stops
                // the TeX reader from taking the next token as its operand.
                if *n == 1 {
                    if let Some((_, after)) = group(t).filter(|(v, _)| v.trim().is_empty()) {
                        self.text.push_str(raw);
                        self.text.push('{');
                        self.atom(r#" "" "#);
                        self.text.push('}');
                        s = after;
                        continue;
                    }
                }
                if *n == 0 {
                    if let Some(label) = short
                        .strip_prefix(r"\mathop{\mathrm{")
                        .and_then(|v| v.strip_suffix(r"}}\nolimits"))
                        .filter(|v| v.bytes().all(|b| b.is_ascii_alphabetic()))
                    {
                        self.text.push_str(&format!("\\operatorname{{{label}}}"));
                        continue;
                    }
                }
                if *n == 1
                    && matches!(
                        short.as_str(),
                        r"\mathbf{#1}" | r"\boldsymbol{#1}" | r"\bm{#1}"
                    )
                {
                    if let Some((value, tail)) = arg(t) {
                        if let Some(code) = self.bold_atom(value, short != r"\mathbf{#1}") {
                            self.atom(&code);
                            s = tail;
                            continue;
                        }
                    }
                }
                if *n == 1 && short == r"\mathinner{#1}" && arg(t).is_some() {
                    let (v, tail) = arg(t).unwrap();
                    self.math_text(v, depth + 1)?;
                    s = tail;
                    continue;
                }
                if *n == 0
                    && matches!(
                        short.as_str(),
                        r"\widehat"
                            | r"\widetilde"
                            | r"\hat"
                            | r"\tilde"
                            | r"\bar"
                            | r"\check"
                            | r"\grave"
                            | r"\acute"
                            | r"\dot"
                            | r"\ddot"
                            | r"\dddot"
                            | r"\ddddot"
                            | r"\breve"
                            | r"\mathring"
                    )
                {
                    if let Some((v, tail)) = arg(t) {
                        self.text.push_str(&short);
                        self.text.push('{');
                        self.math_text(v, depth + 1)?;
                        self.text.push('}');
                        s = tail;
                        continue;
                    }
                }
                if *n == 0
                    && short.contains(r"\operatorname{")
                    && short.contains(',')
                    && !short.contains(&format!("\\{cmd}"))
                {
                    self.math_text(&body.clone(), depth + 1)?;
                    continue;
                }
                if *n == 1
                    && (short == r"\textbf{#1}"
                        || short.starts_with(r"\textcolor{") && short.ends_with("{#1}")
                        || short.starts_with(r"\textbf{\textcolor{") && short.ends_with("{#1}}"))
                {
                    if let Some((val, tail)) = group(t) {
                        let val = val
                            .strip_prefix('$')
                            .and_then(|a| a.strip_suffix('$'))
                            .unwrap_or(val);
                        self.math_text(val, depth + 1)?;
                        self.notes.insert("式内の書体・色を確認".into());
                        s = tail;
                        continue;
                    }
                }
                if *n == 2 && matches!(short.as_str(), r"\langle#1,#2\rangle" | "(#1,#2)") {
                    if let Some(((a, _), (b, after))) = arg(t).and_then(|p| Some((p, arg(p.1)?))) {
                        let parens = short.starts_with('(');
                        self.text.push_str(if parens { "(" } else { r"\langle " });
                        self.math_text(a, depth + 1)?;
                        self.text.push(',');
                        self.math_text(b, depth + 1)?;
                        self.text.push_str(if parens { ")" } else { r"\rangle " });
                        s = after;
                        continue;
                    }
                }
                if *n == 1
                    && (short.contains(r"\colorbox")
                        && (short.contains(r"$\bm{#1}$") || short.contains(r"$\displaystyle#1$"))
                        || short == r"\mathring{#1}")
                {
                    if let Some((a, after)) = arg(t) {
                        let ring = short == r"\mathring{#1}";
                        let preserve = !ring && !self.flatten_highlights && highlightable(a);
                        if ring {
                            self.text.push_str(r"\overset{\circ}{");
                        } else if preserve {
                            self.highlight_used = true;
                            self.text.push_str(raw);
                            self.text.push('{');
                        } else {
                            self.notes.insert(format!("式の強調色を省略: \\{cmd}"));
                        }
                        self.text.push(' ');
                        self.math_text(a, depth + 1)?;
                        self.text.push(' ');
                        if ring || preserve {
                            self.text.push('}');
                        }
                        s = after;
                        continue;
                    }
                }
                if *n == 1 && short.contains(r"\hyperref[#1]") && group(t).is_some() {
                    let (key, tail) = group(t).unwrap();
                    if short == SANS_REFERENCE {
                        self.sans_reference(key);
                    } else {
                        let parens = short.contains(r"(\ref") || short.contains(r"\eqref");
                        let link = self.math_reference(key, parens);
                        self.text.push_str(&format!("\\text{{{link}}}"));
                    }
                    s = tail;
                    continue;
                }
                if *n == 1
                    && short.contains("#1^")
                    && short.matches('#').count() == 1
                    && group(t).is_some()
                    && short.starts_with(r"\frac")
                {
                    let (a, tail) = group(t).unwrap();
                    self.text.push_str(&body.replace("#1", &format!(" {a} ")));
                    s = tail;
                    continue;
                }
                if *n == 0 && short == r"\overset{\rmiid}{\sim}" {
                    self.text.push_str(r"\overset{\mathrm{iid}}{\sim}");
                    continue;
                }
                if *n == 0 && short == r"d_{\rmorb}" {
                    self.text.push_str(r"d_{\mathrm{orb}}");
                    continue;
                }
                if *n == 1 && short.starts_with(r"\quad\text{") && short.ends_with("#1}") {
                    if let Some((val, after)) = group(t) {
                        self.text.push_str(r"\quad ");
                        self.math_label(val, depth + 1)?;
                        s = after;
                        continue;
                    }
                }
                self.text.push_str(raw);
                continue;
            }
            if cmd == "not" {
                if let Some((relation, tail)) = negated_relation(t) {
                    self.text.push_str(relation);
                    s = tail;
                    continue;
                }
            }
            match cmd {
                "mathbf"
                    if group(t).is_some_and(|(v, _)| {
                        v.strip_prefix('\\').is_some_and(|n| {
                            n.starts_with(|c: char| c.is_ascii_lowercase())
                                && fuzukue_v3::math::bold_greek(n).is_some()
                        })
                    }) =>
                {
                    let (v, tail) = group(t).unwrap();
                    self.math_text(v, depth + 1)?;
                    self.text.push(' ');
                    s = tail;
                }
                "bm" | "mathbf" | "boldsymbol"
                    if arg(t).is_some_and(|p| {
                        (cmd == "bm" || p.0.contains('\\'))
                            && self.bold_atom(p.0, cmd != "mathbf").is_some()
                    }) =>
                {
                    let (v, tail) = arg(t).unwrap();
                    self.atom(&self.bold_atom(v, cmd != "mathbf").unwrap());
                    s = tail;
                }
                "mathbf" if group(t).is_some_and(|(v, _)| matches!(v, "+" | "-" | "=")) => {
                    let (v, tail) = group(t).unwrap();
                    self.text.push_str(v);
                    s = tail;
                    self.notes.insert("一部の演算子は標準の太さで表示".into());
                }
                "alt" | "agt" if self.text[..self.preamble_end].contains("{revtex") => {
                    self.atom(if cmd == "alt" {
                        " lt.tilde "
                    } else {
                        " gt.tilde "
                    })
                }
                "displaybreak" => {
                    s = skip_option(t);
                    self.notes
                        .insert("displaybreak の改ページ優先度を確認".into());
                }
                "allowbreak" => self.text.push(' '),
                "hbox" | "mbox" if group(t).is_some() => {
                    let (words, after) = group(t).unwrap();
                    self.math_label(words, depth + 1)?;
                    s = after;
                }
                "coloneq" => self.text.push_str(r"\coloneqq "),
                // Let the formula reader see the enclosing left/right
                // pair. An ordinary mid would add two relation spaces.
                "middle" => {
                    let mark = t.trim_start();
                    if let Some(tail) = mark.strip_prefix('|').or_else(|| {
                        command(mark).and_then(|(name, tail)| (name == "vert").then_some(tail))
                    }) {
                        // A one-sided pair has already been split into
                        // separate symbols, e.g. at an aligned row break.
                        // Keep a math bar without relation glue. Emitting
                        // \middle outside a pair loses the entire display.
                        if fences.last() == Some(&true) {
                            self.atom(" | ");
                            self.notes.insert(
                                "片側の括弧を省いた式の中央の縦線は伸縮せずに配置。高さを確認"
                                    .into(),
                            );
                        } else {
                            self.text.push_str(r"\middle| ");
                        }
                        s = tail;
                    } else if let Some(("mid", tail)) = command(mark) {
                        // Keep the previous recovery for \middle\mid,
                        // where the second command is not a delimiter.
                        self.text.push_str(r"\mid ");
                        s = tail;
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "vert" => self.atom(r#" "|" "#),
                "lbrace" | "rbrace" => self.atom(if cmd == "lbrace" {
                    " brace.l "
                } else {
                    " brace.r "
                }),
                ";" | ":" | "!" | ">" => self.text.push_str(raw),
                "openone" => {
                    self.atom(" bold(1) ");
                    self.notes.insert("二重線の 1 を太字で表記".into());
                }
                "bf" if t
                    .trim_start()
                    .split_once('}')
                    .is_some_and(|(v, _)| v.len() == 1) =>
                {
                    let (v, tail) = t.trim_start().split_once('}').unwrap();
                    if let Some(code) = self.bold_atom(v, false) {
                        self.atom(&code)
                    } else if matches!(v, "[" | "]") {
                        self.atom(&format!(" \"{v}\" "))
                    } else {
                        self.text.push_str(v)
                    }
                    s = &t[t.len() - tail.len() - 1..];
                }
                "left"
                    if t.starts_with('[')
                        && option(t).is_some_and(|(part, tail)| {
                            !part.trim_end().ends_with(r"\right")
                                && tail.split_once(r"\right]").is_some_and(|(extra, _)| {
                                    !extra.contains(r"\left") && !extra.contains('[')
                                })
                        }) =>
                {
                    // A plain ] inside a sized pair is a printed symbol.
                    // Preserve all three marks, including the unmatched one.
                    let (part, tail) = option(t).unwrap();
                    self.text.push_str(r"\left[");
                    self.math_text(part, depth + 1)?;
                    self.atom(" bracket.r ");
                    self.notes.insert(
                        "角括弧の数が一致しないため原稿の括弧を残して配置。対応を確認".into(),
                    );
                    fences.push(false);
                    s = tail;
                }
                "left"
                    if (t.starts_with(['[', '(']) || t.starts_with(r"\{"))
                        && matching_right(t).is_some_and(|(_, right)| right.starts_with('.')) =>
                {
                    let brace = t.starts_with(r"\{");
                    self.atom(if brace {
                        " brace.l "
                    } else if t.starts_with('(') {
                        " paren.l "
                    } else {
                        " bracket.l "
                    });
                    s = &t[if brace { 2 } else { 1 }..];
                    fences.push(true);
                }
                "lg" | "sec" | "hom" | "cot" | "csc" => self.atom(&format!(" op(\"{cmd}\") ")),
                "projlim" | "injlim" => self.atom(if cmd == "projlim" {
                    r#" limits("proj lim") "#
                } else {
                    r#" limits("inj lim") "#
                }),
                "varDelta" | "varGamma" | "varTheta" | "varLambda" | "varXi" | "varPi"
                | "varSigma" | "varUpsilon" | "varPhi" | "varPsi" | "varOmega" => {
                    self.atom(&format!(" {} ", &cmd[3..]));
                    self.notes.insert("大文字ギリシャ文字の傾きを確認".into());
                }
                "kern" | "mkern" if ams::kern(t).is_some() => {
                    let (space, tail) = ams::math_kern(t).unwrap();
                    s = tail;
                    if let Some(space) = space {
                        self.text.push_str(space);
                    } else {
                        self.notes.insert("数式内の字間を確認".into());
                    }
                }
                "shoveleft" | "shoveright" if group(t).is_some() => {
                    self.notes.insert("multline の行揃えを確認".into());
                }
                "framebox" if group(skip_option(skip_option(t))).is_some() => {
                    let (v, tail) = group(skip_option(skip_option(t))).unwrap();
                    self.math_label(v, depth + 1)?;
                    self.notes.insert("framebox の枠と幅を確認".into());
                    s = tail;
                }
                "intertext" | "shortintertext" if group(t).is_some() => {
                    let (v, tail) = group(t).unwrap();
                    self.math_label(v, depth + 1)?;
                    self.atom(" \\ ");
                    s = tail;
                }
                "genfrac" if ams::groups::<6>(t).is_some() => {
                    let (parts, tail) = ams::groups(t).unwrap();
                    self.fraction(parts, depth)?;
                    s = tail;
                }
                "sideset" if ams::side_arguments(t).is_some() => {
                    let (parts, tail) = ams::side_arguments(t).unwrap();
                    self.sides(parts, depth)?;
                    s = tail;
                }
                "Check"
                | "check"
                | "Acute"
                | "acute"
                | "Grave"
                | "grave"
                | "Dot"
                | "dot"
                | "Ddot"
                | "ddot"
                | "dddot"
                | "ddddot"
                | "Breve"
                | "breve"
                | "mathring"
                | "Bar"
                | "Vec"
                | "overleftrightarrow"
                | "underleftrightarrow"
                    if arg(t).is_some() =>
                {
                    let (v, tail) = arg(t).unwrap();
                    self.text.push_str(match cmd {
                        "Check" | "check" => r"\check",
                        "Acute" | "acute" => r"\acute",
                        "Grave" | "grave" => r"\grave",
                        "Dot" | "dot" => r"\dot",
                        "Ddot" | "ddot" => r"\ddot",
                        "dddot" => r"\dddot",
                        "ddddot" => r"\ddddot",
                        "Breve" | "breve" => r"\breve",
                        "mathring" => r"\mathring",
                        "Bar" => r"\bar",
                        "Vec" => r"\vec",
                        "overleftrightarrow" => r"\overset{\leftrightarrow}",
                        _ => r"\underset{\leftrightarrow}",
                    });
                    self.text.push('{');
                    self.math_text(v, depth + 1)?;
                    self.text.push('}');
                    s = tail;
                }
                "alert" if self.slides && group(overlay(t).1).is_some() => {
                    let (value, rest) = group(overlay(t).1).unwrap();
                    self.math_text(value, depth + 1)?;
                    self.notes.insert("数式内の強調色を確認".into());
                    s = rest;
                }
                "cal"
                    if arg(t).is_some_and(|(v, _)| {
                        v.len() == 1 && v.as_bytes()[0].is_ascii_uppercase()
                    }) =>
                {
                    let (v, rest) = arg(t).unwrap();
                    self.text.push_str(&format!("\\mathcal{{{v}}}"));
                    s = rest;
                }
                "not" if command(t.trim_start()).is_some_and(|p| matches!(p.0, "ll" | "gg")) => {
                    let (name, tail) = command(t.trim_start()).unwrap();
                    self.atom(if name == "ll" {
                        " cancel(lt.double) "
                    } else {
                        " cancel(gt.double) "
                    });
                    s = tail;
                }
                "not" if t.trim_start().starts_with(':') => {
                    self.atom(" cancel(:) ");
                    s = &t.trim_start()[1..];
                }
                "sqrt" if option(t).is_some() => {
                    let (index, rest) = option(t).unwrap();
                    if let Some((body, tail)) = arg(rest) {
                        self.atom(" root(");
                        self.math_text(index, depth + 1)?;
                        self.atom(", ");
                        self.math_text(body, depth + 1)?;
                        self.atom(") ");
                        s = tail;
                    } else {
                        self.text.push_str(raw)
                    }
                }
                "pmb" | "boldsymbol"
                    if group(t).is_some_and(|(v, _)| {
                        matches!(
                            v.trim(),
                            r"\sum" | r"\prod" | r"\bigg\vert" | r"\infty" | "+" | "0"
                        )
                    }) =>
                {
                    let (v, tail) = group(t).unwrap();
                    if v.trim() == r"\bigg\vert" {
                        self.atom(r#" "|" "#)
                    } else {
                        self.math_text(v, depth + 1)?;
                    }
                    self.notes.insert("一部の演算子は標準の太さで表示".into());
                    s = tail;
                }
                "widehat" | "widetilde" | "Hat" | "Tilde" | "overrightarrow" | "pmb"
                    if arg(t).is_some() =>
                {
                    let (v, tail) = arg(t).unwrap();
                    self.text.push_str(match cmd {
                        "Hat" => r"\hat",
                        "Tilde" => r"\tilde",
                        "overrightarrow" => r"\vec",
                        "pmb" => r"\boldsymbol",
                        _ => raw,
                    });
                    self.text.push('{');
                    self.math_text(v, depth + 1)?;
                    self.text.push('}');
                    s = tail;
                }
                "leftroot" | "uproot" if group(t).is_some() => {
                    s = group(t).unwrap().1;
                    self.notes.insert("根指数の位置を標準に変更".into());
                }
                "hdotsfor" if !grid.is_empty() && group(skip_option(t)).is_some() => {
                    let (count, tail) = group(skip_option(t)).unwrap();
                    if let Some(n) = count.parse::<usize>().ok().filter(|n| (1..=24).contains(n)) {
                        for i in 0..n {
                            if i > 0 {
                                self.atom(", ");
                            }
                            self.text.push_str(r"\cdots ");
                        }
                        self.notes
                            .insert("行列の列をまたぐ点線を各セルの点列で表現".into());
                        s = tail;
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "idotsint" => self.text.push_str(r"\int\cdots\int "),
                "overleftarrow" if arg(t).is_some() => {
                    let (v, tail) = arg(t).unwrap();
                    self.text.push_str(r"\overset{\leftarrow}{");
                    self.math_text(v, depth + 1)?;
                    self.text.push('}');
                    s = tail;
                }
                "underrightarrow" | "underleftarrow" if group(t).is_some() => {
                    let (v, tail) = group(t).unwrap();
                    self.text.push_str(if cmd == "underrightarrow" {
                        r"\underset{\to}{"
                    } else {
                        r"\underset{\leftarrow}{"
                    });
                    self.math_text(v, depth + 1)?;
                    self.text.push('}');
                    s = tail;
                }
                "smash" if group(skip_option(t)).is_some() => {
                    let (v, tail) = group(skip_option(t)).unwrap();
                    self.math_text(v, depth + 1)?;
                    s = tail;
                    self.notes.insert("smash の高さ調整を省略".into());
                }
                "backslash" => self.text.push_str(r"\setminus "),
                "left" | "right"
                    if t.starts_with(']') && cmd == "left"
                        || t.starts_with('[')
                            && (cmd == "right"
                                || t.split_once(r"\right")
                                    .is_some_and(|p| p.1.starts_with('['))) =>
                {
                    self.atom(if t.starts_with('[') {
                        " bracket.l "
                    } else {
                        " bracket.r "
                    });
                    s = &t[1..];
                }
                "qedhere" => self.text.push_str(r"\square "),
                "cfrac" => {
                    self.text.push_str(r"\dfrac");
                    s = skip_option(t);
                }
                "operatorname" if group(t.trim_start_matches('*')).is_some() => {
                    let (name, tail) = group(t.trim_start_matches('*')).unwrap();
                    if let Some(value) = operator(name, t.starts_with('*')) {
                        self.atom(&value);
                        s = tail;
                    } else if let Some((a, b)) = name
                        .split_once('^')
                        .and_then(|(a, v)| arg(v).map(|b| (a, b)))
                        .filter(|(a, (_, v))| {
                            a.bytes().all(|c| c.is_ascii_alphabetic()) && v.starts_with(r"\text{-}")
                        })
                    {
                        let (power, suffix) = b;
                        let end = suffix.trim_start_matches(r"\text{-}");
                        if end.bytes().all(|c| c.is_ascii_alphabetic()) {
                            self.text.push_str(&format!(r"{{\mathrm{{{a}}}^{{"));
                            self.math_text(power, depth + 1)?;
                            self.text.push_str(&format!("}}\\text{{-{end}}}}}"));
                            s = tail;
                        } else {
                            self.text.push_str(raw);
                        }
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "frac" | "dfrac" | "tfrac" | "binom" | "tbinom" | "dbinom" => {
                    if let Some(((a, _), (b, after))) = arg(t).and_then(|p| Some((p, arg(p.1)?))) {
                        self.text.push_str(raw);
                        for value in [a, b] {
                            self.text.push('{');
                            // A literal [ in a numerator may be closed after the
                            // fraction. Treat both as symbols in their original
                            // positions rather than moving either across a group.
                            let crossing = value.rsplit_once('[').and_then(|(head, rest)| {
                                let (middle, tail) = after.split_once(']')?;
                                if rest.contains(']')
                                    || middle.contains('[')
                                    || head.ends_with(r"\left")
                                    || head.ends_with('\\')
                                    || middle.ends_with(r"\right")
                                {
                                    return None;
                                }
                                Some((head, rest, tail))
                            });
                            if let Some((head, rest, tail)) = crossing {
                                self.math_text(head, depth + 1)?;
                                self.atom(" bracket.l ");
                                self.math_text(rest, depth + 1)?;
                                square_ends.push(tail.len() + 1);
                                self.notes
                                    .insert("分数をまたぐ角括弧の位置を原稿と照合".into());
                            } else {
                                self.math_text(value, depth + 1)?;
                            }
                            self.text.push('}');
                        }
                        s = after;
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "hphantom" | "phantom" if group(t).is_some() => {
                    let (v, after) = group(t).unwrap();
                    self.text.push_str(r"\qquad ");
                    if v.contains(r"\qquad") {
                        self.text.push_str(r"\qquad ");
                    }
                    self.notes.insert("数式の不可視部分を空きに近似".into());
                    s = after;
                }
                "begin" | "end" if group(t).is_some() => {
                    let (env, next) = group(t).unwrap();
                    if env == "array" && cmd == "begin" {
                        if let Some((spec, content)) = group(next) {
                            if let Some((rows, tail)) = environments::parts(content, "array") {
                                if let Some(array) = alignment::Array::read(spec, rows) {
                                    array.write(self, depth)?;
                                    s = tail;
                                    continue;
                                }
                                if rows.contains(r"\begin{array}") {
                                    let divider = spec
                                        .split_once("@{")
                                        .and_then(|(_, v)| v.split_once('}'))
                                        .map_or(r"\quad", |p| p.0);
                                    let mut cells = rows.trim();
                                    while !cells.is_empty() {
                                        if let Some(t) = cells
                                            .strip_prefix(r"\begin{array}")
                                            .and_then(group)
                                            .and_then(|p| environments::parts(p.1, "array"))
                                        {
                                            self.atom(" stack(");
                                            for (i, row) in t.0.split(r"\\").enumerate() {
                                                if i > 0 {
                                                    self.atom("; ");
                                                }
                                                let row =
                                                    if i > 0 { ams::after_break(row) } else { row };
                                                self.math_cell(row.trim(), depth + 1)?;
                                            }
                                            self.atom(") ");
                                            cells = t.1.trim_start();
                                        } else if let Some(t) = cells.strip_prefix('&') {
                                            self.math_text(divider, depth + 1)?;
                                            cells = t.trim_start();
                                        } else {
                                            self.math_text(cells, depth + 1)?;
                                            break;
                                        }
                                    }
                                    s = tail;
                                    continue;
                                }
                            }
                        }
                    }
                    if env == "CD" && cmd == "begin" {
                        if let Some((cd, tail)) = next.split_once(r"\end{CD}") {
                            if let Some(matrix) = ams::cd(cd) {
                                self.math_text(&matrix, depth + 1)?;
                                s = tail;
                                continue;
                            }
                        }
                    }
                    let name = match env {
                        "aligned" | "split" | "align" | "align*"
                            if cmd == "begin"
                                && (nested
                                    || inner_display && env == "aligned"
                                    || display && env == "split"
                                    || context != MathContext::Sequence
                                    || !grid.is_empty()) =>
                        {
                            let own = split && env == "split" && grid.is_empty();
                            Some(alignment::nested_alignment(next, env, own).unwrap_or(""))
                        }
                        "split" if cmd == "end" && grid_kind == Some("split") => Some("split"),
                        "aligned" | "split" | "align" | "align*"
                            if cmd == "end" && grid_kind == Some("aligned") =>
                        {
                            Some("aligned")
                        }
                        "gathered"
                            if cmd == "begin"
                                && next
                                    .split_once(r"\end{gathered}")
                                    .is_some_and(|(body, _)| !body.contains('&'))
                                || cmd == "end" && grid_kind == Some("gathered") =>
                        {
                            Some("gathered")
                        }
                        "multlined" | "aligned" | "alignedat" | "gathered" | "split" | "align"
                        | "align*" => Some(""),
                        "smallmatrix" | "psmallmatrix" | "bsmallmatrix" | "Bsmallmatrix"
                        | "vsmallmatrix" | "Vsmallmatrix" => Some(env),
                        "pmatrix" => Some("mat"),
                        "bmatrix" => Some("bmat"),
                        "Bmatrix" => Some("Bmat"),
                        "vmatrix" => Some("vmat"),
                        "Vmatrix" => Some("Vmat"),
                        "matrix" => Some("matrix"),
                        "cases" => Some("cases"),
                        _ => None,
                    };
                    if let Some(name) = name {
                        if !name.is_empty() {
                            if cmd == "begin" {
                                if name != "cases" && next.contains(r"\hdotsfor") {
                                    if let Some((rows, tail)) =
                                        next.split_once(&format!("\\end{{{env}}}"))
                                    {
                                        if let Some(padded) = pad_matrix(rows) {
                                            self.notes.insert("行列の末尾の空欄を補完".into());
                                            self.math_text(
                                                &format!("\\begin{{{env}}}{padded}\\end{{{env}}}"),
                                                depth + 1,
                                            )?;
                                            s = tail;
                                            continue;
                                        }
                                    }
                                }
                                grid.push((name, std::mem::take(&mut parens)));
                                self.atom(&format!(" {name}("));
                            } else {
                                if let Some((_, outer)) = grid.pop() {
                                    parens = outer;
                                }
                                self.atom(") ");
                            }
                        }
                        s = if cmd == "begin" && env == "alignedat" {
                            arg(skip_option(next))
                                .context("Missing alignedat column count")?
                                .1
                        } else if cmd == "begin"
                            && matches!(env, "aligned" | "gathered" | "multlined")
                        {
                            option(next)
                                .filter(|(pos, _)| matches!(pos.trim(), "t" | "c" | "b"))
                                .map_or(next, |(_, rest)| rest)
                        } else {
                            next
                        };
                    } else if env == "subarray" && cmd == "begin" && group(next).is_some() {
                        let (alignment, rows) = group(next).unwrap();
                        if let Some((rows, rest)) = rows.split_once(r"\end{subarray}") {
                            self.text.push_str(r"\begin{subarray}{");
                            self.text.push_str(alignment.trim());
                            self.text.push('}');
                            self.text.push_str(rows);
                            self.text.push_str(r"\end{subarray}");
                            s = rest;
                        } else {
                            self.text.push_str(raw);
                        }
                    } else if env == "array" && cmd == "begin" && group(next).is_some() {
                        let (_, body) = group(next).unwrap();
                        if let Some((rows, tail)) = super::environments::parts(body, "array") {
                            let rows = rows
                                .replace(r"\hline", " ")
                                .replace(r"\midrule", " ")
                                .replace(r"\toprule", " ")
                                .replace(r"\bottomrule", " ");
                            if nested {
                                self.atom(" stack(");
                            }
                            for (i, row) in rows.split(r"\\").enumerate() {
                                if row.trim().is_empty() {
                                    continue;
                                }
                                if i > 0 {
                                    self.atom(if nested { "; " } else { " \\ " });
                                }
                                if nested {
                                    for (j, cell) in ams::after_break(row).split('&').enumerate() {
                                        if j > 0 {
                                            self.atom(" quad ");
                                        }
                                        self.math_cell(cell, depth + 1)?;
                                    }
                                } else {
                                    self.math_text(ams::after_break(row), depth + 1)?;
                                }
                            }
                            if nested {
                                self.atom(") ");
                            }
                            self.notes.insert("数式配列の列幅と罫線を確認".into());
                            s = tail;
                        } else {
                            self.text.push_str(raw);
                        }
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "\\" => {
                    s = ams::after_break(t);
                    if !s.trim().is_empty() && !s.trim_start().starts_with(r"\end{") {
                        let sep = match grid_kind {
                            Some("cases") => ", ",
                            Some(_) => "; ",
                            None if nested => " wide ",
                            None => " \\ ",
                        };
                        self.atom(sep);
                        // Keep an interval at the start of the next row.
                        // Read only lengths accepted by the array importer.
                        if s.len() < t.len()
                            && matches!(grid_kind, Some("cases" | "split" | "aligned" | "gathered"))
                        {
                            if let Some(length) = option(t)
                                .and_then(|(gap, _)| alignment::array_gap(gap))
                                .filter(|n| !n.is_empty())
                            {
                                self.atom(&format!("rowgap({length}){sep}"));
                            }
                        }
                    }
                }
                // Preserve the class of the entire nucleus. In particular
                // \mathbin\triangle and \triangle use the same glyph but
                // only the former has binary spacing and a break after it.
                "boxed" | "mathbin" if arg(t).is_some() => {
                    let (v, after) = arg(t).unwrap();
                    self.text.push_str(raw);
                    self.text.push('{');
                    self.formula_body(v, depth + 1, MathContext::Argument)?;
                    self.text.push('}');
                    s = after;
                }
                "mathinner" | "mathord" | "mathrel" | "mathop" | "mathopen" | "mathclose"
                | "mathpunct"
                    if arg(t).is_some() =>
                {
                    let (v, after) = arg(t).unwrap();
                    self.math_text(v, depth + 1)?;
                    s = after;
                }
                _ if annotated_arrow(cmd).is_some()
                    && (option(t).is_some() || group(t).is_some()) =>
                {
                    let (below, rest) = option(t).unwrap_or(("", t));
                    let (above, tail) = group(rest).context("Missing arrow label")?;
                    if matches!(cmd, "xrightarrow" | "xleftarrow" | "xmapsto")
                        && (!above.trim().is_empty() || !below.trim().is_empty())
                    {
                        self.text.push_str(raw);
                        if !below.trim().is_empty() {
                            self.text.push('[');
                            self.formula_body(below, depth + 1, MathContext::Argument)?;
                            self.text.push(']');
                        }
                        self.text.push('{');
                        if !above.trim().is_empty() {
                            self.formula_body(above, depth + 1, MathContext::Argument)?;
                        }
                        self.text.push('}');
                        s = tail;
                        continue;
                    }
                    let mut layers = 0;
                    for (label, start) in [(below, r"\underset{"), (above, r"\overset{")] {
                        if !label.trim().is_empty() {
                            self.text.push_str(start);
                            self.math_text(label, depth + 1)?;
                            self.text.push_str("}{");
                            layers += 1;
                        }
                    }
                    self.text.push_str(annotated_arrow(cmd).unwrap());
                    if layers == 0 {
                        self.text.push(' ');
                    }
                    for _ in 0..layers {
                        self.text.push('}');
                    }
                    s = tail;
                }
                "underbrace" | "overbrace" if group(t).is_some() => {
                    let (v, after) = group(t).unwrap();
                    let sign = if cmd == "underbrace" { '_' } else { '^' };
                    self.text.push_str(raw);
                    self.text.push('{');
                    self.formula_body(v, depth + 1, MathContext::Argument)?;
                    self.text.push('}');
                    s = after;
                    if let Some((label, tail)) = after.trim_start().strip_prefix(sign).and_then(arg)
                    {
                        if !label.trim().is_empty() {
                            self.text.push(sign);
                            self.text.push('{');
                            self.formula_body(label, depth + 1, MathContext::Argument)?;
                            self.text.push('}');
                        }
                        s = tail;
                    }
                }
                "substack" if group(t).is_some() => {
                    let (body, tail) = group(t).unwrap();
                    self.text.push_str(r"\substack{");
                    self.text.push_str(&body.replace(r"{\rm ", r"\mathrm{"));
                    self.text.push('}');
                    s = tail;
                }
                "qquad" if wrap && !nested => {
                    self.breakable_gaps.insert(self.markers.len());
                    self.atom(" wide ");
                }
                "big" | "Big" | "bigg" | "Bigg" | "bigm" | "Bigm" | "biggm" | "Biggm"
                | "limits" | "nolimits" | "notag" | "nonumber" => {
                    self.text.push(' ');
                }
                "rm" if t
                    .trim_start()
                    .split_once('}')
                    .is_some_and(|(a, _)| !a.is_ascii() && !a.contains('{')) =>
                {
                    let (a, b) = t.trim_start().split_once('}').unwrap();
                    self.math_label(a, depth + 1)?;
                    self.text.push('}');
                    braces = braces.saturating_sub(1);
                    s = b;
                }
                "rm" => {
                    self.text.push_str(r"\mathrm ");
                    if let Some((a, b)) = t.trim_start().split_once('}') {
                        if a.chars().all(char::is_alphabetic) {
                            self.text.push_str(&format!("{{{a}}}}}"));
                            // The consumed '}' closes the TeX group too.
                            // Leaving it open flattened subsequent & and \\.
                            braces = braces.saturating_sub(1);
                            s = b;
                        }
                    }
                }
                "overstack" | "overset" | "underset" | "stackrel"
                    if group(t).and_then(|a| group(a.1)).is_some() =>
                {
                    let (label, t) = group(t).unwrap();
                    let (v, tail) = group(t).unwrap();
                    self.text.push_str(if cmd == "underset" {
                        r"\underset{"
                    } else {
                        r"\overset{"
                    });
                    self.formula_body(label, depth + 1, MathContext::Argument)?;
                    self.text.push_str("}{");
                    self.formula_body(v, depth + 1, MathContext::Argument)?;
                    self.text.push('}');
                    s = tail;
                }
                "stackrel" => self.text.push_str(r"\overset"),
                "dotsc" | "dotso" => self.text.push_str(r"\ldots "),
                "dotsb" | "dotsi" | "dotsm" => self.text.push_str(r"\cdots "),
                "varsubsetneq" => self.text.push_str(r"\subsetneq "),
                "varsupsetneq" => self.text.push_str(r"\supsetneq "),
                "Pr" | "deg" => self.text.push_str(&format!("\\operatorname{{{cmd}}}")),
                "left" => {
                    if let Some((body, tail)) = evaluation(t) {
                        self.evaluation_bar(body, depth)?;
                        s = tail;
                        continue;
                    }
                    if let Some((rows, tail)) = alignment::right_cases(t) {
                        self.atom(" rcases(");
                        for (i, row) in rows.iter().enumerate() {
                            if i > 0 {
                                self.atom("; ");
                            }
                            for (j, cell) in row.iter().enumerate() {
                                if j > 0 {
                                    self.atom(" & ");
                                }
                                self.math_cell(cell, depth + 1)?;
                            }
                        }
                        self.atom(") ");
                        s = tail;
                        continue;
                    }
                    fences.push(t.starts_with('.'));
                    if let Some(rest) = t.strip_prefix('.') {
                        s = rest;
                    } else {
                        self.text.push_str(raw);
                    }
                }
                "right" => match (fences.pop(), t) {
                    (Some(true), _) if t.starts_with('.') => s = &t[1..],
                    (Some(true), _) if t.starts_with(')') => {
                        self.atom(" paren.r ");
                        s = &t[1..];
                    }
                    (Some(true), _) if t.starts_with(']') => {
                        self.atom(" bracket.r ");
                        s = &t[1..];
                    }
                    (Some(true), _) if t.starts_with('|') => {
                        self.atom("|");
                        s = &t[1..];
                    }
                    (Some(true), _) if t.starts_with(r"\}") => {
                        self.atom(" brace.r ");
                        s = &t[2..];
                    }
                    _ => self.text.push_str(raw),
                },
                "multicolumn" if group(t).and_then(|p| group(p.1)).is_some() => {
                    s = group(group(t).unwrap().1).unwrap().1;
                    self.notes.insert("結合セルを通常のセルに変換".into());
                }
                "textbf" | "textup" | "textsc" | "texttt" | "textit" | "textrm" | "textsf"
                | "textnormal"
                    if group(t).is_some() =>
                {
                    let (body, tail) = group(t).unwrap();
                    self.math_label(body, depth + 1)?;
                    s = tail;
                }
                "mathrm" | "text"
                    if group(t).is_some()
                        && (cmd == "text"
                            || group(t)
                                .unwrap()
                                .0
                                .contains(|c: char| !c.is_ascii_alphanumeric())) =>
                {
                    let (body, tail) = group(t).unwrap();
                    let display_text = cmd == "text" && display && !nested && grid.is_empty();
                    self.styled_math_label(body, depth + 1, display_text)?;
                    s = tail;
                }
                "colorbox" if group(t).and_then(|p| group(p.1)).is_some() => {
                    let (body, tail) = group(group(t).unwrap().1).unwrap();
                    let body = body
                        .strip_prefix(r"\color")
                        .and_then(group)
                        .map_or(body, |p| p.1);
                    let body = body
                        .strip_prefix('$')
                        .and_then(|s| s.strip_suffix('$'))
                        .unwrap_or(body);
                    self.math_text(body, depth + 1)?;
                    s = tail;
                    self.notes.insert("式の背景色を確認".into());
                }
                "color" | "textcolor"
                    if theme::color_argument(&self.text[..self.preamble_end], t).is_some() =>
                {
                    s = theme::color_argument(&self.text[..self.preamble_end], t)
                        .unwrap()
                        .1;
                    self.notes.insert("式の色を確認".into());
                }
                "essinf" | "esssup" => self.text.push_str(&format!("\\operatorname{{{cmd}}}")),
                // A math text atom uses literal characters. Only an ordinary
                // Yulang string would decode a Unicode escape here.
                "%" => self.atom(r#""%""#),
                "tag" | "hspace" if group(t.trim_start().trim_start_matches('*')).is_some() => {
                    let (v, a) = group(t.trim_start().trim_start_matches('*')).unwrap();
                    s = a;
                    let starred = t.trim_start().starts_with('*');
                    if cmd == "hspace" && !starred && alignment::valid_hspace(v) {
                        self.text.push_str(&format!(r"\hspace{{{v}}}"));
                    } else {
                        let star = if starred { "*" } else { "" };
                        self.notes.insert(format!(r"式の設定: \{cmd}{star}{{{v}}}"));
                    }
                }
                "ref" if t.trim_start().strip_prefix('*').and_then(group).is_some() => {
                    let (key, tail) = group(&t.trim_start()[1..]).unwrap();
                    let link = self.math_number(key, numbering::MathLink::Plain);
                    self.text.push_str(&format!("\\text{{{link}}}"));
                    s = tail;
                }
                "eqref" | "ref" | "autoref" | "cref" | "Cref" if group(t).is_some() => {
                    let (key, tail) = group(t).unwrap();
                    let link = self.math_link(cmd, key);
                    self.text.push_str(&format!("\\text{{{link}}}"));
                    s = tail;
                }
                "renewcommand"
                    if group(t).is_some_and(|(name, t)| {
                        name == r"\arraystretch" && group(t).is_some()
                    }) =>
                {
                    s = group(group(t).unwrap().1).unwrap().1;
                }
                "mathbf" if group(t).is_some_and(|(a, _)| a.contains('/')) => {
                    let (v, a) = group(t).unwrap();
                    self.math_text(v, depth + 1)?;
                    s = a;
                }
                "arg" => self.text.push_str(r"\operatorname{arg}"),
                "not"
                    if command(t.trim_start())
                        .is_some_and(|p| matches!(p.0, "subset" | "supset")) =>
                {
                    let (name, tail) = command(t.trim_start()).unwrap();
                    self.atom(if name == "subset" {
                        " subset.not "
                    } else {
                        " supset.not "
                    });
                    s = tail;
                }
                _ => self.text.push_str(raw),
            }
        }
        Ok(())
    }

    // A text atom cannot contain TeX commands. Split out its embedded math
    // and keep each reference visible, with a review note for the label.
    // A zero-width makebox centers the overscript on the nucleus even
    // when the annotation is wider. Keep both arguments editable.
    fn stack_on(&mut self, base: &str, note: &str, gap: Option<&str>, depth: usize) -> Result<()> {
        let js = self.layout.js.as_ref().unwrap();
        let space = js.space(gap.unwrap_or("3pt")).unwrap_or(0);
        let mut note = note.trim();
        let mut lap = false;
        if let Some(("makebox", t)) = command(note) {
            lap = option(t).is_some_and(|(s, _)| js.space(s) == Some(0));
            if let Some((inner, "")) = group(skip_option(skip_option(t))) {
                note = inner.trim();
            }
        }
        let mut color = None;
        if let Some((name, rest)) = command(note)
            .filter(|(k, _)| *k == "color")
            .and_then(|(_, t)| group(t))
        {
            color = theme::color(&self.text[..self.preamble_end], name);
            note = rest.trim_start();
        }
        if let Some(rest) = note.strip_prefix(r"\scriptsize") {
            note = rest.trim_start();
        }
        // Convert the TeX length to em once; reuse each style for the
        // whole manuscript. Only the arguments remain in the formula.
        let gap = (f64::from(space) / js.body).round().clamp(0., 4000.) / 1000.;
        let mut values = Vec::new();
        if gap != 0.3 {
            values.push(format!("gap = {}", theme::native::number(gap)));
        }
        if lap {
            values.push("lap = true".to_owned());
        }
        if let Some(c) = color {
            values.push(format!("color = {}", theme::native::ink(c)));
        }
        let command = if values.is_empty() {
            "stackon {}".to_owned()
        } else {
            format!("stackon({})", values.join(", "))
        };
        let name = if let Some(name) = self.stacks.get(&command) {
            name.clone()
        } else {
            let used = |s: &str| {
                self.stacks.values().any(|name| name == s)
                    || self
                        .macros
                        .get(s)
                        .is_some_and(|(_, body)| !body.trim_start().starts_with(r"\stackon"))
                    || self.aliases.contains_key(s)
            };
            let base = self
                .stack_macro
                .take()
                .filter(|s| !used(s))
                .unwrap_or_else(|| "noteabove".into());
            let mut name = base.clone();
            let mut i = 0_u16;
            while used(&name) {
                ensure!(i < 676, "Too many annotation styles");
                name = format!(
                    "{base}{}{}",
                    char::from(b'A' + (i / 26) as u8),
                    char::from(b'A' + (i % 26) as u8)
                );
                i += 1;
            }
            self.stacks.insert(command, name.clone());
            name
        };
        self.atom(&format!(" {name}("));
        self.math_label(base, depth + 1)?;
        self.atom(",");
        self.math_label(note, depth + 1)?;
        self.atom(") ");
        Ok(())
    }
}

// Adjacent control words in the TeX token stream are distinct even
// when argument substitution removes their original separator.
pub(super) fn ends_word(text: &str) -> bool {
    let prefix = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    prefix.len() != text.len() && prefix.ends_with('\\')
}
