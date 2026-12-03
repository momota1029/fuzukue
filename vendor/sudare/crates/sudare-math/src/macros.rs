//! User macros read from the document preamble, expanded only for layout.
//! Expansion output has no source order, so the parser wraps the whole call.
use crate::parser::Tok;
use std::{collections::HashMap, rc::Rc};
use sudare_core::{SourceRange, Token, TokenKind};

/// One macro: `arity` undelimited arguments, an optional first-argument default,
/// and either a replacement body or a paired-delimiter pair.
pub(crate) struct MacroDef<'a> {
    pub arity: usize,
    pub default: Option<Vec<Tok<'a>>>,
    pub body: Vec<Tok<'a>>,
    pub paired: Option<Paired<'a>>,
    pub first_argument: FirstArgument,
}

#[derive(Clone, Copy)]
pub(crate) enum FirstArgument {
    Verbatim,
    SetSeparator(&'static str),
    DifferentialOrder,
}

pub(crate) struct Paired<'a> {
    pub left: Vec<Tok<'a>>,
    pub right: Vec<Tok<'a>>,
    /// Physics commands stretch by default and take their size without brackets.
    pub automatic: bool,
}
pub(crate) type Macros<'a> = HashMap<&'a str, Rc<MacroDef<'a>>>;

/// Split a built-in macro body into tokens that own no source bytes.
fn tokenize(body: &'static str) -> Vec<Tok<'static>> {
    let span = SourceRange::new(0, 0);
    let mut out = vec![];
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '\\' => {
                let word = rest[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic() || *c == '@')
                    .count();
                1 + if word > 0 {
                    word
                } else {
                    rest[1..].chars().next().map_or(0, char::len_utf8)
                }
            }
            '#' => 2,
            c => c.len_utf8(),
        };
        out.push(Tok {
            span,
            trivia: false,
            text: &rest[..len],
        });
        rest = &rest[len..];
    }
    out
}

/// Package commands implemented as expansions. Document definitions take precedence.
pub(crate) fn builtins<'a>() -> Macros<'a> {
    let plain = |arity, body| MacroDef {
        arity,
        default: None,
        body: tokenize(body),
        paired: None,
        first_argument: FirstArgument::Verbatim,
    };
    let set = |body, separator| {
        Rc::new(MacroDef {
            first_argument: FirstArgument::SetSeparator(separator),
            ..plain(1, body)
        })
    };
    let paired = |left, right| {
        Rc::new(MacroDef {
            paired: Some(Paired {
                left: tokenize(left),
                right: tokenize(right),
                automatic: true,
            }),
            ..plain(1, "")
        })
    };
    let abs = paired("\\lvert", "\\rvert");
    let differential = Rc::new(MacroDef {
        default: Some(vec![]),
        first_argument: FirstArgument::DifferentialOrder,
        ..plain(1, "\\mathrm{d}#1")
    });
    HashMap::from([
        ("\\bmod", Rc::new(plain(0, "\\mathbin{\\mathrm{mod}}"))),
        ("\\mod", Rc::new(plain(1, "\\quad\\mathrm{mod}\\ #1"))),
        ("\\pmod", Rc::new(plain(1, "\\quad(\\mathrm{mod}\\ #1)"))),
        ("\\pod", Rc::new(plain(1, "\\quad(#1)"))),
        (
            "\\set",
            set("\\mathinner{\\lbrace\\,#1\\,\\rbrace}", "\\mid"),
        ),
        ("\\Set", set("\\left\\{\\:#1\\:\\right\\}", "\\middle")),
        ("\\bra", Rc::new(plain(1, "\\mathinner{\\langle{#1}|}"))),
        ("\\ket", Rc::new(plain(1, "\\mathinner{|{#1}\\rangle}"))),
        (
            "\\braket",
            Rc::new(plain(1, "\\mathinner{\\langle{#1}\\rangle}")),
        ),
        ("\\Bra", Rc::new(plain(1, "\\left\\langle#1\\right|"))),
        ("\\Ket", Rc::new(plain(1, "\\left|#1\\right\\rangle"))),
        ("\\abs", Rc::clone(&abs)),
        ("\\absolutevalue", abs),
        ("\\norm", paired("\\lVert", "\\rVert")),
        ("\\dd", Rc::clone(&differential)),
        ("\\differential", differential),
        ("\\ensuremath", Rc::new(plain(1, "#1"))),
        ("\\xspace", Rc::new(plain(0, ""))),
        (
            "\\varprojlim",
            Rc::new(plain(
                0,
                "\\operatorname*{\\underset{\\leftarrow}{\\mathrm{lim}}}",
            )),
        ),
        (
            "\\varinjlim",
            Rc::new(plain(
                0,
                "\\operatorname*{\\underset{\\rightarrow}{\\mathrm{lim}}}",
            )),
        ),
        ("\\llcorner", Rc::new(plain(0, "\\@llcorner"))),
        ("\\lrcorner", Rc::new(plain(0, "\\@lrcorner"))),
        ("\\ulcorner", Rc::new(plain(0, "\\@ulcorner"))),
        ("\\urcorner", Rc::new(plain(0, "\\@urcorner"))),
    ])
}

