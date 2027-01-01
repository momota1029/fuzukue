//! Literal examples are manuscript content. Keep them out of both the TeX
//! macro expander and the markup parser, including math inside examples.
use super::{command, group, Document};
use std::fmt::Write;

pub(super) fn quoted(line: &str, visible: bool) -> String {
    let mut text = String::new();
    for c in line.chars() {
        match c {
            ' ' if visible => text.push('␣'),
            '\t' => text.push_str("    "),
            '\\' => text.push_str(r"\\"),
            '"' | '%' | '$' | '\u{e000}' | '\u{e001}' => {
                let _ = write!(text, "\\u{{{:x}}}", c as u32);
            }
            c if c.is_control() => text.push(' '),
            _ => text.push(c),
        }
    }
    text
}

// Neither \verb nor ordinary \texttt gives a qualified name URL
// breakpoints. Keep \nolinkurl, \path and explicit \allowbreak separate.
fn fixed_identifier(text: &str) -> bool {
    text.split_ascii_whitespace().any(|word| {
        word.is_ascii()
            && (word.len() >= 32
                || word.len() >= 14
                    && word.contains([':', '/', '.', '_', '-', '['])
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"./_:-[]+,".contains(&b)))
    })
}

fn code(mut text: &str) -> Option<String> {
    // Decode literal escapes only. Empty groups also occur between the
    // two hyphens in exported TeX, to suppress ligatures.
    let mut value = String::with_capacity(text.len());
    let mut allow_break = false;
    while !text.is_empty() {
        if let Some(rest) = text.strip_prefix("{}") {
            text = rest;
        } else if let Some((name, rest)) = command(text) {
            text = rest;
            match name {
                "_" | "#" | "&" | "$" | "%" | "{" | "}" | " " => value.push_str(name),
                _ => {
                    text = super::jsclasses::after_control_word(rest);
                    value.push(match name {
                        "textbackslash" => '\\',
                        "textasciicircum" => '^',
                        "textasciitilde" => '~',
                        "textbar" => '|',
                        "textless" => '<',
                        "textgreater" => '>',
                        "allowbreak" => {
                            allow_break = true;
                            continue;
                        }
                        _ => return None,
                    });
                }
            }
        } else {
            let ch = text.chars().next()?;
            if matches!(ch, '\r' | '\n' | '{' | '}' | '$' | '~' | '%' | '\\') {
                return None;
            }
            value.push(ch);
            text = &text[ch.len_utf8()..];
        }
    }
    // A normal \texttt argument must not become a URL in either output.
    // Use the explicit face for words that can acquire identifier breaks.
    // Explicitly breakable paths and short literals retain ordinary code.
    let fixed = !allow_break && fixed_identifier(&value);
    let name = if fixed { "typewriter" } else { "code" };
    Some(format!(r#"\{name}("{}")"#, quoted(&value, false)))
}

// A size declaration inside \texttt still uses a typewriter face.
// Keep both scopes explicit, and never interpret an arbitrary TeX
// command in the rest of a literal as a formatting instruction.
pub(super) fn typewriter(text: &str) -> Option<String> {
    if let Some((name, tail)) = command(text) {
        if let Some(size) = super::font(name) {
            let tail = super::jsclasses::after_control_word(tail);
            let value = code(tail.strip_prefix("{}").unwrap_or(tail))?;
            return Some(format!("{}[{value}]", super::type_size(size)));
        }
    }
    code(text)
}

// An initial font switch continues across explicit line breaks. Accept
// literal characters and TeX's escaped symbols only. Structural macros
// and nested groups still go through the regular document converter.
fn literal_lines(mut body: &str) -> Option<String> {
    let mut lines = Vec::new();
    loop {
        let (line, rest) = super::metadata_row(body);
        let text = line.trim();
        if text.is_empty() {
            return None;
        }
        lines.push(code(text)?);
        let Some(tail) = rest else { break };
        body = tail.trim_start();
        if body.starts_with(['[', '*']) {
            return None;
        }
    }
    Some(lines.join(r"\newline()"))
}

impl Document {
    pub(super) fn ams_quote(&mut self, kind: &str, body: &str, depth: usize) -> super::Result<()> {
        let mut body = body.trim();
        let mut size = "";
        let mut mono = false;
        let mut text = body;
        while let Some((cmd, tail)) = command(text) {
            if cmd == "ttfamily" {
                mono = true;
            } else if super::font(cmd).is_some_and(|n| n <= 22) {
                size = cmd;
            } else {
                break;
            }
            text = super::jsclasses::after_control_word(tail);
        }
        let literal = mono.then(|| literal_lines(text)).flatten();
        if literal.is_some() || !mono {
            body = text;
        } else {
            size = "";
        }
        self.paragraph();
        if size.is_empty() || size == "normalsize" {
            self.emit(format!("\\{kind}{{"));
        } else {
            self.emit(format!("\\{kind}(size=\"{size}\"){{"));
        }
        self.paragraph();
        if let Some(literal) = literal {
            self.emit(literal);
        } else {
            self.render_alignment(body, depth)?;
        }
        self.paragraph();
        self.emit("}");
        self.paragraph();
        Ok(())
    }

    pub(super) fn plain_or_literal(&mut self, text: &str) {
        if !text.is_empty()
            && text.len() <= 512
            && !text.starts_with('/')
            && !text.contains("//")
            && !text.contains("--")
            && !text.contains("/*")
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | ':'))
            && !text.ends_with('.')
            && text != "-"
        {
            self.emit(text);
        } else {
            self.emit(format!(r#"\chars("{}")"#, quoted(text, false)));
        }
    }
    pub(super) fn verbatim(&mut self, region: &str, depth: usize) -> super::Result<bool> {
        let Some((cmd, t)) = command(region) else {
            return Ok(false);
        };
        if cmd == "verb" {
            let raw = t.strip_prefix('*').unwrap_or(t);
            let Some(c) = raw.chars().next() else {
                return Ok(false);
            };
            let Some(text) = raw.strip_prefix(c).and_then(|s| s.strip_suffix(c)) else {
                return Ok(false);
            };
            if c.is_whitespace() || text.contains(['\r', '\n']) {
                return Ok(false);
            }
            let name = if fixed_identifier(text) {
                "typewriter"
            } else {
                "code"
            };
            self.emit(format!("\\{name}(\"{}\")", quoted(text, raw != t)));
            return Ok(true);
        }
        if cmd != "begin" {
            return Ok(false);
        }
        let Some((name, t)) = group(t) else {
            return Ok(false);
        };
        if !matches!(name, "verbatim" | "verbatim*" | "comment" | "lstlisting") {
            return Ok(false);
        }
        let Some(text) = t.strip_suffix(&format!("\\end{{{name}}}")) else {
            return Ok(false);
        };
        if name == "comment" {
            return Ok(true);
        }
        let (options, text) = if name == "lstlisting" {
            super::option(text).unwrap_or(("", text))
        } else {
            ("", text)
        };
        let text = text
            .strip_prefix("\r\n")
            .or_else(|| text.strip_prefix('\n'))
            .unwrap_or(text);
        if name != "verbatim*"
            && !self.slides
            && self.listing(text, options, None, name == "lstlisting", depth)?
        {
            return Ok(true);
        }
        self.paragraph();
        for line in text.lines() {
            let line = quoted(line, name == "verbatim*");
            self.emit(format!(
                "\\code({}\"{}\")",
                if self.slides { "size=7," } else { "" },
                if line.is_empty() { " " } else { &line }
            ));
            self.paragraph();
        }
        Ok(true)
    }
}

// Only explicit, bounded lengths enter the fence. Omitting these fields
// leaves the code flush with the column and the numbers in its margin.
fn listing_length(s: &str) -> Option<String> {
    let s = s.trim();
    let unit = ["pt", "bp", "em", "mm", "cm", "in"]
        .into_iter()
        .find(|unit| s.ends_with(unit))?;
    let digits = s.strip_suffix(unit)?.trim();
    if !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let number = digits.parse::<f64>().ok()?;
    let limit = match unit {
        "em" => 12.,
        "mm" => 40.,
        "cm" => 4.,
        "in" => 1.5,
        _ => 120.,
    };
    (number <= limit).then(|| format!("{}{unit}", super::jsclasses::decimal(number)))
}

// A braced caption can contain commas. Filenames and caption text are
// manuscript data and must never become fence options.
fn listing_options(mut options: &str) -> std::collections::BTreeMap<&str, &str> {
    let mut out = std::collections::BTreeMap::new();
    while !options.is_empty() {
        let Some((name, rest)) = options.split_once('=') else {
            break;
        };
        let (value, tail) =
            group(rest).unwrap_or_else(|| rest.split_once(',').unwrap_or((rest, "")));
        out.insert(name.trim(), value.trim());
        options = tail.trim_start().trim_start_matches(',').trim_start();
    }
    out
}
impl Document {
    pub(super) fn set_listing<'a>(&mut self, command: &str, text: &'a str) -> Option<&'a str> {
        if command != "lstset" {
            return None;
        }
        let (options, tail) = group(text)?;
        let defaults = std::sync::Arc::make_mut(&mut self.listing_defaults);
        for (key, value) in listing_options(options) {
            if matches!(
                key,
                "language"
                    | "frame"
                    | "numbers"
                    | "firstnumber"
                    | "backgroundcolor"
                    | "tabsize"
                    | "numberstyle"
                    | "numbersep"
                    | "xleftmargin"
            ) {
                defaults.remove(key);
                if value.len() <= 80 {
                    defaults.insert(key.to_owned(), value.to_owned());
                }
            }
        }
        Some(tail)
    }

    // The fence contains only the literal program. Keep its caption as
    // ordinary markup, with its own counter and a separately editable label.
    fn listing_caption(&mut self, options: &str, depth: usize) -> super::Result<()> {
        let attrs = listing_options(options);
        let Some(caption) = attrs.get("caption").filter(|c| !c.is_empty()) else {
            return Ok(());
        };
        let raw = self
            .macros
            .get("lstlistingname")
            .filter(|(n, s)| {
                *n == 0
                    && !s.contains(['\\', '{', '}', '$', '\n', '\r'])
                    && !s.is_empty()
                    && s.len() <= 96
            })
            .map_or("Listing", |p| p.1.as_str());
        let small = if self.layout.js.is_some() && self.caption_package.is_none() {
            "small=true, "
        } else {
            ""
        };
        let style = format!(r#"listing_caption({small}"{}")"#, quoted(raw, false));
        let mut name = "codecaption".to_owned();
        let mut n = 1;
        while self.local_styles.get(&name).is_some_and(|s| *s != style)
            || self.aliases.contains_key(&name)
            || self.stacks.values().any(|s| s == &name)
            || self.macros.contains_key(&name)
        {
            n += 1;
            name = format!("codecaption{n}");
        }
        self.local_styles.insert(name.clone(), style);
        let (label, inner, _) =
            super::floats::split(caption, "").unwrap_or_else(|| ("", caption.to_string(), ""));
        let key = attrs.get("label").copied().unwrap_or(label);
        let key = self.expanded_key(key).unwrap_or_else(|| key.to_string());
        let key = if key.contains(['\\', '{', '}', '\r', '\n']) {
            ""
        } else {
            key.as_str()
        };
        self.numbered_head("codecaption", &name, "texdoc-listing", key);
        self.render(inner.trim(), depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        Ok(())
    }

    fn listing(
        &mut self,
        source: &str,
        options: &str,
        path: Option<&str>,
        styled: bool,
        depth: usize,
    ) -> super::Result<bool> {
        let mut opts = listing_options(options);
        if styled {
            for (name, value) in self.listing_defaults.iter() {
                opts.entry(name.as_str()).or_insert(value.as_str());
            }
        }
        let integer = |key: &str| {
            opts.get(key)?
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0 && *n <= 10_000_000)
        };
        let first = integer("firstline").unwrap_or(1);
        let last = integer("lastline").unwrap_or(usize::MAX);
        if last < first
            || opts.contains_key("firstline") && integer("firstline").is_none()
            || opts.contains_key("lastline") && integer("lastline").is_none()
            || opts.contains_key("linerange")
        {
            return Ok(false);
        }
        let mut selected = source
            .lines()
            .skip(first - 1)
            .take(last - first + 1)
            .peekable();
        if selected.peek().is_none() {
            return Ok(false);
        }
        let language = opts
            .get("language")
            .copied()
            .or_else(|| path?.rsplit_once('.').map(|p| p.1))
            .filter(|s| {
                s.len() <= 32
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+-._".contains(&b))
            })
            .unwrap_or("text");
        let num = if opts.get("numbers") == Some(&"none") {
            None
        } else {
            integer("firstnumber").or_else(|| opts.get("numbers").is_some().then_some(first))
        };
        let mut block = format!("```listing {language}");
        // A listing split across two excerpts can have three sides on
        // each part. Preserve the open edge as well as the shared fill.
        if let Some(frame) = opts.get("frame").filter(|s| {
            matches!(
                **s,
                "single"
                    | "lines"
                    | "topline"
                    | "bottomline"
                    | "tlr"
                    | "blr"
                    | "lr"
                    | "tb"
                    | "t"
                    | "b"
                    | "l"
                    | "r"
                    | "tl"
                    | "tr"
                    | "bl"
                    | "br"
                    | "tbl"
                    | "tbr"
                    | "tblr"
            )
        }) {
            let _ = write!(block, " frame={frame}");
        }
        if let Some(shade) = opts
            .get("backgroundcolor")
            .and_then(|s| s.strip_prefix(r"\color{black!"))
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|n| (1..=100).contains(n))
        {
            let _ = write!(block, " shade={shade}");
        }
        if let Some(n) = num {
            block.push_str(&format!(" first={n}"));
            if opts
                .get("numberstyle")
                .is_some_and(|s| s.contains(r"\tiny"))
            {
                block.push_str(" numbers=tiny");
            }
            if let Some(gap) = opts.get("numbersep").and_then(|v| listing_length(v)) {
                if gap != "10pt" {
                    let _ = write!(block, " sep={gap}");
                }
            }
        }
        if let Some(left) = opts.get("xleftmargin").and_then(|v| listing_length(v)) {
            if !left.starts_with('0') || left.starts_with("0.") {
                let _ = write!(block, " indent={left}");
            }
        }
        // Keep the complete program. A listings empty-line limit only
        // affects the printed excerpt, including its displayed numbers.
        if let Some(raw) = opts.get("emptylines").copied() {
            let (prefix, digits) = raw.strip_prefix('*').map_or(("", raw), |rest| ("*", rest));
            if let Ok(n @ 0..=4096) = digits.parse::<u16>() {
                let _ = write!(block, " emptylines={prefix}{n}");
            }
        }
        // The code remains verbatim. Carry the stop only for excerpts
        // that need it, leaving ordinary fences free of unused settings.
        if let Some(stop) = integer("tabsize").filter(|&n| n <= 32 && n != 8) {
            if selected.clone().any(|line| line.contains('\t')) {
                let _ = write!(block, " tabsize={stop}");
            }
        }
        block.push('\n');
        for (n, line) in selected.enumerate() {
            // Respect quoted-block and manuscript boundaries even if the
            // input code itself includes a Markdown example or a control.
            if n >= 4096
                || line.contains(['\r', '\0', '\u{e000}', '\u{e001}'])
                || line.trim_start().starts_with("```")
                || line.len() > 16 * 1024
            {
                return Ok(false);
            }
            block.push_str(line);
            block.push('\n');
            if self.listing_bytes + block.len() > 2 * 1024 * 1024 {
                return Ok(false);
            }
        }
        block.push_str("```");
        self.listing_bytes += block.len();
        if styled {
            self.listing_caption(options, depth)?;
        }
        self.paragraph();
        self.emit(block);
        self.paragraph();
        Ok(true)
    }

    pub(super) fn input_listing(
        &mut self,
        path: &str,
        options: &str,
        depth: usize,
    ) -> super::Result<()> {
        if !self.listings.contains_key(path)
            && path.len() <= 1024
            && self.requested_listings.len() < 256
            && !path.contains(['\\', '{', '}', '#', '%'])
        {
            self.requested_listings.insert(path.to_owned());
        }
        let attrs = listing_options(options);
        let first = attrs.get("firstline").copied().unwrap_or("1");
        let last = attrs.get("lastline").copied().unwrap_or("end");
        let label = format!("{path} ({first}–{last})");
        if let Some(data) = self.listings.remove(path) {
            let copied = self.listing(&data, options, Some(path), true, depth);
            self.listings.insert(path.to_owned(), data);
            if copied? {
                self.notes.insert(format!("コードの引用元: {label}"));
                return Ok(());
            }
        }
        if let Some(caption) = attrs.get("caption") {
            self.paragraph();
            self.render(caption, depth + 1)?;
            self.paragraph();
        }
        self.paragraph();
        self.pending
            .push(format!("\\lstinputlisting[{options}]{{{path}}}"));
        if let Some(js) = self.layout.js.as_mut() {
            js.missing_listing_path(path);
        }
        self.emit(format!("\\code(\"{}\")", quoted(&label, false)));
        self.notes
            .insert(format!("コードの参照先・引用範囲を確認: {label}"));
        self.paragraph();
        Ok(())
    }
}

