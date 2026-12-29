//! Keep both sides of a latexdiff manuscript. Resolve its structural
//! markers before scanning section titles, alignments and command arguments.
//! The generated preamble is never executed.
use super::{command, opaque};

const BEGIN: &str = "%DIF PREAMBLE EXTENSION ADDED BY LATEXDIFF";
const END: &str = "%DIF END PREAMBLE EXTENSION ADDED BY LATEXDIFF";

// CFONT uses a smaller face for removed text and sans serif for additions.
// Only read literal, one-argument declarations. Never import the generated
// macro bodies (which can include file operations and further definitions).
#[derive(Clone, Copy)]
struct Style<'a> {
    ink: super::theme::Color,
    face: &'a str,
}

#[derive(Clone, Copy, Default)]
struct Styles<'a> {
    added: Option<Style<'a>>,
    removed: Option<Style<'a>>,
}

impl<'a> Styles<'a> {
    fn definition(&mut self, source: &str, tail: &'a str) -> Option<&'a str> {
        let (name, t) = super::group(tail)?;
        let dest = match name.trim() {
            r"\DIFdeltex" | r"\DIFdel" => &mut self.removed,
            r"\DIFaddtex" | r"\DIFadd" => &mut self.added,
            _ => return None,
        };
        let ("1", t) = super::option(t)? else {
            return None;
        };
        let (body, rest) = super::group(t)?;
        let (body, end) = super::group(body)?;
        if !end.trim().is_empty() {
            return None;
        }
        let body = body.trim();
        let body = body.strip_prefix(r"\protect").unwrap_or(body).trim_start();
        let ("color", t) = command(body)? else {
            return None;
        };
        let (Some(ink), t) = super::theme::color_argument(source, t)? else {
            return None;
        };
        let (face, arg) = command(t.trim_start())?;
        if arg.trim() != "#1" || !(matches!(face, "sf" | "sffamily") || super::font(face).is_some())
        {
            return None;
        }
        *dest = Some(Style { ink, face });
        Some(rest)
    }

    // TeX stores the title and credits as tokens. latexdiff often puts
    // the font declarations *after* them, just before \begin{document}.
    // Read only top-level declarations in the marked preamble, never a
    // quotation, a macro body or a listing in the manuscript.
    fn preamble(source: &'a str) -> Self {
        let mut styles = Self::default();
        let Some((_, tail)) = source.split_once(BEGIN) else {
            return styles;
        };
        let Some((generated, _)) = extension(tail) else {
            return styles;
        };
        for (start, name, args) in super::document_commands(source) {
            if matches!(name, "providecommand" | "renewcommand")
                && generated
                    .as_bytes()
                    .as_ptr_range()
                    .contains(&start.as_ptr())
            {
                styles.definition(source, args);
            }
        }
        styles
    }
}

fn extension(tail: &str) -> Option<(&str, &str)> {
    let (generated, after) = tail.split_once(END)?;
    generated
        .lines()
        .all(|line| line.trim().is_empty() || line.contains("%DIF PREAMBLE"))
        .then_some((generated, after))
}

impl Style<'_> {
    // Changes containing a display, comment or nested markers must still be
    // scanned token by token. Only collapse soft wraps in a single text span.
    fn inline<'a>(
        self,
        tail: &'a str,
        out: &mut String,
        front: bool,
        title: bool,
    ) -> Option<&'a str> {
        let (part, rest) = super::group(tail)?;
        if part.trim().is_empty()
            || part.contains('%')
            || part
                .trim()
                .lines()
                .skip(1)
                .any(|line| line.trim().is_empty())
            || [r"\DIF", r"\begin", r"\end", r"\verb", "$$", r"\par"]
                .iter()
                .any(|s| part.contains(s))
        {
            return None;
        }
        let body = part.replace("\r\n", " ").replace(['\r', '\n'], " ");
        if has_break(&body) && !body.trim_start().starts_with(r"\shortstack") {
            if !front || !super::inline_color_body(&body, true) {
                return None;
            }
            out.push_str(&self.lines(&body, title)?);
        } else {
            if body.contains(r"\[") {
                return None;
            }
            self.span(&body, out, title);
        }
        Some(rest)
    }

    // A title or credit can contain multiple lines. Keep the break (and its
    // optional length) between the styled spans. An inline face cannot
    // enclose a block in Yumark. Discard the entire attempt on ambiguity.
    fn lines(self, mut body: &str, title: bool) -> Option<String> {
        let mut out = String::new();
        let mut s = body;
        while let Some(i) = s.find(['\\', '{', '$']) {
            s = &s[i..];
            if s.starts_with('{') {
                let (group, t) = super::group(s)?;
                if has_break(group) {
                    return None;
                }
                s = t;
            } else if let Some((_, formula, _, t)) = super::math(s) {
                if has_break(formula) {
                    return None;
                }
                s = t;
            } else {
                let (cmd, tail) = command(s)?;
                if matches!(cmd, "\\" | "newline" | "linebreak") {
                    self.span(&body[..body.len() - s.len()], &mut out, title);
                    let next = if cmd == "newline" {
                        tail
                    } else {
                        super::option(tail).map_or(tail, |v| v.1)
                    };
                    out.push_str(&s[..s.len() - next.len()]);
                    body = next;
                    s = next;
                    continue;
                }
                s = tail;
            }
        }
        self.span(body, &mut out, title);
        Some(out)
    }

    fn color(self) -> String {
        match self.ink {
            [255, 0, 0] => "{red}".into(),
            [0, 0, 255] => "{blue}".into(),
            [r, g, b] => format!("[RGB]{{{r},{g},{b}}}"),
        }
    }

    fn span(self, body: &str, out: &mut String, title: bool) {
        if body.trim().is_empty() {
            out.push_str(body);
            return;
        }
        let ink = self.color();
        let before = if body.starts_with(char::is_whitespace) {
            " "
        } else {
            ""
        };
        let after = if body.ends_with(char::is_whitespace) {
            " "
        } else {
            ""
        };
        let body = body.trim();
        let face = self.face;
        // In body text the space before the color pop was set in
        // the changed face, including its space factor and shrink.
        let (inner, outer) = if title { ("", after) } else { (after, "") };
        out.push_str(&format!(r"\textcolor{ink}{{{before}"));
        // The old declaration \sf resets the series before selecting
        // sans. A plain \textsf would inherit the bold AMS title.
        if title && face == "sf" {
            out.push_str(&format!(r"\textnormal{{\textsf{{{body}}}}}"));
        } else if matches!(face, "sf" | "sffamily") {
            out.push_str(&format!(r"\textsf{{{body}{inner}}}"));
        } else {
            out.push_str(&format!(r"{{\{face} {body}{inner}}}"));
        }
        out.push_str(outer);
        out.push('}');
    }
}

