//! A finite math notation rendered as text runs. No commands are evaluated.
use std::{iter::Peekable, str::Chars};

use super::normalize_text;

const MAX_MATH_BYTES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Script {
    Base,
    Super,
    Sub,
}

impl Script {
    pub(super) fn size(self, base: f64) -> f64 {
        match self {
            Self::Base => base,
            _ => ((base * 65.).round() / 100.).max(1.),
        }
    }

    // DrawingML stores offsets in thousandths of a percent of run size.
    pub(super) fn baseline(self) -> i32 {
        match self {
            Self::Base => 0,
            Self::Super => 50_000,
            Self::Sub => -27_000,
        }
    }
}

pub(super) struct Run {
    pub(super) text: String,
    pub(super) script: Script,
}

#[derive(Default)]
pub(super) struct Line {
    pub(super) runs: Vec<Run>,
    pub(super) width: f64,
}

impl Line {
    fn push(&mut self, script: Script, text: impl IntoIterator<Item = char>) {
        if let Some(last) = self.runs.last_mut().filter(|r| r.script == script) {
            last.text.extend(text);
        } else {
            self.runs.push(Run {
                text: text.into_iter().collect(),
                script,
            });
        }
    }
}

// An unsupported token or malformed script sends the whole item to literal wrapping.
pub(super) fn layout(
    text: &str,
    width: f64,
    size: f64,
    advance: fn(char) -> f64,
) -> Option<Vec<Line>> {
    if text.is_empty() || text.len() > MAX_MATH_BYTES {
        return None;
    }
    let normalized = normalize_text(text);
    let mut chars = normalized.chars().peekable();
    let mut lines = Vec::new();
    let mut line = Line::default();
    while chars.peek().is_some() {
        let base = atom(&mut chars)?;
        if base == '\n' {
            lines.push(std::mem::take(&mut line));
            continue;
        }
        let script = match chars.peek() {
            Some('^') => Script::Super,
            Some('_') => Script::Sub,
            _ => Script::Base,
        };
        let mut span = advance(base) * size;
        let suffix = if script != Script::Base {
            if base.is_whitespace() {
                return None;
            }
            chars.next();
            let suffix = script_text(&mut chars)?;
            span += suffix.chars().map(advance).sum::<f64>() * script.size(size);
            Some(suffix)
        } else {
            None
        };
        if line.width > 0. && span > 0. && line.width + span > width {
            lines.push(std::mem::take(&mut line));
        }
        line.width += span;
        line.push(Script::Base, [base]);
        if let Some(suffix) = suffix {
            line.push(script, suffix.chars());
        }
    }
    lines.push(line);
    Some(lines)
}

fn script_text(chars: &mut Peekable<Chars<'_>>) -> Option<String> {
    if chars.next_if_eq(&'{').is_none() {
        let ch = atom(chars)?;
        return (!ch.is_whitespace()).then(|| ch.to_string());
    }
    let mut text = String::new();
    while chars.next_if_eq(&'}').is_none() {
        let ch = atom(chars)?;
        if ch == '\n' {
            return None;
        }
        text.push(ch);
    }
    (!text.trim().is_empty()).then_some(text)
}

fn atom(chars: &mut Peekable<Chars<'_>>) -> Option<char> {
    match chars.next()? {
        '\\' => {
            let name: String =
                std::iter::from_fn(|| chars.next_if(char::is_ascii_alphabetic)).collect();
            while chars.next_if_eq(&' ').is_some() {}
            symbol(&name)
        }
        '^' | '_' | '{' | '}' | '$' | '#' | '%' | '&' | '~' => None,
        ch => Some(ch),
    }
}

fn symbol(name: &str) -> Option<char> {
    Some(match name {
        "alpha" => 'α',
        "beta" => 'β',
        "gamma" => 'γ',
        "delta" => 'δ',
        "epsilon" => 'ε',
        "zeta" => 'ζ',
        "eta" => 'η',
        "theta" => 'θ',
        "iota" => 'ι',
        "kappa" => 'κ',
        "lambda" => 'λ',
        "mu" => 'μ',
        "nu" => 'ν',
        "xi" => 'ξ',
        "pi" => 'π',
        "rho" => 'ρ',
        "sigma" => 'σ',
        "tau" => 'τ',
        "upsilon" => 'υ',
        "phi" => 'ϕ',
        "varphi" => 'φ',
        "chi" => 'χ',
        "psi" => 'ψ',
        "omega" => 'ω',
        "Gamma" => 'Γ',
        "Delta" => 'Δ',
        "Theta" => 'Θ',
        "Lambda" => 'Λ',
        "Xi" => 'Ξ',
        "Pi" => 'Π',
        "Sigma" => 'Σ',
        "Upsilon" => 'Υ',
        "Phi" => 'Φ',
        "Psi" => 'Ψ',
        "Omega" => 'Ω',
        "times" => '×',
        "div" => '÷',
        "cdot" => '⋅',
        "pm" => '±',
        "le" | "leq" => '≤',
        "ge" | "geq" => '≥',
        "ne" | "neq" => '≠',
        "approx" => '≈',
        "infty" => '∞',
        "sum" => '∑',
        "prod" => '∏',
        "int" => '∫',
        "partial" => '∂',
        "in" => '∈',
        "to" | "rightarrow" => '→',
        "leftarrow" => '←',
        _ => return None,
    })
}
