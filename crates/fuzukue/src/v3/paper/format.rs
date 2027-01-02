//! Plan one atomic source edit from a checked paper selection. Imported
//! names, heading labels and command delimiters are never part of a
//! selection that will be replaced by typing over styled text.
use super::{Kind, Range, Site};
use crate::indent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Strong,
    Underline,
    Strike,
}

impl Style {
    fn open(self) -> &'static str {
        match self {
            Self::Strong => "\\strong[",
            Self::Underline => "\\underline[",
            Self::Strike => "\\strike[",
        }
    }

    fn wrap(self, s: &str) -> String {
        format!("{}{s}]", self.open())
    }
}

pub(super) const STYLES: [Style; 3] = [Style::Strong, Style::Underline, Style::Strike];
const IMPORT: &str = "use std::mark::print::*";

// A paragraph selection can include these whole inline calls. Never
// extend it outwards to an enclosing slide, panel or generated block.
pub(super) fn inline_call(raw: &str) -> bool {
    let math = raw.starts_with('$') && !raw.starts_with("$$") && raw.ends_with('$');
    let style = raw.ends_with(']') && STYLES.iter().any(|style| raw.starts_with(style.open()));
    (math || style) && !raw.contains(['\r', '\n'])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Toggle(Style),
    Clear,
    Math,
    Heading(usize),
}

pub(super) struct Edit {
    pub range: Range<usize>,
    pub value: String,
    pub selection: Range<usize>,
}

struct Layer {
    style: Style,
    full: Range<usize>,
    body: Range<usize>,
}

struct Heading {
    marker: Range<usize>,
    level: usize,
    labeled: bool,
}

pub(super) struct Target<'a> {
    text: &'a str,
    span: Range<usize>,
    inline: Option<Vec<Layer>>,
    heading: Option<Heading>,
    formula: Option<Range<usize>>,
}

fn plain(s: &str) -> bool {
    !s.contains(['\r', '\n', '\\', '[', ']', '{', '}', '$'])
}

// Only accept text backed by visible literal glyphs on this very sheet.
// In particular, a visually small gap may contain an entire source call.
fn literal(text: &str, sites: &[Site], span: Range<usize>) -> bool {
    let Some(raw) = text.get(span.clone()) else {
        return false;
    };
    if raw.trim().is_empty() || !plain(raw) {
        return false;
    }
    let mut end = span.start;
    let mut paragraph = None;
    for s in sites
        .iter()
        .filter(|s| s.kind == Kind::Literal && s.range.start < span.end && s.range.end > span.start)
    {
        if *paragraph.get_or_insert(s.paragraph) != s.paragraph
            || s.range.start < span.start
            || span.end < s.range.end
            || (s.range.start > end && !text[end..s.range.start].trim().is_empty())
        {
            return false;
        }
        end = end.max(s.range.end);
    }
    end == span.end
}

fn layers(text: &str, commands: &[Site], span: &Range<usize>) -> Option<Vec<Layer>> {
    let mut styles = Vec::new();
    for command in commands {
        let full = command.range.clone();
        if full.start >= span.end || full.end <= span.start {
            continue;
        }
        let raw = text.get(full.clone())?.strip_suffix(']')?;
        let style = STYLES.into_iter().find(|s| raw.starts_with(s.open()))?;
        let body = full.start + style.open().len()..full.end - 1;
        styles.push(Layer { style, full, body });
    }
    styles.sort_unstable_by_key(|l| l.full.len());
    let mut inner = span;
    for layer in &styles {
        // Do not split an unknown or partially selected argument.
        if !plain(text.get(layer.body.start..inner.start)?)
            || !plain(text.get(inner.end..layer.body.end)?)
        {
            return None;
        }
        inner = &layer.full;
    }
    Some(styles)
}

