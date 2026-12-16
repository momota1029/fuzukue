//! Static MathML for the TeX subset used by legacy data-math targets.
//! Unknown input falls back to visible source. Never expand macros or copy URLs.
use super::{escape, Write};

pub(super) fn render(out: &mut String, text: &str, block: bool) -> std::fmt::Result {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let tex = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let source = escape(&tex);
    let Some(row) = (tex.len() <= 8192).then(|| parse(&tex)).flatten() else {
        return write!(
            out,
            r#"<code class="tex-source" title="未対応の数式。TeX 原文を表示">{source}</code>"#
        );
    };
    let display = if block { "block" } else { "inline" };
    write!(
        out,
        r#"<math display="{display}" title="{source}"><semantics>{row}<annotation encoding="application/x-tex">{source}</annotation></semantics></math>"#
    )
}

fn parse(tex: &str) -> Option<String> {
    for env in ["gathered", "aligned"] {
        if let Some(body) = tex.strip_prefix(&format!("\\begin{{{env}}}")) {
            return table(
                body.strip_suffix(&format!("\\end{{{env}}}"))?,
                env == "aligned",
                0,
            );
        }
    }
    Parser(tex).row(false, 0)
}

fn table(tex: &str, aligned: bool, depth: usize) -> Option<String> {
    let mut html = String::from("<mtable>");
    for (row, line) in tex.split(r"\\").enumerate() {
        // TeX accepts an optional spacing argument immediately after a row
        // separator. Keep literal bracketed expressions such as [x,y] intact.
        let line = if row > 0 {
            line.strip_prefix('[')
                .and_then(|s| s.split_once(']'))
                .filter(|(size, _)| {
                    ["pt", "em", "ex", "mm", "cm"].iter().any(|unit| {
                        size.strip_suffix(unit)
                            .and_then(|value| value.parse::<f64>().ok())
                            .is_some_and(f64::is_finite)
                    })
                })
                .map_or(line, |(_, rest)| rest)
        } else {
            line
        };
        html.push_str("<mtr>");
        for (index, cell) in line.split('&').enumerate() {
            if !aligned && index > 0 {
                return None;
            }
            let side = if !aligned {
                "center"
            } else if index % 2 == 0 {
                "right"
            } else {
                "left"
            };
            let body = Parser(cell).row(false, depth + 1)?;
            write!(html, r#"<mtd style="text-align:{side}">{body}</mtd>"#).ok()?;
        }
        html.push_str("</mtr>");
    }
    html.push_str("</mtable>");
    Some(html)
}

struct Parser<'a>(&'a str);

impl<'a> Parser<'a> {
    fn take(&mut self, prefix: &str) -> bool {
        if let Some(tail) = self.0.strip_prefix(prefix) {
            self.0 = tail;
            true
        } else {
            false
        }
    }

    fn char(&mut self) -> Option<char> {
        let ch = self.0.chars().next()?;
        self.0 = &self.0[ch.len_utf8()..];
        Some(ch)
    }