/// Source tokens clipped to `range`, with text tokens split at character boundaries.
pub(crate) fn split<'a>(source: &'a str, tokens: &[Token], range: SourceRange) -> Vec<Tok<'a>> {
    let mut out = Vec::new();
    for token in tokens {
        let start = token.span.start.max(range.start);
        let end = token.span.end.min(range.end);
        if start >= end {
            continue;
        }
        let span = SourceRange::new(start, end);
        let value = span.slice(source).unwrap();
        if token.kind == TokenKind::Text {
            for (offset, c) in value.char_indices() {
                let s = start + offset;
                let span = SourceRange::new(s, s + c.len_utf8());
                out.push(Tok {
                    span,
                    trivia: false,
                    text: span.slice(source).unwrap(),
                });
            }
        } else {
            out.push(Tok {
                span,
                trivia: matches!(
                    token.kind,
                    TokenKind::Space | TokenKind::Newline | TokenKind::Comment
                ),
                text: value,
            });
        }
    }
    out
}

struct Reader<'a, 't> {
    source: &'a str,
    tokens: &'t [Token],
}
impl<'a> Reader<'a, '_> {
    fn text(&self, i: usize) -> &'a str {
        self.tokens[i].span.slice(self.source).unwrap_or("")
    }
    fn kind(&self, i: usize) -> Option<TokenKind> {
        self.tokens.get(i).map(|t| t.kind)
    }
    fn skip(&self, mut i: usize) -> usize {
        while self.kind(i).is_some_and(|k| {
            matches!(
                k,
                TokenKind::Space | TokenKind::Newline | TokenKind::Comment
            )
        }) {
            i += 1;
        }
        i
    }
    /// Find a closing brace or bracket, protecting brackets inside braced groups.
    fn close(&self, open: usize) -> Option<usize> {
        use TokenKind::*;
        let bracket = self.kind(open)? == OpenBracket;
        let mut braces = usize::from(!bracket);
        for i in open + 1..self.tokens.len() {
            match self.tokens[i].kind {
                OpenBrace => braces += 1,
                CloseBrace => {
                    braces = braces.checked_sub(1)?;
                    if !bracket && braces == 0 {
                        return Some(i);
                    }
                }
                CloseBracket if bracket && braces == 0 => return Some(i),
                OpaqueTail => return None,
                _ => {}
            }
        }
        None
    }
    fn group(&self, i: usize) -> Option<(Vec<Tok<'a>>, usize)> {
        let open = self.skip(i);
        if self.kind(open) != Some(TokenKind::OpenBrace) {
            return None;
        }
        let close = self.close(open)?;
        let range = SourceRange::new(self.tokens[open].span.end, self.tokens[close].span.start);
        Some((split(self.source, self.tokens, range), close + 1))
    }
    /// `\name` or `{\name}`.
    fn name(&self, i: usize) -> Option<(&'a str, usize)> {
        let i = self.skip(i);
        match self.kind(i)? {
            TokenKind::ControlWord => Some((self.text(i), i + 1)),
            TokenKind::OpenBrace => {
                let name = self.skip(i + 1);
                let end = self.skip(name + 1);
                (self.kind(name) == Some(TokenKind::ControlWord)
                    && self.kind(end) == Some(TokenKind::CloseBrace))
                .then(|| (self.text(name), end + 1))
            }
            _ => None,
        }
    }
}