fn heading(text: &str, sites: &[Site], commands: &[Site], span: &Range<usize>) -> Option<Heading> {
    let left = text[..span.start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let right = text[span.start..]
        .find(['\n', '\r'])
        .map_or(text.len(), |i| i + span.start);
    let line = text[left..right].trim_end_matches([' ', '\t']);
    let start = left + indent::prefix(line).len();
    let end = left + line.len();
    let body = &text[start..end];
    if body.is_empty() || span.start < start || span.end > end {
        return None;
    }
    let tail = body.trim_start_matches('#');
    let level = body.len() - tail.len();
    if level == 0 {
        if ["- ", "+ ", "* ", "..."]
            .iter()
            .any(|s| body.starts_with(s))
            || !literal(text, sites, start..end)
            || commands
                .iter()
                .any(|s| s.range.start < end && start < s.range.end)
        {
            return None;
        }
        return Some(Heading {
            marker: start..start,
            level: 0,
            labeled: false,
        });
    }
    // Rely on the compositor, not just a '#' at the beginning of a string.
    if !commands
        .iter()
        .any(|s| s.range.start == start && s.range.end >= end)
    {
        return None;
    }
    let label = tail.find([' ', '\t'])?;
    if label != 0 && (!tail.starts_with(':') || label == 1) {
        return None;
    }
    let title = tail[label..].trim_start_matches([' ', '\t']);
    if title.is_empty() {
        return None;
    }
    let labeled = label > 0;
    let after = if labeled {
        start + level
    } else {
        end - title.len()
    };
    Some(Heading {
        marker: start..after,
        level,
        labeled,
    })
}

// A sequence of letters is an identifier in Yumark math. Turning prose
// into an unbound name would break the document. Leave general notation
// to the existing inline spelling editor.
fn simple_math(raw: &str) -> bool {
    if raw.trim() != raw || raw.is_empty() {
        return false;
    }
    let mut chars = raw.chars().peekable();
    let (mut depth, mut operand, mut scripts, mut in_script) = (0, false, 0, false);
    while let Some(c) = chars.next() {
        match c {
            ' ' => (),
            'a'..='z'
            | 'A'..='Z'
            | '0'..='9'
            | 'ℕ'
            | 'ℤ'
            | 'ℚ'
            | 'ℝ'
            | 'ℂ'
            | 'α'..='ω'
            | 'Γ'
            | 'Δ'
            | 'Ω' => {
                if c.is_ascii_alphabetic() {
                    if chars.peek().is_some_and(char::is_ascii_alphanumeric) {
                        return false;
                    }
                } else {
                    while chars.next_if(char::is_ascii_digit).is_some() {}
                    if chars.next_if_eq(&'.').is_some() {
                        if chars.next_if(char::is_ascii_digit).is_none() {
                            return false;
                        }
                        while chars.next_if(char::is_ascii_digit).is_some() {}
                    }
                }
                if !in_script {
                    scripts = 0;
                }
                in_script = false;
                operand = true;
            }
            '(' if !in_script => {
                depth += 1;
                operand = false;
            }
            ',' | '，' if depth > 0 && operand => operand = false,
            ')' if depth > 0 && operand => {
                depth -= 1;
                scripts = 0;
            }
            '^' | '_' if operand => {
                let bit = if c == '^' { 1 } else { 2 };
                if scripts & bit != 0 {
                    return false;
                }
                scripts |= bit;
                in_script = true;
                operand = false;
            }
            '+' | '-' if !in_script => operand = false,
            '*' | '/' | '=' | '＝' | '∈' | '∉' | '→' | '≤' | '≥' | '≠' | '⊆' | '∩' | '∪' | '×'
            | '：' | '∧' | '∨'
                if operand =>
            {
                operand = false
            }
            '<' | '>' if operand => {
                chars.next_if_eq(&'=');
                operand = false;
            }
            _ => return false,
        }
    }
    operand && depth == 0
}

fn imported(prefix: &str) -> bool {
    prefix
        .lines()
        .take_while(|s| s.trim() != "...")
        .any(|line| {
            let line = line.split("//").next().unwrap_or("").trim();
            line.strip_prefix("use std::mark::print::")
                .is_some_and(|tail| {
                    tail == "*"
                        || tail
                            .strip_prefix('{')
                            .and_then(|s| s.strip_suffix('}'))
                            .is_some_and(|list| list.split(',').any(|s| s.trim() == "*"))
                })
        })
}

// Locally defined commands can have arbitrary argument types and side
// effects. Their spelling alone does not authorize splitting or nesting.
fn custom_style(prefix: &str) -> bool {
    prefix
        .trim_start_matches('\u{feff}')
        .lines()
        .take_while(|s| s.trim() != "...")
        .any(|line| {
            let mut words = line.split_whitespace();
            if !matches!(words.next(), Some("my" | "pub")) {
                return false;
            }
            let Some(name) = words
                .next()
                .and_then(|word| word.split(['(', '=', ':']).next())
            else {
                return false;
            };
            matches!(name, "strong" | "underline" | "strike")
        })
}

impl<'a> Target<'a> {
    pub(super) fn new(
        text: &'a str,
        sites: &[Site],
        commands: &[Site],
        slides: bool,
        span: Range<usize>,
    ) -> Option<Self> {
        let raw = text.get(span.clone())?;
        if raw.contains(['\r', '\n']) || !text[..span.start].lines().any(|s| s.trim() == "...") {
            return None;
        }
        let heading = (!slides)
            .then(|| heading(text, sites, commands, &span))
            .flatten();
        let inline = (literal(text, sites, span.clone()) && !custom_style(&text[..span.start]))
            .then(|| layers(text, commands, &span))
            .flatten();
        let formula = commands.iter().find_map(|s| {
            let range = s.range.clone();
            if range != span && (range.start + 1 != span.start || range.end != span.end + 1) {
                return None;
            }
            let inner = text
                .get(range.clone())?
                .strip_prefix('$')?
                .strip_suffix('$')?;
            plain_formula(inner).map(|_| range)
        });
        if inline.is_none() && heading.is_none() && formula.is_none() {
            return None;
        }
        Some(Self {
            text,
            span,
            inline,
            heading,
            formula,
        })
    }

    pub(super) fn active(&self, action: Format) -> bool {
        match action {
            Format::Toggle(style) => self
                .inline
                .as_ref()
                .is_some_and(|v| v.iter().any(|l| l.style == style)),
            Format::Clear => false,
            Format::Math => self.formula.is_some(),
            Format::Heading(n) => self.heading.as_ref().is_some_and(|h| h.level == n),
        }
    }

    pub(super) fn available(&self, action: Format) -> bool {
        match action {
            Format::Toggle(_) => self.inline.is_some(),
            Format::Clear => self.inline.as_ref().is_some_and(|v| !v.is_empty()),
            Format::Math => {
                self.formula.is_some()
                    || (self.inline.is_some() && simple_math(&self.text[self.span.clone()]))
            }
            Format::Heading(n) => self
                .heading
                .as_ref()
                .is_some_and(|h| n <= 3 && (n != 0 || !h.labeled)),
        }
    }

    #[cfg(test)]
    pub(super) fn edit(&self, action: Format) -> Option<Edit> {
        self.edit_styled(action, false)
    }
    pub(super) fn edit_styled(&self, action: Format, italic: bool) -> Option<Edit> {
        if !self.available(action) {
            return None;
        }
        let raw = &self.text[self.span.clone()];
        match action {
            Format::Heading(n) => {
                let h = self.heading.as_ref()?;
                if n == h.level {
                    return None;
                }
                let (range, value) = if h.level == 0 {
                    (h.marker.clone(), format!("{} ", "#".repeat(n)))
                } else if n == 0 {
                    (h.marker.clone(), String::new())
                } else {
                    (h.marker.start..h.marker.start + h.level, "#".repeat(n))
                };
                let offset = |i: usize| range.start + value.len() + i.saturating_sub(range.end);
                let selection = offset(self.span.start)..offset(self.span.end);
                Some(Edit {
                    range,
                    value,
                    selection,
                })
            }
            Format::Math => {
                let (range, value) = if let Some(r) = &self.formula {
                    (
                        r.clone(),
                        plain_formula(&self.text[r.start + 1..r.end - 1])?,
                    )
                } else {
                    (self.span.clone(), inline_notation(raw, italic, false)?)
                };
                let selection = range.start..range.start + value.len();
                Some(Edit {
                    range,
                    value,
                    selection,
                })
            }
            Format::Toggle(style) if !self.active(action) => {
                let start = self.span.start + style.open().len();
                let mut value = style.wrap(raw);
                let mut range = self.span.clone();
                let mut selection = start..start + raw.len();
                let before = self.text[..range.start].trim_start_matches('\u{feff}');
                if !imported(before) {
                    let nl = if self.text.contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    };
                    let import = format!("{IMPORT}{nl}");
                    range.start -= before.len();
                    selection.start += import.len();
                    selection.end += import.len();
                    value = format!("{import}{before}{value}");
                }
                Some(Edit {
                    range,
                    value,
                    selection,
                })
            }
            Format::Toggle(_) | Format::Clear => self.remove(action),
        }
    }

    // Split only up to the outermost layer being removed. Keep the
    // neighbours styled and leave the selected bytes inside all remaining
    // wrappers, even when the original selection ran right to left.
    fn remove(&self, action: Format) -> Option<Edit> {
        let layers = self.inline.as_ref()?;
        let remove = |l: &Layer| action == Format::Clear || action == Format::Toggle(l.style);
        let last = layers.iter().rposition(remove)?;
        let mut range = self.span.clone();
        let (mut left, mut right) = (String::new(), String::new());
        let mut middle = self.text[range.clone()].to_owned();
        let mut offset = 0;
        for layer in &layers[..=last] {
            left.insert_str(0, &self.text[layer.body.start..range.start]);
            right.push_str(&self.text[range.end..layer.body.end]);
            if !left.is_empty() {
                left = layer.style.wrap(&left);
            }
            if !right.is_empty() {
                right = layer.style.wrap(&right);
            }
            if !remove(layer) {
                middle = layer.style.wrap(&middle);
                offset += layer.style.open().len();
            }
            range = layer.full.clone();
        }
        let start = range.start + left.len() + offset;
        Some(Edit {
            range,
            value: format!("{left}{middle}{right}"),
            selection: start..start + self.span.len(),
        })
    }
}