    fn group(&mut self) -> Option<&'a str> {
        self.0 = self.0.trim_start().strip_prefix('{')?;
        let mut nested = 0;
        for (i, ch) in self.0.char_indices() {
            match ch {
                '{' => nested += 1,
                '}' if nested == 0 => {
                    let body = &self.0[..i];
                    self.0 = &self.0[i + 1..];
                    return Some(body);
                }
                '}' => nested -= 1,
                _ => {}
            }
        }
        None
    }

    fn row(&mut self, grouped: bool, depth: usize) -> Option<String> {
        let mut html = String::from("<mrow>");
        loop {
            self.0 = self.0.trim_start();
            if self.0.is_empty() {
                if grouped {
                    return None;
                }
                break;
            }
            if grouped && self.take("}") {
                break;
            }
            let base = self.atom(depth)?;
            let mut sub = None;
            let mut sup = None;
            loop {
                self.0 = self.0.trim_start();
                if sub.is_none() && self.take("_") {
                    sub = Some(self.atom(depth)?);
                } else if sup.is_none() && self.take("^") {
                    sup = Some(self.atom(depth)?);
                } else if sup.is_none() && self.take("'") {
                    let mut primes = "′".to_owned();
                    while self.take("'") {
                        primes.push('′');
                    }
                    sup = Some(format!("<mo>{primes}</mo>"));
                } else {
                    break;
                }
            }
            let under = base.starts_with("<munder>");
            let tag = match (&sub, &sup) {
                (Some(_), Some(_)) => "msubsup",
                (Some(_), None) if under => "munder",
                (Some(_), None) => "msub",
                (None, Some(_)) => "msup",
                _ => {
                    html.push_str(&base);
                    continue;
                }
            };
            write!(
                html,
                "<{tag}>{base}{}{}</{tag}>",
                sub.unwrap_or_default(),
                sup.unwrap_or_default()
            )
            .ok()?;
        }
        html.push_str("</mrow>");
        Some(html)
    }

    fn atom(&mut self, depth: usize) -> Option<String> {
        if depth > 32 {
            return None;
        }
        self.0 = self.0.trim_start();
        match self.char()? {
            '{' => self.row(true, depth + 1),
            '\\' => self.command(depth + 1),
            '}' | '^' | '_' | '%' | '$' | '#' | '&' => None,
            c if c.is_ascii_digit() => Some(format!("<mn>{c}</mn>")),
            c if c.is_alphabetic() => Some(format!("<mi>{c}</mi>")),
            '-' => Some("<mo>−</mo>".into()),
            c => Some(format!("<mo>{}</mo>", escape(&c.to_string()))),
        }
    }

    fn command(&mut self, depth: usize) -> Option<String> {
        let n = self.0.bytes().take_while(u8::is_ascii_alphabetic).count();
        let n = if n == 0 {
            self.0.chars().next()?.len_utf8()
        } else {
            n
        };
        let (cmd, tail) = self.0.split_at(n);
        self.0 = tail;
        let symbol = match cmd {
            "frac" | "dfrac" | "tfrac" => {
                return Some(format!(
                    "<mfrac>{}{}</mfrac>",
                    self.atom(depth)?,
                    self.atom(depth)?
                ))
            }
            "sqrt" => {
                if self.take("[") {
                    let (root, rest) = self.0.split_once(']')?;
                    self.0 = rest;
                    return Some(format!(
                        "<mroot>{}{}</mroot>",
                        self.atom(depth)?,
                        Parser(root).row(false, depth)?
                    ));
                }
                return Some(format!("<msqrt>{}</msqrt>", self.atom(depth)?));
            }
            "text" | "operatorname" => {
                let body = self.group()?;
                if body.contains(['\\', '{']) {
                    return None;
                }
                let tag = if cmd == "text" { "mtext" } else { "mo" };
                return Some(format!("<{tag}>{}</{tag}>", escape(body)));
            }
            "textcolor" => {
                let rgb = self.group()?.strip_prefix('#')?;
                if rgb.len() != 6 || !rgb.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                return Some(format!(
                    r##"<mrow style="color:#{rgb}">{}</mrow>"##,
                    self.atom(depth)?
                ));
            }
            "mathbb" | "mathrm" | "mathbf" | "mathsf" => {
                self.0 = self.0.trim_start();
                let original = self.0;
                let word = if original.starts_with('{') {
                    self.group()?
                } else {
                    self.char()?;
                    &original[..original.len() - self.0.len()]
                };
                if word.is_empty() || !word.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return None;
                }
                if cmd == "mathbb" {
                    let value = match word {
                        "R" => "ℝ",
                        "N" => "ℕ",
                        "Z" => "ℤ",
                        "C" => "ℂ",
                        "Q" => "ℚ",
                        "P" => "ℙ",
                        _ => return None,
                    };
                    return Some(format!("<mi>{value}</mi>"));
                }
                let style = match cmd {
                    "mathsf" => "font-family:sans-serif",
                    "mathbf" => "font-weight:bold",
                    _ => "font-style:normal",
                };
                return Some(format!(
                    r#"<mi mathvariant="normal" style="{style}">{word}</mi>"#
                ));
            }
            "substack" => return table(self.group()?, false, depth),
            "bar" | "hat" | "vec" | "overline" => {
                let mark = match cmd {
                    "hat" => "^",
                    "vec" => "→",
                    _ => "¯",
                };
                return Some(format!(
                    "<mover>{}<mo>{mark}</mo></mover>",
                    self.atom(depth)?
                ));
            }
            "underbrace" => {
                return Some(format!("<munder>{}<mo>⏟</mo></munder>", self.atom(depth)?))
            }
            "left" | "right" | "big" | "bigl" | "bigr" | "Big" | "textstyle" | "displaystyle" => {
                return self.atom(depth)
            }
            "quad" | "qquad" | " " | "," | ";" | "!" | ":" => {
                let width = match cmd {
                    "quad" => "1em",
                    "qquad" => "2em",
                    "!" => "0em",
                    "," => "0.167em",
                    _ => "0.28em",
                };
                return Some(format!(r#"<mspace width="{width}"></mspace>"#));
            }
            "min" | "max" | "exp" | "sin" | "cos" | "tan" | "log" | "ln" | "lim" | "det" => cmd,
            "sum" => "∑",
            "prod" => "∏",
            "int" => "∫",
            "infty" => "∞",
            "partial" => "∂",
            "nabla" => "∇",
            "in" => "∈",
            "notin" => "∉",
            "subset" => "⊂",
            "subseteq" => "⊆",
            "cup" => "∪",
            "cap" => "∩",
            "times" => "×",
            "cdot" => "⋅",
            "pm" => "±",
            "circ" => "∘",
            "le" | "leq" => "≤",
            "ge" | "geq" => "≥",
            "ne" | "neq" => "≠",
            "succeq" => "⪰",
            "approx" => "≈",
            "sim" => "∼",
            "equiv" => "≡",
            "top" => "⊤",
            "mid" => "∣",
            "lVert" | "rVert" | "Vert" | "|" => "‖",
            "langle" => "⟨",
            "rangle" => "⟩",
            "ldots" | "dots" => "…",
            "cdots" => "⋯",
            "leadsto" => "⇝",
            "to" | "rightarrow" => "→",
            "mapsto" => "↦",
            "longmapsto" => "⟼",
            "Rightarrow" => "⇒",
            "Longrightarrow" => "⟹",
            "Leftrightarrow" => "⇔",
            "Longleftrightarrow" => "⟺",
            "forall" => "∀",
            "exists" => "∃",
            "{" | "}" | "%" | "_" => cmd,
            _ => {
                let greek = match cmd {
                    "alpha" => "α",
                    "beta" => "β",
                    "gamma" => "γ",
                    "delta" => "δ",
                    "epsilon" => "ϵ",
                    "varepsilon" => "ε",
                    "zeta" => "ζ",
                    "eta" => "η",
                    "theta" => "θ",
                    "iota" => "ι",
                    "kappa" => "κ",
                    "lambda" => "λ",
                    "mu" => "μ",
                    "nu" => "ν",
                    "xi" => "ξ",
                    "pi" => "π",
                    "rho" => "ρ",
                    "sigma" => "σ",
                    "tau" => "τ",
                    "upsilon" => "υ",
                    "phi" => "ϕ",
                    "varphi" => "φ",
                    "chi" => "χ",
                    "psi" => "ψ",
                    "omega" => "ω",
                    "Gamma" => "Γ",
                    "Delta" => "Δ",
                    "Theta" => "Θ",
                    "Lambda" => "Λ",
                    "Xi" => "Ξ",
                    "Pi" => "Π",
                    "Sigma" => "Σ",
                    "Upsilon" => "Υ",
                    "Phi" => "Φ",
                    "Psi" => "Ψ",
                    "Omega" => "Ω",
                    "ell" => "ℓ",
                    _ => return None,
                };
                return Some(format!("<mi>{greek}</mi>"));
            }
        };
        Some(format!("<mo>{symbol}</mo>"))
    }
}
