use crate::{SourceRange, Token, TokenKind};

pub(crate) struct Lexed {
    pub(crate) tokens: Vec<Token>,
    // Failed raw-environment probes can inspect several later tokens.
    raw_frontiers: Vec<(usize, usize)>,
}

impl Lexed {
    pub(crate) fn frontier(&self, consumed: usize, byte: usize, prior: usize) -> usize {
        let probes = self.raw_frontiers.partition_point(|(index, _)| *index <= consumed);
        let raw = if probes == 0 { prior } else { self.raw_frontiers[probes - 1].1 };
        raw.max(byte + 1)
    }
}

pub(crate) fn lex(source: &str, mut start: usize, through: usize, mut frontier: usize) -> Lexed {
    let mut tokens = Vec::new();
    let mut raw_frontiers = Vec::new();
    while start < through {
        let (kind, len) = next_token(&source[start..]);
        let end = start + len;
        if kind == TokenKind::ControlWord && &source[start..end] == "\\begin" {
            let rest = &source[end..];
            let name = environment_head(rest);
            frontier = frontier.max(end + rest.len() - name.len() + "{verbatim*}".len());
            raw_frontiers.push((tokens.len() + 1, frontier));
        }
        tokens.push(Token {
            kind,
            span: SourceRange::new(start, end),
        });
        start = end;
    }
    Lexed { tokens, raw_frontiers }
}

fn next_token(input: &str) -> (TokenKind, usize) {
    use TokenKind::*;

    let bytes = input.as_bytes();
    match bytes[0] {
        b' ' | b'\t' | 0x0c => (Space, run(bytes, |b| matches!(b, b' ' | b'\t' | 0x0c))),
        b'\r' if bytes.get(1) == Some(&b'\n') => (Newline, 2),
        b'\r' | b'\n' => (Newline, 1),
        b'%' => (Comment, line_len(input)),
        b'\\' => control(input),
        b'{' => (OpenBrace, 1),
        b'}' => (CloseBrace, 1),
        b'[' => (OpenBracket, 1),
        b']' => (CloseBracket, 1),
        b'$' => (Dollar, 1),
        b'*' => (Star, 1),
        b'^' if bytes.get(1) == Some(&b'^') => (OpaqueTail, input.len()),
        b'#' => (Parameter, 1 + usize::from(bytes.get(1).is_some_and(u8::is_ascii_digit))),
        _ => (
            Text,
            run(bytes, |b| {
                !matches!(
                    b,
                    b' ' | b'\t'
                        | 0x0c
                        | b'\r'
                        | b'\n'
                        | b'%'
                        | b'\\'
                        | b'{'
                        | b'}'
                        | b'['
                        | b']'
                        | b'$'
                        | b'*'
                        | b'^'
                        | b'#'
                )
            })
            .max(1),
        ),
    }
}

pub(crate) fn control(input: &str) -> (TokenKind, usize) {
    use TokenKind::*;

    let rest = &input[1..];
    let letters = run(rest.as_bytes(), |b| b.is_ascii_alphabetic());
    if letters == 0 {
        let len = if rest.starts_with("\r\n") {
            2
        } else {
            rest.chars().next().map_or(0, char::len_utf8)
        };
        return (ControlSymbol, 1 + len);
    }

    match &rest[..letters] {
        "verb" => verbatim(&rest[letters..], 1 + letters),
        "begin" => {
            raw_environment(&rest[letters..], 1 + letters).unwrap_or((ControlWord, 1 + letters))
        }
        "catcode" | "makeatletter" | "makeatother" | "ExplSyntaxOn" | "ExplSyntaxOff"
        | "endlinechar" | "escapechar" | "obeylines" | "obeyspaces" | "scantokens" | "csname"
        | "shortverb" | "MakeShortVerb" | "DeleteShortVerb" | "lstinline" | "mintinline"
        | "Verb" | "SaveVerb" | "input" | "include" | "usepackage" | "documentclass" | "let" | "futurelet" | "begingroup" | "endgroup" | "bgroup"
        | "egroup" | "global" | "expandafter" | "endinput" => (OpaqueTail, input.len()),
        _ => (ControlWord, 1 + letters),
    }
}

fn verbatim(input: &str, prefix: usize) -> (TokenKind, usize) {
    let rest = input.strip_prefix('*').unwrap_or(input);
    if let Some(delimiter) = rest.chars().next().filter(|ch| !ch.is_whitespace()) {
        let width = delimiter.len_utf8();
        let body = &rest[width..];
        if let Some(end) = body.find([delimiter, '\r', '\n']) {
            if body[end..].starts_with(delimiter) {
                return (
                    TokenKind::Verbatim,
                    prefix + input.len() - rest.len() + width + end + width,
                );
            }
            return (
                TokenKind::UnclosedVerbatim,
                prefix + input.len() - body.len() + end,
            );
        }
        return (TokenKind::UnclosedVerbatim, prefix + input.len());
    }
    (TokenKind::UnclosedVerbatim, prefix + line_len(input))
}

fn environment_head(mut input: &str) -> &str {
    loop {
        input = input.trim_start_matches([' ', '\t', '\x0c', '\r', '\n']);
        if !input.starts_with('%') {
            return input;
        }
        input = &input[line_len(input)..];
    }
}

fn raw_environment(input: &str, prefix: usize) -> Option<(TokenKind, usize)> {
    let rest = environment_head(input);
    let body = rest
        .strip_prefix("{verbatim}")
        .map(|body| (body, "\\end{verbatim}"))
        .or_else(|| {
            rest.strip_prefix("{verbatim*}")
                .map(|body| (body, "\\end{verbatim*}"))
        });
    let (body, end_marker) = body?;
    match body.find(end_marker) {
        Some(end) => Some((
            TokenKind::RawEnvironment,
            prefix + input.len() - body.len() + end + end_marker.len(),
        )),
        None => Some((TokenKind::OpaqueTail, prefix + input.len())),
    }
}

fn run(bytes: &[u8], keep: impl Fn(u8) -> bool) -> usize {
    bytes.iter().take_while(|&&byte| keep(byte)).count()
}

fn line_len(input: &str) -> usize {
    input.find(['\r', '\n']).unwrap_or(input.len())
}
