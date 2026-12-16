//! Deliberately literal. Never expand TeX, follow input paths, or copy
//! unrecognized tokens to output, even as comments.
use super::{Content, Deck, Element, Origin, Publication, Rect, Slide};
use anyhow::{ensure, Result};
use std::fmt::Write;

pub(crate) fn is_beamer(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(rest) = code(line).strip_prefix(r"\documentclass") else {
            return false;
        };
        let rest = rest.trim();
        let class = if rest.starts_with('[') {
            rest.split_once(']').map_or("", |(_, s)| s.trim())
        } else {
            rest
        };
        class == "{beamer}"
    })
}

fn code(line: &str) -> &str {
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if c == '%' && !escaped {
            return line[..i].trim();
        }
        escaped = c == '\\' && !escaped;
    }
    line.trim()
}

fn plain(mut s: &str) -> Option<String> {
    let mut out = String::new();
    while !s.is_empty() {
        if s.starts_with('\\') {
            let &(literal, ch) = ESCAPES.iter().find(|(esc, _)| s.starts_with(esc))?;
            out.push(ch);
            s = &s[literal.len()..];
        } else {
            let c = s.chars().next()?;
            if matches!(c, '{' | '}' | '#' | '^') {
                return None;
            }
            out.push(c);
            s = &s[c.len_utf8()..];
        }
    }
    Some(out)
}

fn group(s: &str) -> Option<String> {
    plain(s.trim().strip_prefix('{')?.strip_suffix('}')?)
}

// Unsupported environments and multiline arguments (especially notes) are
// opaque. If the boundary is ambiguous, stop extracting that frame.
fn frame(body: &[&str], number: usize, title: &str) -> Slide {
    let mut items = Vec::new();
    let mut heading = group(title);
    let mut lines = Vec::new();
    let mut skip: Vec<&str> = Vec::new();
    let mut hidden = 0usize;
    for &s in body {
        let mut depth = hidden;
        let mut escaped = false;
        for c in s.chars() {
            if !escaped {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        if let Some(n) = depth.checked_sub(1) {
                            depth = n;
                        } else {
                            return Slide {
                                origin: Origin::Frame(number),
                                ..Slide::blank()
                            };
                        }
                    }
                    _ => {}
                }
            }
            escaped = c == '\\' && !escaped;
        }
        let opaque = hidden != 0 || depth != 0;
        hidden = depth;
        if opaque {
            continue;
        }
        if s.starts_with(r"\note") && !s.contains('{') {
            break;
        }
        if s.is_empty() {
            continue;
        }
        if let Some(env) = s
            .strip_prefix(r"\begin{")
            .and_then(|s| s.split_once('}'))
            .map(|(e, _)| e)
        {
            if !skip.is_empty()
                || !matches!(
                    env,
                    "columns"
                        | "column"
                        | "itemize"
                        | "enumerate"
                        | "block"
                        | "exampleblock"
                        | "alertblock"
                        | "textblock*"
                )
            {
                skip.push(env);
            }
            continue;
        }
        if let Some(env) = s.strip_prefix(r"\end{").and_then(|s| s.strip_suffix('}')) {
            if skip.last() == Some(&env) {
                skip.pop();
            }
            continue;
        }
        if !skip.is_empty() {
            continue;
        }
        if let Some(t) = s.strip_prefix(r"\frametitle") {
            heading = group(t);
            continue;
        }
        if let Some(t) = s.strip_prefix(r"\cite").and_then(group) {
            items.push(Element::new(Content::Citation(t)));
            continue;
        }
        let s = if let Some(t) = s.strip_prefix(r"\item") {
            if t.starts_with('<') {
                t.split_once('>').map_or("", |(_, s)| s.trim())
            } else if t.starts_with(char::is_whitespace) {
                t.trim()
            } else {
                continue;
            }
        } else {
            s
        };
        if let Some(text) = plain(s).filter(|s| !s.is_empty()) {
            lines.push(text);
        }
    }
    if let Some(text) = heading {
        items.push(Element {
            rect: Rect::new(48, 30, 864, 60),
            content: Content::Text(text),
        });
    }
    if !lines.is_empty() {
        items.push(Element {
            rect: Rect::new(48, 108, 864, 350),
            content: Content::Text(lines.join("\n")),
        });
    }
    Slide {
        origin: Origin::Frame(number),
        background: None,
        items,
    }
}