fn has_break(body: &str) -> bool {
    [r"\\", r"\newline", r"\linebreak"]
        .iter()
        .any(|v| body.contains(v))
}

// In an ordinary formula a text size switch comes too late to
// change math fonts. An alignment, however, starts fresh math lists
// in its cells. Move the declaration outside the display only when
// the revision encloses the entire alignment.
fn revised_alignment(body: &str) -> bool {
    let Some(("DIFdel" | "DIFadd" | "DIFdelFL" | "DIFaddFL", args)) = command(body.trim()) else {
        return false;
    };
    let Some((inner, rest)) = super::group(args) else {
        return false;
    };
    if !rest.trim().is_empty() {
        return false;
    }
    let Some(("begin", tail)) = command(inner.trim_start()) else {
        return false;
    };
    let Some((env @ ("aligned" | "alignedat" | "gathered" | "array" | "matrix" | "cases"), tail)) =
        super::group(tail)
    else {
        return false;
    };
    tail.split_once(&format!(r"\end{{{env}}}"))
        .is_some_and(|(_, rest)| matches!(rest.trim(), "" | "." | "," | ";" | ":"))
}

// A math diff can bisect a delimiter, exponent or alignment cell. Keeping
// the old and new tokens in the same equation can silently change a
// theorem. Build the two expressions before parsing either of them.
fn revisions(mut s: &str) -> Option<(String, String)> {
    let mut old = String::new();
    let mut new = String::new();
    let mut which = None;
    let mut removed = false;
    let mut added = false;
    let mut push = |text: &str, side: Option<bool>| {
        if side != Some(true) {
            old.push_str(text);
        }
        if side != Some(false) {
            new.push_str(text);
        }
    };
    while let Some(i) = s.find(['\\', '%']) {
        push(&s[..i], which);
        s = &s[i..];
        if let Some(rest) = opaque(s) {
            // Only recover literal delimiters and known math atoms.
            // Never reinstate commented-out labels, files or commands.
            if let Some(body) = s
                .strip_prefix("%DIFDELCMD < ")
                .and_then(|v| v.lines().next())
            {
                let atom = body.trim_end_matches('%').trim();
                if matches!(atom, r"\quad" | r"\qquad") {
                    // latexdiff suppressed the original layout command.
                    // Keep the terms distinct, without restoring a full
                    // column gap in the middle of a reconstructed formula.
                    push(r"\; ", Some(false));
                    removed = true;
                } else if matches!(
                    atom,
                    "[" | "]"
                        | r"\coloneqq"
                        | r"\le"
                        | r"\ge"
                        | r"\overset{\mathrm d}{\longrightarrow}"
                ) {
                    push(atom, Some(false));
                    push(" ", Some(false));
                    removed = true;
                }
            } else if !s.starts_with('%') {
                push(&s[..s.len() - rest.len()], which);
            }
            s = rest;
            continue;
        }
        let (name, tail) = command(s)?;
        let cmd = name.strip_suffix("FL").unwrap_or(name);
        match cmd {
            "DIFaddbegin" | "DIFdelbegin" => {
                let is_new = cmd == "DIFaddbegin";
                which = Some(is_new);
                added |= is_new;
                removed |= !is_new;
                s = tail.trim_start();
            }
            "DIFaddend" | "DIFdelend" => {
                which = None;
                s = tail.trim_start();
            }
            "DIFdel" | "DIFadd" => {
                let (part, rest) = super::group(tail)?;
                if part.contains(r"\DIF") {
                    return None;
                }
                let is_new = cmd == "DIFadd";
                added |= is_new;
                removed |= !is_new;
                push(part, Some(is_new));
                // A closing brace can be the only terminator of a control
                // word. A space here is ignored in math mode.
                if part.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    push(" ", Some(is_new));
                }
                s = rest;
            }
            "label" | "tag" => return None,
            _ => {
                push(&s[..s.len() - tail.len()], which);
                s = tail;
            }
        }
    }
    push(s, which);
    if !added && !removed {
        return None;
    }
    if !added {
        new.clear();
    }
    if !removed {
        old.clear();
    }
    Some((old, new))
}

