//! Editing support for Yumark's final document argument. The compositor
//! still parses the original source and owns all rendered byte ranges.
use gpui_kit::base::input::{
    language_config::{LanguageConfig, LineContinuation},
    TabSize,
};
use unicode_ident::{is_xid_continue, is_xid_start};

pub(crate) fn rules() -> LanguageConfig {
    LanguageConfig::default()
        .smart_home(true)
        .continue_line(continuation)
}

// Use the editor's own Enter action, including CRLF, selections, IME and
// undo. An ordinary line in a body already inherits its indentation.
fn continuation(line: &str) -> Option<LineContinuation> {
    if !opens_line(line) {
        return None;
    }
    let mut next = prefix(line).to_owned();
    if next.ends_with('\t') {
        next.push('\t');
    } else {
        next.push_str(&" ".repeat(TabSize::default().tab_size));
    }
    Some(LineContinuation::Prefix(next))
}

// Yumark counts the original space and tab bytes. In particular a Japanese
// ideographic space is prose and must not become a structural prefix.
pub(crate) fn prefix(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

pub(crate) fn line_prefix(source: &str, at: usize) -> &str {
    let before = &source[..at];
    prefix(before.rsplit(['\n', '\r']).next().unwrap())
}

// Consume a complete same-line argument. Brackets in a string or a math
// interval like $[a,b)$ don't delimit the surrounding document argument.
fn argument(text: &str) -> Option<&str> {
    let mut stack = Vec::new();
    let mut quoted = false;
    let mut math = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '$' && !quoted {
            math = !math;
        } else if c == '"' && !math && (quoted || stack.last() == Some(&')')) {
            quoted = !quoted;
        } else if !quoted && !math {
            match c {
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                ')' | ']' | '}' => {
                    if stack.pop() != Some(c) {
                        return None;
                    }
                    if stack.is_empty() {
                        return Some(&text[i + 1..]);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn name(text: &str) -> Option<&str> {
    let start = text.chars().next()?;
    // Use the same identifier boundaries as yu-syntax. A reference can
    // contain a decomposed accent or dakuten after its first character.
    (start == '_' || is_xid_start(start))
        .then(|| text.trim_start_matches(|c: char| c == '_' || is_xid_continue(c)))
}

/// Recognize an author-written header at a physical line break. In
/// particular neither a colon in prose nor the end of a line argument
/// such as \title: Part I: starts another document.
pub(crate) fn opens(line: &str) -> bool {
    let line = line.trim_matches([' ', '\t']);
    let Some(head) = line.strip_suffix(':') else {
        return false;
    };
    let head = head.trim_end_matches([' ', '\t']);
    let command = if let Some(call) = head.strip_prefix('\\') {
        if let Some(binding) = call
            .strip_prefix("my")
            .filter(|s| s.starts_with([' ', '\t']))
        {
            return !binding.is_empty() && !binding.contains(['=', ';', '\\', '/']);
        }
        call
    } else if head.starts_with('[') {
        let Some(call) = argument(head).and_then(|s| s.strip_prefix(':')) else {
            return false;
        };
        call
    } else {
        return false;
    };
    let Some(mut rest) = name(command) else {
        return false;
    };
    while let Some(path) = rest.strip_prefix("::") {
        let Some(tail) = name(path) else { return false };
        rest = tail;
    }
    if let Some(id) = rest.strip_prefix(':') {
        let Some(tail) = name(id) else { return false };
        rest = tail;
    }
    let mut after_block = false;
    while !rest.is_empty() {
        let arg = rest.trim_start_matches([' ', '\t']);
        let block = arg.starts_with('{');
        if !block && (!arg.starts_with(['(', '[']) || (!after_block && rest != arg)) {
            return false;
        }
        let Some(tail) = argument(arg) else {
            return false;
        };
        rest = tail;
        after_block = block;
    }
    true
}

// A braced document can itself begin with an indented command on the
// same line. Only the inner call opens a body in "\slide[題]{\small:".
fn opens_line(line: &str) -> bool {
    opens(line)
        || (line
            .trim_start_matches([' ', '\t'])
            .starts_with(['\\', '['])
            && line.rsplit_once('{').is_some_and(|(_, inner)| opens(inner)))
}

/// Structural prefix of the innermost body containing this source line.
/// Walk backwards only as far as the enclosing header or an unindented
/// line. Blank lines don't close a body. A previous, deeper sibling may
/// have ended without any intervening blank line.
pub(crate) fn body_prefix(source: &str, at: usize) -> &str {
    enclosing(source, at, opens_line).map_or("", |(_, base)| base)
}

/// Across a line break on paper, the first displayed column is after the
/// body's structural indentation. Never skip any extra spaces in the prose.
pub(crate) fn step(source: &str, at: usize, right: bool) -> Option<usize> {
    let (before, after) = source.split_at_checked(at)?;
    let (end, start) = if right {
        let rest = after.trim_start_matches([' ', '\t']);
        if !rest.starts_with(['\n', '\r'])
            || (rest != after && !opens_line(before.rsplit('\n').next()?))
        {
            return None;
        }
        let next = after.find(|c| !matches!(c, ' ' | '\t' | '\n' | '\r'))?;
        (at, at + after[..next].rfind('\n')? + 1)
    } else {
        if !before.ends_with([' ', '\t']) {
            return None;
        }
        let (previous, pad) = before.rsplit_once('\n')?;
        if prefix(pad) != pad {
            return None;
        }
        let last = previous.trim_end_matches([' ', '\t', '\r', '\n']);
        let end = if opens_line(last.rsplit('\n').next()?) {
            last.len()
        } else {
            previous[last.len()..]
                .find(['\r', '\n'])
                .map_or_else(|| previous.len(), |n| last.len() + n)
        };
        (end, previous.len() + 1)
    };
    let base = body_prefix(source, start);
    let first = start + base.len();
    if base.is_empty() || (!right && first != at) {
        return None;
    }
    Some(if right { first } else { end })
}

fn enclosing(source: &str, at: usize, accept: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    let before = &source[..at];
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let mut first = prefix(&source[start..]);
    let mut shallowest = first.len();
    for line in source[..start].lines().rev() {
        if shallowest == 0 {
            break;
        }
        let parent = prefix(line);
        if parent == line {
            continue;
        }
        if parent.len() < first.len() && first.len() == shallowest && accept(&line[parent.len()..])
        {
            return Some((parent, first));
        }
        first = parent;
        shallowest = shallowest.min(parent.len());
    }
    None
}

/// An insertion at the end of a slide belongs to the slide, even when
/// the final paragraph is itself inside another, more indented command.
pub(crate) fn slide(source: &str, at: usize) -> Option<(&str, &str)> {
    enclosing(source, at, |s| {
        (s.starts_with(r"\slide[") || s.starts_with(r"\frame[") || s.starts_with(r"\frame("))
            && opens(s)
    })
}

pub(crate) struct Spacing<'a> {
    pub indent: &'a str,
    pub before: String,
    pub after: String,
}

/// The pause offset is at the backslash, after the line's indentation.
/// Reuse that prefix and put it back on the line containing the pause.
/// An indented slide's final offset already precedes its line terminator.
pub(crate) fn panel<'a>(source: &'a str, at: usize, nl: &str) -> Spacing<'a> {
    if source[at..].starts_with(r"\pause()") {
        let indent = line_prefix(source, at);
        let standalone = !indent.is_empty() && source[..at - indent.len()].ends_with(['\r', '\n']);
        Spacing {
            indent,
            before: if standalone {
                String::new()
            } else {
                format!("{nl}{nl}{indent}")
            },
            after: format!("{nl}{nl}{indent}"),
        }
    } else if let Some((_, indent)) = slide(source, at) {
        Spacing {
            indent,
            before: format!("{nl}{nl}{indent}"),
            after: String::new(),
        }
    } else {
        // A brace-delimited body may be entirely on one line.
        Spacing {
            indent: "",
            before: format!("{nl}{nl}"),
            after: format!("{nl}{nl}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_opens_only_a_trailing_document_argument() {
        for head in [
            r"\proof:",
            r"\theorem:odd:",
            "\\theorem:は\u{3099}いすう:",
            "\\cafe\u{301}:",
            r"\figure:plot[日照時間]:",
            r#"\theorem(ref="a:)b"):  "#,
            r"\my d:",
            r"\my compare h:",
            r"\my (f, x):",
            r"[題]:f:",
            r"\a::b[題] :",
            r"\frame(section = chapter)[移動]:",
            r"\slide[区間 $[a,b)$]:",
            r"\slide[題]{\small:",
            r#"\frame(section="価格 $5")[区間 $(a,b]$]:"#,
        ] {
            assert_eq!(
                continuation(&format!("  {head}")),
                Some(LineContinuation::Prefix("    ".to_string())),
                "{head}"
            );
        }
        assert_eq!(
            continuation("\t\\proof:\t"),
            Some(LineContinuation::Prefix("\t\t".into()))
        );
        for line in [
            "Note:",
            "要点：",
            r"\title: Name:",
            r"\ref:odd",
            r"\my x = f:",
            r"\proof: 本文",
            r"\f[unclosed:",
            r"\\proof:",
            r"// \f:",
            r"\f: // comment",
            r"\theorem:odd{本文}",
            r"\proof [題]:",
            r"\foo::",
            r"\foo²:",
            r"$x:$",
            r"# Title:",
            r"　\proof:",
        ] {
            assert_eq!(continuation(line), None, "{line}");
        }
    }

    #[test]
    fn the_inner_colon_does_not_open_the_whole_slide() {
        let source = "\\slide[区間 $[a,b)$]{\\small:\n  本文\n}";
        let body = source.find('本').unwrap();
        assert_eq!(body_prefix(source, body), "  ");
        assert_eq!(slide(source, body), None);
        assert_eq!(slide(source, source.len() - 1), None);
        let source = "\\slide[区間 $[a,b)$]:\n  \\small{本文}";
        assert_eq!(slide(source, source.len()), Some(("", "  ")));
    }

    #[test]
    fn nested_documents_end_on_shallower_nonempty_lines() {
        let src = "...\r\n\r\n\\proof:\r\n   一\r\n\r\n   \\small:\r\n\t\t\t\t二\r\n     三\r\n   四\r\n 五\r\n六";
        for (word, indent) in [
            ('一', "   "),
            ('二', "\t\t\t\t"),
            ('三', "\t\t\t\t"),
            ('四', "   "),
            ('五', ""),
            ('六', ""),
        ] {
            assert_eq!(body_prefix(src, src.find(word).unwrap()), indent, "{word}");
        }
    }

    #[test]
    fn paper_arrows_skip_only_the_structural_prefix() {
        let src = "\\proof:\r\n    一\r\n\r\n      二\r\n 三";
        let first = src.find('一').unwrap();
        let end = first + '一'.len_utf8();
        let next = src.find('二').unwrap() - 2;
        for (a, b) in [("\\proof:".len(), first), (end, next)] {
            assert_eq!(step(src, a, true), Some(b));
            assert_eq!(step(src, b, false), Some(a));
        }
        assert_eq!(step(src, next + 1, false), None);
        assert_eq!(step(src, src.find('三').unwrap(), false), None);
        assert_eq!(step("a\n  b", 1, true), None);
        let src = "\\proof: \t\r\n\r\n   本文";
        let end = "\\proof:".len();
        let first = src.find('本').unwrap();
        assert_eq!(step(src, end, true), Some(first));
        assert_eq!(step(src, first, false), Some(end));
        let src = "\\proof:\n  本文  \n  続き";
        let end = src.rfind('\n').unwrap();
        assert_eq!(step(src, end - 2, true), None);
        assert_eq!(step(src, end + 3, false), Some(end));
    }
}