// Keep the paper interactive while the compositor redraws a style change
// (including Undo/Redo). Only the selected text's surrounding delimiters
// and our optional import may differ. Other edits use ordinary reflow.
pub(super) fn restyle(
    old: &str,
    sites: &[Site],
    commands: &[Site],
    new: &str,
    selected: Range<usize>,
) -> Option<(Vec<Site>, Vec<Site>)> {
    let value = new.get(selected.clone())?;
    if value.trim().is_empty() || !plain(value) {
        return None;
    }
    let mut outer = selected.clone();
    let mut added = Vec::new();
    while new[outer.end..].starts_with(']') {
        let Some(style) = STYLES
            .iter()
            .find(|style| new[..outer.start].ends_with(style.open()))
        else {
            break;
        };
        outer.start -= style.open().len();
        outer.end += 1;
        added.push(outer.clone());
    }
    let skip = |s: &str| {
        let body = s.trim_start_matches('\u{feff}');
        let content = body
            .strip_prefix(IMPORT)
            .and_then(|tail| {
                tail.strip_prefix("\r\n")
                    .or_else(|| tail.strip_prefix('\n'))
            })
            .unwrap_or(body);
        s.len() - content.len()
    };
    let (a, b) = (skip(old), skip(new));
    let prefix = new.get(b..outer.start)?;
    let suffix = &new[outer.end..];
    let from = a + prefix.len()..old.len().checked_sub(suffix.len())?;
    if !old[a..].starts_with(prefix) || !old.ends_with(suffix) {
        return None;
    }
    let mut inner = from.clone();
    while old.get(inner.clone())? != value {
        let raw = old[inner.clone()].strip_suffix(']')?;
        let style = STYLES.iter().find(|s| raw.starts_with(s.open()))?;
        if !commands.iter().any(|c| c.range == inner) {
            return None;
        }
        inner.start += style.open().len();
        inner.end -= 1;
    }
    if !literal(old, sites, inner.clone()) {
        return None;
    }
    layers(old, commands, &inner)?;
    let relocate = |s: &Site| {
        let r = &s.range;
        let start = if r.end <= from.start {
            b + r.start.checked_sub(a)?
        } else if r.start >= from.end {
            outer.end + (r.start - from.end)
        } else if inner.start <= r.start && r.end <= inner.end {
            selected.start + (r.start - inner.start)
        } else if r.start < from.start && from.end < r.end {
            // A partial selection keeps its enclosing style.
            let range = b + r.start.checked_sub(a)?..outer.end + (r.end - from.end);
            return Some(Site { range, ..s.clone() });
        } else {
            return None;
        };
        Some(Site {
            range: start..start + r.len(),
            ..s.clone()
        })
    };
    let mut next: Vec<_> = commands.iter().filter_map(relocate).collect();
    let first = sites
        .iter()
        .find(|s| s.kind == Kind::Literal && s.range.start == inner.start)?;
    next.extend(added.into_iter().map(|range| Site {
        range,
        kind: Kind::Embedding,
        ..first.clone()
    }));
    Some((sites.iter().filter_map(relocate).collect(), next))
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;

/// Only apply a typeface to isolated variables accepted by simple_math.
/// Keep ordinary N (a bound, for example) distinct from the number system.
pub(crate) fn inline_notation(raw: &str, italic: bool, numbers: bool) -> Option<String> {
    if numbers {
        return matches!(raw, "N" | "Z" | "Q" | "R" | "C").then(|| format!("$bb({raw})$"));
    }
    if !simple_math(raw) {
        return None;
    }
    let mut result = String::from("$");
    for ch in raw.chars() {
        match ch {
            'A'..='Z' if italic => result.push_str(&format!("italic({ch})")),
            '：' => result.push_str(" colon "),
            '＝' => result.push('='),
            '，' => result.push(','),
            _ => result.push(ch),
        }
    }
    result.push('$');
    Some(result)
}

fn plain_formula(raw: &str) -> Option<String> {
    let mut plain = raw.to_owned();
    if raw.contains("italic(") {
        for c in 'A'..='Z' {
            plain = plain.replace(&format!("italic({c})"), &c.to_string());
        }
    }
    plain = plain.replace(" colon ", "：");
    simple_math(&plain).then_some(plain)
}

#[test]
fn math_role_and_face() {
    for (s, styled) in [
        ("N", "$italic(N)$"),
        ("S(n) ≠ 0", "$italic(S)(n) ≠ 0$"),
        ("x ∈ ℕ", "$x ∈ ℕ$"),
        ("f：X → Y", "$f colon italic(X) → italic(Y)$"),
    ] {
        assert_eq!(inline_notation(s, true, false).as_deref(), Some(styled));
        assert_eq!(
            plain_formula(&styled[1..styled.len() - 1]).as_deref(),
            Some(s)
        );
    }
    assert_eq!(inline_notation("N", false, false).as_deref(), Some("$N$"));
    assert_eq!(inline_notation("N", true, true).as_deref(), Some("$bb(N)$"));
    for x in ["NASA", "$x$", "\\ref:a;", "A_", "α +"] {
        assert!(inline_notation(x, true, false).is_none());
    }
}