#[test]
fn missing_listing_enables_url_breaks_only_for_paths_wider_than_the_column() {
    let path = format!("data/{}/trial.py", "abc123".repeat(18));
    let read = |preamble: &str, source: &str| {
        let tex = format!("\\documentclass{{ltjsarticle}}\n{preamble}\n\\begin{{document}}\n{source}\n\\end{{document}}");
        let doc = Document::parse(&tex, false).unwrap();
        doc.layout.js.unwrap().writer(&serde_json::Value::Null)
    };
    let input = format!("\\lstinputlisting{{{path}}}");
    let twice = format!("{input}\n{input}");
    assert_eq!(read("", &twice).matches("xurl=true").count(), 1);
    assert_eq!(
        read(r"\usepackage{xurl}", &twice)
            .matches("xurl=true")
            .count(),
        1
    );
    assert!(!read("", r"\lstinputlisting{trial.py}").contains("xurl="));
    assert!(!read("", &format!("\\texttt{{{path}}}")).contains("xurl="));
}

#[test]
fn sized_literal_labels_preserve_their_typewriter_face_and_scope() {
    let mut doc = Document::default();
    doc.render(
        r"\texttt{\small sec:lemma\_01} regular \texttt{\footnotesize{}x--y}",
        0,
    )
    .unwrap();
    assert_eq!(
        doc.markers,
        [
            r#"\small[\code("sec:lemma_01")]"#,
            r#"\footnotesize[\code("x--y")]"#,
        ]
    );
    assert!(typewriter(r"\small x+\foo").is_none());
    assert!(typewriter(r"\smallcaps x").is_none());
}