// latexdiff prints the deleted section's number, then compensates for
// that one step. Keep both operations. Its subsections, equations and
// section-scoped theorems have already restarted when the number goes back.
fn removed_heading<'a>(name: &str, tail: &'a str) -> Option<(String, &'a str)> {
    if !matches!(name, "section" | "subsection" | "subsubsection" | "chapter") {
        return None;
    }
    let (title, rest) = super::group(tail)?;
    let t = rest.trim_start().strip_prefix("%DIFAUXCMD")?.trim_start();
    let t = t.strip_prefix(r"\addtocounter")?;
    let (counter, t) = super::group(t)?;
    let (change, after) = super::group(t)?;
    if counter != name || change.trim() != "-1" || !after.trim_start().starts_with("%DIFAUXCMD") {
        return None;
    }
    let title = title.trim();
    let removed = if let Some(rest) = title.strip_prefix(r"\DIFdel") {
        let (body, end) = super::group(rest)?;
        if !end.trim().is_empty() {
            return None;
        }
        body
    } else {
        // A complex title is left as a whole commented TeX command.
        let title = title
            .strip_prefix("%DIFDELCMD < ")?
            .trim_end_matches('%')
            .trim();
        let t = title.strip_prefix(r"\texorpdfstring")?;
        let (body, t) = super::group(t)?;
        let (_, end) = super::group(t)?;
        if !end.trim().is_empty() {
            return None;
        }
        body
    };
    if removed.is_empty() || removed.contains(r"\DIF") {
        return None;
    }
    Some((
        format!("\\{name}{{\\textcolor{{red}}{{{removed}}}}}\n\\addtocounter{{{name}}}{{-1}}"),
        after,
    ))
}

