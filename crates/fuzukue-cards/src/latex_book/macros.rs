//! Literal definitions shared by deck preambles and manuscript source cards.

use std::ops::Range;
use std::sync::LazyLock;

use fuzukue_proto::{MathMacro, MathMacroParameter as Parameter};
use regex::Regex;

use super::{input_name, scan};

pub enum MacroEvent<'a> {
    Definition {
        range: Range<usize>,
        name: &'a str,
        definition: Option<MathMacro>,
        provide: bool,
    },
    Dependency {
        command: Range<usize>,
        end: usize,
        name: &'a str,
        extension: &'static str,
    },
}

pub fn macro_events(tex: &str) -> impl Iterator<Item = MacroEvent<'_>> {
    let mut tokens = scan::tokens(tex);
    let mut events = Vec::new().into_iter();
    let mut consumed = 0;
    let mut depth: usize = 0;
    std::iter::from_fn(move || loop {
        if let Some(event) = events.next() {
            return Some(event);
        }
        let token = tokens.next()?;
        if token.start < consumed {
            continue;
        }
        let command = &tex[token.clone()];
        match command {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            _ if depth != 0 => {}
            "\\input" | "\\include" => {
                if let Some((name, end)) = input_name(tex, token.end, command) {
                    consumed = end;
                    return Some(MacroEvent::Dependency { command: token, end, name, extension: "tex" });
                }
            }
            "\\usepackage" | "\\RequirePackage" | "\\RequirePackageWithOptions" => {
                let start = scan::optional(tex, token.end);
                if let Some((names, end)) = scan::argument(tex, start, '{', '}') {
                    consumed = end;
                    events = names.split(',').map(str::trim).filter(|name| !name.is_empty())
                        .map(|name| MacroEvent::Dependency { command: token.clone(), end, name, extension: "sty" })
                        .collect::<Vec<_>>().into_iter();
                }
            }
            "\\end" if scan::argument(tex, token.end, '{', '}')
                .is_some_and(|(name, _)| name == "document") => return None,
            "\\endinput" => return None,
            _ => {
                if let Some((event, end)) = definition(tex, command, token) {
                    consumed = end;
                    return Some(event);
                }
            }
        }
    })
}

fn name(tex: &str, start: usize) -> Option<(&str, usize)> {
    let start = scan::whitespace(tex, start);
    if let Some((group, end)) = scan::argument(tex, start, '{', '}') {
        let command = group.trim().strip_prefix('\\')?;
        return (!command.is_empty() && command.bytes().all(control_letter)).then_some((command, end));
    }
    let tail = tex[start..].strip_prefix('\\')?;
    let len = tail.bytes().take_while(|&byte| control_letter(byte)).count();
    (len != 0).then_some((&tail[..len], start + 1 + len))
}

fn control_letter(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'@'
}

fn definition<'a>(
    tex: &'a str, command: &str, token: Range<usize>,
) -> Option<(MacroEvent<'a>, usize)> {
    let start = token.end;
    let start = match command {
        "\\newcommand" | "\\renewcommand" | "\\providecommand" | "\\DeclareMathOperator"
        | "\\DeclarePairedDelimiter" | "\\NewDocumentCommand" | "\\RenewDocumentCommand"
        | "\\ProvideDocumentCommand" | "\\DeclareDocumentCommand" => scan::starred(tex, start),
        "\\def" | "\\gdef" => start,
        _ => return None,
    };
    let (name, end) = name(tex, start)?;
    let mut cursor = end;
    let mut count = 0;
    let mut parameters = Vec::new();
    let mut supported = true;
    let body = match command {
        "\\def" | "\\gdef" => {
            let start = scan::whitespace(tex, cursor);
            let tail = &tex[start..];
            let body = scan::tokens(tail).find(|token| &tail[token.clone()] == "{")?.start + start;
            let spec = strip_comments(&tex[start..body]);
            for (index, pair) in spec.as_bytes().chunks(2).enumerate() {
                if index == 9 || pair != [b'#', b'1' + index as u8] {
                    supported = false;
                    break;
                }
                count += 1;
            }
            cursor = body;
            group(tex, &mut cursor, '{', '}')?
        }
        "\\DeclareMathOperator" => {
            let operator = group(tex, &mut cursor, '{', '}')?;
            let star = if tex[..start].ends_with('*') { "*" } else { "" };
            format!("\\operatorname{star}{{{operator}}}")
        }
        "\\DeclarePairedDelimiter" => {
            let left = group(tex, &mut cursor, '{', '}')?;
            let right = group(tex, &mut cursor, '{', '}')?;
            parameters = vec![Parameter::Star, Parameter::Optional(Some(String::new())), Parameter::Required];
            format!(r"\IfBooleanTF{{#1}}{{\left{left}#3\right{right}}}{{#2{left}#3#2{right}}}")
        }
        "\\NewDocumentCommand" | "\\RenewDocumentCommand" | "\\ProvideDocumentCommand"
        | "\\DeclareDocumentCommand" => {
            let spec = group(tex, &mut cursor, '{', '}')?;
            match document_parameters(&spec) {
                Some(args) => parameters = args,
                None => supported = false,
            }
            group(tex, &mut cursor, '{', '}')?
        }
        _ => {
            if let Some(number) = group(tex, &mut cursor, '[', ']') {
                supported = number.trim().parse::<u8>().is_ok_and(|n| {
                    count = n;
                    n <= 9
                });
                if let Some(default) = group(tex, &mut cursor, '[', ']') {
                    supported &= (1..=9).contains(&count);
                    if supported {
                        parameters.push(Parameter::Optional(Some(default)));
                        parameters.resize(count.into(), Parameter::Required);
                    }
                }
            }
            group(tex, &mut cursor, '{', '}')?
        }
    };
    if !parameters.is_empty() {
        count = parameters.len() as u8;
    }
    let provide = matches!(command, "\\providecommand" | "\\ProvideDocumentCommand");
    let definition = supported.then(|| MathMacro { name: name.into(), body, arguments: count, parameters });
    let range = token.start..cursor;
    Some((MacroEvent::Definition { range, name, definition, provide }, cursor))
}

fn document_parameters(spec: &str) -> Option<Vec<Parameter>> {
    let mut args = Vec::new();
    let mut cursor = 0;
    loop {
        cursor = scan::whitespace(spec, cursor);
        if cursor == spec.len() {
            return Some(args);
        }
        if spec[cursor..].starts_with('+') {
            cursor = scan::whitespace(spec, cursor + 1);
        }
        let kind = spec[cursor..].chars().next()?;
        cursor += kind.len_utf8();
        args.push(match kind {
            'm' => Parameter::Required,
            's' => Parameter::Star,
            'o' => Parameter::Optional(None),
            'O' => Parameter::Optional(Some(group(spec, &mut cursor, '{', '}')?)),
            _ => return None,
        });
        if args.len() > 9 {
            return None;
        }
    }
}

fn group(tex: &str, cursor: &mut usize, open: char, close: char) -> Option<String> {
    let (value, end) = scan::argument(tex, *cursor, open, close)?;
    *cursor = end;
    Some(strip_comments(value))
}

fn strip_comments(tex: &str) -> String {
    static COMMENTS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\[^\r\n]|%[^\r\n]*(?:\r?\n[ \t]*)?").unwrap());
    COMMENTS.replace_all(tex, |captures: &regex::Captures<'_>| {
        let token = captures.get(0).unwrap().as_str();
        if token.starts_with('%') { String::new() } else { token.to_owned() }
    }).into_owned()
}