#[test]
fn literal_quote_lines_preserve_code_but_never_hide_macros_or_math() {
    assert_eq!(
        literal_lines("path/to/\\\\\n  a\\_b--c").as_deref(),
        Some(r#"\code("path/to/")\newline()\code("a_b--c")"#)
    );
    for source in [
        r"p\\[2pt]q",
        r"p\\*q",
        r"p\\\emph{q}",
        r"p\\$x$",
        r"p\\",
        r"p{q}",
    ] {
        assert!(literal_lines(source).is_none(), "{source}");
    }
}

#[test]
fn literal_escapes_survive_a_second_import() {
    assert_eq!(
        typewriter(r"\small\{id\_1\}\% \#\&\$ \textasciitilde{}\textasciicircum{}\textbackslash{}-{}-file/\allowbreak{}path").as_deref(),
        Some(r#"\small[\code("{id_1}\u{25} #&\u{24} ~^\\--file/path")]"#)
    );
    for input in [r"x\unknown{}", "c{d}", "$x$", "x~y", r"trailing\", "x%y"] {
        assert!(typewriter(input).is_none(), "{input}");
    }
}

#[test]
fn only_ptex_prose_uses_japanese_dash_and_fraction_markers() {
    for (class, ptex) in [
        ("[uplatex]{jsarticle}", true),
        ("[uplatex]{jsbook}", true),
        ("[uplatex]{jsreport}", true),
        ("[uplatex]{amsart}", true),
        ("[uplatex]{bxjsarticle}", true),
        ("[xelatex]{bxjsarticle}", false),
        ("{ltjsarticle}", false),
        ("{article}", false),
        ("{amsart}", false),
    ] {
        let tex = format!(
            r"\documentclass{class}
\begin{{document}}
A–B and C--D, \textendash{{}} \verb|x–y| \url{{https://example.org/a–b}}
3½.1 and 3\textonehalf{{}}.1, \verb|x½y| \url{{https://example.org/a½b}}
\end{{document}}"
        );
        let doc = Document::parse(&tex, false).unwrap();
        let signs = doc.markers.iter().filter(|s| *s == r"\ja_dash;").count();
        assert_eq!(signs, usize::from(ptex), "{class} {:?}", doc.markers);
        let halves = doc.markers.iter().filter(|s| *s == r"\ja_half;").count();
        assert_eq!(halves, usize::from(ptex), "{class} {:?}", doc.markers);
        assert!(doc.text.contains("3½.1"), "{class} {}", doc.text);
        assert!(doc.markers.iter().any(|s| s.contains("x½y")));
        assert!(doc.markers.iter().any(|s| s.contains("a½b")));
        assert!(doc.text.contains("C–D"), "{class} {}", doc.text);
        assert!(doc.markers.iter().any(|s| s.contains("x–y")));
        assert!(doc.markers.iter().any(|s| s.contains("a–b")));
    }
}

#[test]
fn dashes_in_every_document_class_leave_urls_and_code_unchanged() {
    let mut d = Document::default();
    d.render(r"頁 10--20 A---B a-b \textendash{} X\textemdash{}Y ", 0)
        .unwrap();
    assert_eq!(d.text, "頁 10–20 A—B a-b – X—Y ");
    d.render(
        r"\verb|--raw| \texttt{a--b} \url{https://a.org/a--b} \nolinkurl{a--b} https://a.org/a--b",
        0,
    )
    .unwrap();
    assert_eq!(
        d.markers,
        [
            r#"\code("--raw")"#,
            r#"\code("a--b")"#,
            r#"\url("https://a.org/a--b")"#,
            r#"\code("a--b")"#,
            r#"\chars("https://a.org/a--b")"#,
        ]
    );
}

#[test]
fn only_a_line_initial_number_or_dash_can_start_a_yumark_list() {
    let mut d = Document::default();
    d.render("Page 10. A - B\n  12. Item\n- Another\n", 0)
        .unwrap();
    assert!(d.text.starts_with("Page 10. A - B\n"));
    assert_eq!(d.markers, [r#"\chars(".")"#, r#"\chars("-")"#]);
}

#[test]
fn text_quotes_do_not_escape_as_markdown_or_change_literal_tokens() {
    let mut d = Document::default();
    d.render(
        r"``Two words,'' \textquotedblleft{}more\textquotedblright{} \lq one\rq{} isn't two. ",
        0,
    )
    .unwrap();
    assert_eq!(d.text, "“Two words,” “more” ‘one’ isn't two. ");
    d.render(
        r"\verb|``foo''| \texttt{``foo''} \url{https://a.org/x''y} https://a.org/a''b",
        0,
    )
    .unwrap();
    assert_eq!(
        d.markers,
        [
            r#"\code("``foo''")"#,
            r#"\code("``foo''")"#,
            r#"\url("https://a.org/x''y")"#,
            r#"\chars("https://a.org/a''b")"#,
        ]
    );
}

#[test]
fn typewriter_labels_keep_their_breaks_without_changing_paths() {
    let mut d = Document::default();
    d.render(r"\texttt{sec:auxiliary-claim} \nolinkurl{sec:auxiliary-claim} \texttt{\small prior\_run/revision.tex} \texttt{prior\_run/\allowbreak{}revision.tex}", 0).unwrap();
    assert_eq!(
        d.markers,
        [
            r#"\typewriter("sec:auxiliary-claim")"#,
            r#"\code("sec:auxiliary-claim")"#,
            r#"\small[\typewriter("prior_run/revision.tex")]"#,
            r#"\code("prior_run/revision.tex")"#,
        ]
    );
}

#[test]
fn verbatim_identifiers_do_not_inherit_url_breaks() {
    let mut d = Document::default();
    d.render(
        r"\verb|spaceMap_preserves_distance| \nolinkurl{spaceMap_preserves_distance} \verb!a--b!",
        0,
    )
    .unwrap();
    assert_eq!(
        d.markers,
        [
            r#"\typewriter("spaceMap_preserves_distance")"#,
            r#"\code("spaceMap_preserves_distance")"#,
            r#"\code("a--b")"#,
        ]
    );
}

#[test]
fn identifiers_in_declared_url_commands_remain_breakable_code() {
    let mut d = Document::default();
    d.crossrefs
        .declaration("DeclareUrlCommand", r"\src{\urlstyle{tt}}")
        .unwrap();
    d.render(r"\src{LongName.derived_lemma_with_an_underscore} \path{papers/a-b/main_en.tex} \nolinkurl{a\_b}", 0).unwrap();
    assert_eq!(
        d.markers,
        [
            r#"\code("LongName.derived_lemma_with_an_underscore")"#,
            r#"\code("papers/a-b/main_en.tex")"#,
            r#"\code("a_b")"#,
        ]
    );
}

#[test]
fn preserve_code_as_data() {
    let mut d = Document::default();
    assert!(d.verbatim(r#"\verb|"\evil;$%|"#, 0).unwrap());
    assert_eq!(d.markers[0], r#"\code("\u{22}\\evil;\u{24}\u{25}")"#);
    assert!(d
        .verbatim("\\begin{verbatim}\n\\a\n  \\b\n\\end{verbatim}", 0)
        .unwrap());
    assert_eq!(d.markers[1], "```listing text\n\\a\n  \\b\n```");
    assert!(!d.verbatim(r"\verb!broken", 0).unwrap());
}