pub(super) fn read(source: &str) -> Option<String> {
    if !source
        .lines()
        .take(64)
        .any(|line| matches!(line.trim(), "%DIF LATEXDIFF DIFFERENCE FILE" | BEGIN))
    {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut styles = Styles::preamble(source);
    let mut front = true;
    let mut ams = false;
    let mut title_end = usize::MAX;
    let mut math_tail = source.len();
    let mut scopes = Vec::new();
    let mut s = source;
    while let Some(at) = s.find(['\\', '%', '$', '{', '}']) {
        out.push_str(&s[..at]);
        s = &s[at..];
        if let Some(t) = opaque(s) {
            if s.starts_with(BEGIN) {
                if let Some((_, after)) = extension(t) {
                    s = after.split_once('\n').map_or("", |p| p.1);
                    continue;
                }
            }
            if !s.starts_with("%DIF") {
                out.push_str(&s[..s.len() - t.len()]);
            } else if !out.is_empty()
                && !out.ends_with('\n')
                && t.trim_start_matches([' ', '\t', '\r']).starts_with('\n')
            {
                // A comment consumes the end of its own line, but an
                // empty line *after* it still contributes a TeX \par.
                out.push('\n');
            }
            s = t;
            continue;
        }
        if let Some((l, body, r, rest)) = super::math(s) {
            if matches!(l, r"\[" | r"\(" | "$" | "$$") && body.contains(r"\DIF") {
                if let Some((old, new)) = revisions(body) {
                    let sized = matches!(l, r"\[" | "$$") && revised_alignment(body);
                    // One unnumbered display can contain a change to a
                    // subscript or delimiter. Keep both reconstructed
                    // expressions atomic, but let the paragraph builder
                    // break *between* them when they do not fit together.
                    let pair = ams
                        && matches!(l, r"\[" | "$$")
                        && [&old, &new].iter().all(|expr| {
                            !expr.trim().is_empty()
                                && !expr.contains(r"\begin")
                                && !expr.contains('&')
                                && !has_break(expr)
                        });
                    if pair {
                        out.push_str(r"\begin{center}");
                    }
                    for (i, (style, fallback, expr)) in [
                        (styles.removed, "{red}", old),
                        (styles.added, "{blue}", new),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if expr.trim().is_empty() {
                            continue;
                        }
                        let color = style
                            .map(Style::color)
                            .unwrap_or_else(|| fallback.to_owned());
                        let painted = if pair {
                            if i != 0 {
                                // One breakable word space separates the
                                // complete versions even on a narrow line.
                                out.push(' ');
                            }
                            format!(r"\textcolor{color}{{$\displaystyle {}$}}", expr.trim())
                        } else {
                            format!(r"\textcolor{color}{{{l}{expr}{r}}}")
                        };
                        if let Some(face) = style
                            .map(|s| s.face)
                            .filter(|s| sized && super::font(s).is_some())
                        {
                            out.push_str(&format!(r"{{\{face} {painted}}}"));
                        } else {
                            out.push_str(&painted);
                        }
                    }
                    if pair {
                        out.push_str(r"\end{center}");
                    }
                    s = rest;
                    continue;
                }
            }
            // Always consume a whole span. Otherwise the closing $
            // of a clean formula can be mistaken for the next opener.
            if !body.contains(r"\DIF") {
                out.push_str(&s[..s.len() - rest.len()]);
                s = rest;
                continue;
            }
            // A labeled display or alignment stays in math mode while the
            // body is scanned. Text font changes would detach its label.
            math_tail = math_tail.min(rest.len());
        }
        if s.starts_with(['$', '{', '}']) {
            match s.as_bytes()[0] {
                b'{' => scopes.push(styles),
                b'}' => styles = scopes.pop().unwrap_or(styles),
                _ => {}
            }
            out.push(s.as_bytes()[0] as char);
            s = &s[1..];
            continue;
        }
        let Some((name, tail)) = command(s) else {
            break;
        };
        if front && name == "documentclass" {
            ams =
                super::group(super::skip_option(tail)).is_some_and(|(class, _)| class == "amsart");
        }
        if name == "title" {
            let body = super::option(tail).map_or(tail, |opt| opt.1);
            if let Some((_, after)) = super::group(body) {
                title_end = after.len();
            }
        }
        if front && name == "begin" && super::group(tail).is_some_and(|(env, _)| env == "document")
        {
            front = false;
        }
        if let Some((heading, rest)) = removed_heading(name, tail) {
            out.push_str(&heading);
            s = rest;
            continue;
        }
        let kind = name.strip_suffix("FL").unwrap_or(name);
        match kind {
            "DIFadd" | "DIFaddtex" | "DIFdel" | "DIFdeltex" => {
                let (style, fallback) = if kind.starts_with("DIFadd") {
                    (styles.added, r"\textcolor{blue}")
                } else {
                    (styles.removed, r"\textcolor{red}")
                };
                if let Some(rest) = style
                    .filter(|_| s.len() <= math_tail)
                    .and_then(|st| st.inline(tail, &mut out, front, s.len() > title_end))
                {
                    s = rest;
                    continue;
                }
                out.push_str(fallback);
            }
            "renewcommand" if tail.trim_start().starts_with(r"{\DIF") => {
                if let Some(rest) = styles.definition(source, tail) {
                    s = rest;
                    continue;
                }
                out.push_str(&s[..s.len() - tail.len()]);
            }
            "begingroup" | "endgroup" => {
                if name == "begingroup" {
                    scopes.push(styles);
                } else if let Some(saved) = scopes.pop() {
                    styles = saved;
                }
                out.push_str(&s[..s.len() - tail.len()]);
            }
            "DIFaddbegin" | "DIFaddend" | "DIFdelbegin" | "DIFdelend" | "DIFmodbegin"
            | "DIFmodend" => {
                s = tail.trim_start_matches([' ', '\t']);
                continue;
            }
            _ => out.push_str(&s[..s.len() - tail.len()]),
        }
        s = tail;
    }
    out.push_str(s);
    Some(out)
}

#[test]
fn diff_controls_are_local_to_marked_manuscripts() {
    let plain = r"\DIFadd{a}\verb|\DIFdel{x}|";
    assert!(read(plain).is_none());
    let t = format!(
        r"%DIF LATEXDIFF DIFFERENCE FILE
{BEGIN}
\providecommand{{\DIFadd}}[1]{{#1}} %DIF PREAMBLE
{END}
\DIFdelbeginFL \DIFdelFL{{old}}\DIFdelendFL %DIFDELCMD < ignored
{plain}"
    );
    assert_eq!(
        read(&t).unwrap(),
        r"\textcolor{red}{old}\textcolor{blue}{a}\verb|\DIFdel{x}|"
    );
}

#[test]
fn a_blank_line_after_a_removed_command_still_ends_the_paragraph() {
    let s = read("%DIF LATEXDIFF DIFFERENCE FILE\n\\DIFdel{First.}%DIFDELCMD <\n\n%DIFDELCMD < %%%\n\\DIFdel{Second.}%DIFDELCMD < ignored\nNext.").unwrap();
    assert_eq!(
        s,
        "\\textcolor{red}{First.}\n\n\\textcolor{red}{Second.}Next."
    );
}

#[test]
fn delayed_title_and_credit_use_the_generated_styles() {
    let source = format!(
        r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass{{amsart}}
\title{{\DIFdel{{Old }}\DIFadd{{New }}title}}
\thanks{{\DIFadd{{First\\[0.4ex]Next}}}}
{BEGIN}
\providecommand{{\DIFaddtex}}[1]{{{{\protect\color{{blue}} \sf #1}}}} %DIF PREAMBLE
\providecommand{{\DIFdeltex}}[1]{{{{\protect\color{{red}} \scriptsize #1}}}} %DIF PREAMBLE
{END}
\begin{{document}}
\DIFadd{{Body}}"
    );
    let output = read(&source).unwrap();
    assert!(
        output.contains(
            r"\title{\textcolor{red}{{\scriptsize Old} }\textcolor{blue}{\textnormal{\textsf{New}} }title}"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            r"\thanks{\textcolor{blue}{\textsf{First}}\\[0.4ex]\textcolor{blue}{\textsf{Next}}}"
        ),
        "{output}"
    );
    assert!(output.contains(r"\textcolor{blue}{\textsf{Body}}"));
    let family = read(&source.replace(r"\sf #1", r"\sffamily #1")).unwrap();
    assert!(!family.contains(r"\textnormal"));
    for nested in [
        r"First\\\textbf{A\\B}",
        r"First\\\[x\]",
        r"First\\[bad]Next",
    ] {
        let other = source.replace(r"First\\[0.4ex]Next", nested);
        assert!(read(&other)
            .unwrap()
            .contains(&format!(r"\thanks{{\textcolor{{blue}}{{{nested}}}}}")));
    }

    // A diff shown as an example in the document cannot style its title.
    for text in [
        source.replace(BEGIN, &format!("\\begin{{document}}\n{BEGIN}")),
        source
            .replace(BEGIN, &format!("\\begin{{verbatim}}\n{BEGIN}"))
            .replace(END, &format!("{END}\n\\end{{verbatim}}")),
        source.replace(" %DIF PREAMBLE", ""),
        source.replace(r"\scriptsize #1", r"\scriptsize \input{file}#1"),
    ] {
        assert!(read(&text)
            .unwrap()
            .contains(r"\title{\textcolor{red}{Old }"));
    }
}

#[test]
fn a_whole_revised_alignment_selects_its_own_math_size() {
    let source = r"%DIF LATEXDIFF DIFFERENCE FILE
%DIF PREAMBLE EXTENSION ADDED BY LATEXDIFF
\providecommand{\DIFdeltex}[1]{{\protect\color{red} \scriptsize #1}} %DIF PREAMBLE
%DIF END PREAMBLE EXTENSION ADDED BY LATEXDIFF
\begin{document}
\[\DIFdel{\begin{aligned}x&=a\\y&=b\end{aligned},}\]
\[\DIFdel{x+y}\]
$k\DIFdel{_i}$";
    let result = read(source).unwrap();
    assert!(
        result.contains(
            r"{\scriptsize \textcolor{red}{\[\begin{aligned}x&=a\\y&=b\end{aligned},\]}}"
        ),
        "{result}"
    );
    assert_eq!(result.matches(r"\scriptsize").count(), 1);
    assert!(result.contains(r"\textcolor{red}{\[x+y \]}"));
    assert!(!revised_alignment(
        r"\DIFdel{\begin{aligned}x&=y\end{aligned}+a}"
    ));
    assert!(!revised_alignment(
        r"\DIFdel{\begin{aligned}x&=y\end{aligned}}\DIFadd{z}"
    ));
}

#[test]
fn revised_exponents_do_not_attach_to_deleted_operands() {
    let s = read(
        r"%DIF LATEXDIFF DIFFERENCE FILE
\[q\DIFdelbegin \DIFdel{_{m,k}}\DIFdelend \DIFaddbegin \DIFadd{_n}\DIFaddend (x)\]",
    )
    .unwrap();
    assert_eq!(
        s,
        r"\textcolor{red}{\[q_{m,k}(x)\]}\textcolor{blue}{\[q_n (x)\]}"
    );
}

#[test]
fn revised_displays_keep_a_break_between_complete_formulas() {
    let source = r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass[11pt]{amsart}\begin{document}
\[q\DIFdelbegin \DIFdel{_{m,k}}\DIFdelend \DIFaddbegin \DIFadd{_n}\DIFaddend (x)\]
\[\DIFdel{a+b}\]
\[\DIFdel{c}\DIFadd{d}\label{eq:id}\]
\[\DIFdel{\begin{aligned}a&=b\end{aligned}}\DIFadd{z}\]
\end{document}";
    let s = read(source).unwrap();
    assert_eq!(s.matches(r"\begin{center}").count(), 1, "{s}");
    assert!(
        s.contains(r"\begin{center}\textcolor{red}{$\displaystyle q_{m,k}(x)$} \textcolor{blue}{$\displaystyle q_n (x)$}\end{center}"),
        "{s}"
    );
    assert!(s.contains(r"\textcolor{red}{\[a+b \]}"), "{s}");
    assert!(s.contains(r"\label{eq:id}"), "{s}");
}

#[test]
fn suppressed_display_gaps_do_not_reinstate_a_wide_column() {
    let (old, new) = revisions(
        r"\DIFdelbegin \DIFdel{a}%DIFDELCMD < \le %%%
\DIFdel{b}%DIFDELCMD < \qquad%%%
\DIFdel{(x\in E)}\DIFdelend \DIFadd{c \qquad d}",
    )
    .unwrap();
    let old: Vec<_> = old.split_whitespace().collect();
    assert_eq!(old, ["a", r"\le", "b", r"\;", r"(x\in", "E)"]);
    assert_eq!(new.trim(), r"c \qquad d");
}

#[test]
fn a_removed_heading_does_not_step_the_live_section() {
    let input = r"%DIF LATEXDIFF DIFFERENCE FILE
\section{\DIFdel{Legacy}}%DIFAUXCMD
\addtocounter{section}{-1}%DIFAUXCMD
\section{Current}\label{sec:new}";
    let normalized = read(input).unwrap();
    assert!(
        normalized.contains(
            r"\section{\textcolor{red}{Legacy}}
\addtocounter{section}{-1}"
        ),
        "{normalized}"
    );
    assert_eq!(normalized.matches(r"\addtocounter").count(), 1);
    assert!(normalized.contains(r"\section{Current}\label{sec:new}"));
    assert!(removed_heading("section", r"{\DIFdel{X}}\addtocounter{section}{-1}").is_none());
    assert!(removed_heading(
        "section",
        r"{\DIFdel{X}}%DIFAUXCMD
\addtocounter{equation}{-1}%DIFAUXCMD"
    )
    .is_none());
}