/// Top-level definitions that end at or before `before`, later ones overriding.
pub(crate) fn collect<'a>(source: &'a str, tokens: &[Token], before: usize) -> Macros<'a> {
    let r = Reader { source, tokens };
    let mut macros = Macros::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() && tokens[i].span.end <= before {
        match tokens[i].kind {
            TokenKind::OpenBrace => depth += 1,
            TokenKind::CloseBrace => depth = depth.saturating_sub(1),
            TokenKind::ControlWord if depth == 0 => {
                if let Some((name, def, end)) = definition(&r, i) {
                    if tokens[end - 1].span.end <= before {
                        macros.insert(name, Rc::new(def));
                    }
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    macros
}

fn synthetic<'a>(span: SourceRange, text: &'static str) -> Tok<'a> {
    Tok {
        span,
        trivia: false,
        text,
    }
}

fn definition<'a>(r: &Reader<'a, '_>, i: usize) -> Option<(&'a str, MacroDef<'a>, usize)> {
    let command = r.text(i);
    if !matches!(
        command,
        "\\newcommand"
            | "\\renewcommand"
            | "\\providecommand"
            | "\\def"
            | "\\gdef"
            | "\\DeclareMathOperator"
            | "\\DeclarePairedDelimiter"
    ) {
        return None;
    }
    let mut next = r.skip(i + 1);
    let star = r.kind(next) == Some(TokenKind::Star);
    if star {
        next += 1;
    }
    let (name, mut next) = r.name(next)?;
    if matches!(
        name,
        "\\begin"
            | "\\end"
            | "\\left"
            | "\\right"
            | "\\label"
            | "\\tag"
            | "\\text"
            | "\\newcommand"
            | "\\renewcommand"
            | "\\def"
    ) {
        return None;
    }
    let plain = |arity, default, body| MacroDef {
        arity,
        default,
        body,
        paired: None,
        first_argument: FirstArgument::Verbatim,
    };
    match command {
        "\\newcommand" | "\\renewcommand" | "\\providecommand" => {
            let mut arity = 0;
            let mut default = None;
            let mut at = r.skip(next);
            if r.kind(at) == Some(TokenKind::OpenBracket) {
                let close = r.close(at)?;
                let digit = r.skip(at + 1);
                if digit >= close || r.skip(digit + 1) != close {
                    return None;
                }
                arity = r.text(digit).parse::<usize>().ok().filter(|n| *n <= 9)?;
                at = r.skip(close + 1);
                if r.kind(at) == Some(TokenKind::OpenBracket) {
                    let close = r.close(at)?;
                    let range = SourceRange::new(r.tokens[at].span.end, r.tokens[close].span.start);
                    default = Some(split(r.source, r.tokens, range));
                    if arity == 0 {
                        return None;
                    }
                    at = r.skip(close + 1);
                }
            }
            let (body, end) = r.group(at)?;
            Some((name, plain(arity, default, body), end))
        }
        "\\def" | "\\gdef" => {
            let mut arity = 0;
            next = r.skip(next);
            while r.kind(next) == Some(TokenKind::Parameter) {
                if r.text(next) != format!("#{}", arity + 1) {
                    return None;
                }
                arity += 1;
                next += 1;
            }
            if arity > 9 {
                return None;
            }
            let (body, end) = r.group(next)?;
            Some((name, plain(arity, None, body), end))
        }
        "\\DeclareMathOperator" => {
            let (text, end) = r.group(next)?;
            let at = r.tokens[i].span;
            let mut body = vec![synthetic(at, "\\operatorname")];
            if star {
                body.push(synthetic(at, "*"));
            }
            body.push(synthetic(at, "{"));
            body.extend(text);
            body.push(synthetic(at, "}"));
            Some((name, plain(0, None, body), end))
        }
        _ => {
            if star {
                return None;
            }
            let (left, after_left) = r.group(next)?;
            let (right, end) = r.group(after_left)?;
            Some((
                name,
                MacroDef {
                    arity: 1,
                    default: None,
                    body: vec![],
                    paired: Some(Paired {
                        left,
                        right,
                        automatic: false,
                    }),
                    first_argument: FirstArgument::Verbatim,
                },
                end,
            ))
        }
    }
}