impl Deck {
    pub fn import_beamer(&mut self, text: &str) -> Result<()> {
        ensure!(is_beamer(text), "expected Beamer");
        let lines: Vec<_> = text.lines().map(code).collect();
        let mut start = None;
        let mut slides = Vec::new();
        let mut document = false;
        for (i, &line) in lines.iter().enumerate() {
            if line == r"\begin{document}" {
                document = true;
            }
            if line == r"\end{document}" {
                break;
            }
            if !document {
                continue;
            }
            if let Some(t) = line.strip_prefix(r"\begin{frame}") {
                ensure!(start.is_none(), "nested frames");
                start = Some((i + 1, t));
            } else if line == r"\end{frame}" {
                if let Some((first, title)) = start.take() {
                    slides.push(frame(&lines[first..i], slides.len() + 1, title));
                }
            }
        }
        ensure!(
            !slides.is_empty() && start.is_none(),
            "unsupported frame structure"
        );
        self.manuscript = Some(text.into());
        self.slides.extend(slides);
        Ok(())
    }
}

const ESCAPES: &[(&str, char)] = &[
    (r"\textbackslash{}", '\\'),
    (r"\{", '{'),
    (r"\}", '}'),
    (r"\%", '%'),
    (r"\&", '&'),
    (r"\#", '#'),
    (r"\$", '$'),
    (r"\_", '_'),
    (r"\textasciitilde{}", '~'),
    (r"\textasciicircum{}", '^'),
];

fn escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars().filter(|c| !c.is_control()) {
        if let Some((esc, _)) = ESCAPES.iter().find(|(_, c)| *c == ch) {
            out.push_str(esc);
        } else {
            out.push(ch);
        }
    }
    out
}

type Assets = Vec<(String, Vec<u8>)>;

impl Publication {
    pub(super) fn beamer(&self) -> Result<(String, Assets)> {
        let mut out = String::from(
            r"% LuaLaTeX
\documentclass[aspectratio=169]{beamer}
\usepackage{luatexja}
\usepackage[absolute,overlay]{textpos}
\setbeamertemplate{navigation symbols}{}
\setlength{\parindent}{0pt}
\begin{document}
",
        );
        let mut assets = Vec::new();
        for page in &self.0 {
            out.push_str("\\begin{frame}[plain]\n");
            for el in page.layers() {
                let Rect { x, y, w, h } = el.rect;
                let (x, y, w, h) = (x as f32 / 6., y as f32 / 6., w as f32 / 6., h as f32 / 6.);
                writeln!(out, r"\begin{{textblock*}}{{{w:.3}mm}}({x:.3}mm,{y:.3}mm)")?;
                match &el.content {
                    Content::Image(pic) => {
                        let name = format!("image-{}.png", assets.len() + 1);
                        writeln!(
                            out,
                            r"\includegraphics[width={w:.3}mm,height={h:.3}mm]{{{name}}}"
                        )?;
                        assets.push((name, pic.bytes()?));
                    }
                    Content::Box { filled: true } => {
                        writeln!(out, r"\color[HTML]{{B7DCF8}}\rule{{{w:.3}mm}}{{{h:.3}mm}}")?
                    }
                    Content::Box { filled: false } => writeln!(
                        out,
                        r"\setlength{{\fboxsep}}{{0pt}}\color[HTML]{{28669B}}\fbox{{\rule{{0pt}}{{{h:.3}mm}}\rule{{{w:.3}mm}}{{0pt}}}}"
                    )?,
                    _ => {
                        let size = el.size() as f32 * 72.27 / 152.4;
                        writeln!(
                            out,
                            r"\fontsize{{{size:.2}}}{{{:.2}}}\selectfont\raggedright",
                            size * 1.25
                        )?;
                        for line in el.lines() {
                            writeln!(out, "{}\n\\par", escape(&line))?;
                        }
                    }
                }
                out.push_str("\\end{textblock*}\n");
            }
            out.push_str("\\end{frame}\n");
        }
        out.push_str("\\end{document}\n");
        Ok((out, assets))
    }
}
