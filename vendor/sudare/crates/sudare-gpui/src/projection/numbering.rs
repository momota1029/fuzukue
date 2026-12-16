//! Resolve literal manuscript counters before projecting forward references.
//! Keys are source offsets, never offsets in generated display text.
use std::collections::HashMap;
use sudare_core::{
    CommandId, FormulaInput, FormulaOrigin, HeadingLevel, MathKind, Node, NodeKind, Snapshot,
    SourceRange,
};

pub(super) fn argument<'s>(source: &'s str, group: &Node) -> Option<&'s str> {
    let text = group.span.slice(source)?;
    (group.kind == NodeKind::Group).then(|| text[1..text.len() - 1].trim())
}

pub(super) fn environment(text: &str) -> Option<&str> {
    Some(text.strip_prefix("\\begin")?.trim_start().strip_prefix('{')?.split_once('}')?.0)
}

fn literal(text: &str) -> Option<&str> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b":.=@_-".contains(&b)))
        .then_some(text)
}

#[derive(Clone)]
struct Target<'s> {
    title: &'s str,
    number: String,
}

#[derive(Default)]
struct Row<'s> {
    metadata: Vec<SourceRange>,
    end: usize,
    label: Option<&'s str>,
    number: Option<String>,
}

#[derive(Default)]
pub(super) struct Numbers<'s> {
    section: usize,
    subsection: usize,
    counters: HashMap<&'s str, (usize, bool)>,
    aliases: HashMap<&'s str, &'s str>,
    theorems: HashMap<&'s str, (&'s str, &'s str)>,
    labels: HashMap<&'s str, Option<Target<'s>>>,
    bibliography: HashMap<&'s str, Option<String>>,
    pub(super) text: HashMap<usize, String>,
    displays: HashMap<usize, Vec<Row<'s>>>,
}

impl<'s> Numbers<'s> {
    pub(super) fn new(snapshot: &'s Snapshot) -> Self {
        let mut numbers = Self::default();
        numbers.visit(snapshot.source(), snapshot.nodes(), None);
        numbers
    }

    fn declare(&mut self, source: &'s str, node: &Node) -> Option<()> {
        let text = node.span.slice(source)?;
        let args = &node.children;
        let name = literal(argument(source, args.first()?)?)?;
        let second = argument(source, args.get(1)?)?;
        if text.starts_with("\\numberwithin") {
            if second == "section" {
                self.counters.entry(name).or_default().1 = true;
            }
        } else if text.starts_with("\\newaliascnt") {
            self.aliases.insert(name, literal(second)?);
        } else {
            let (counter, title) = if args[1].span.slice(source)?.starts_with('[') {
                let counter = self.aliases.get(second).copied().unwrap_or(second);
                self.counters.get(counter)?;
                (counter, argument(source, args.get(2)?)?)
            } else {
                let scoped = if let Some(parent) = args.get(2) {
                    (argument(source, parent)? == "section").then_some(true)?
                } else {
                    false
                };
                self.counters.insert(name, (0, scoped));
                (name, second)
            };
            if !title.is_empty() && title.chars().all(|c| c.is_alphabetic() || c == ' ') {
                self.theorems.insert(name, (counter, title));
            }
        }
        Some(())
    }

    fn step(&mut self, counter: &'s str) -> String {
        let (value, scoped) = self.counters.entry(counter).or_default();
        *value += 1;
        if *scoped { format!("{}.{value}", self.section) } else { value.to_string() }
    }

    fn label(&mut self, name: &'s str, target: Option<Target<'s>>) {
        self.labels.entry(name).and_modify(|value| *value = None).or_insert(target);
    }

    fn visit(&mut self, source: &'s str, nodes: &[Node], mut current: Option<Target<'s>>) {
        let parent = nodes
            .first()
            .filter(|n| n.kind == NodeKind::Command(CommandId::Begin))
            .and_then(|first| environment(first.span.slice(source)?));
        let mut item = 0;
        for node in nodes {
            let text = node.span.slice(source).unwrap();
            let at = node.span.start;
            match node.kind {
                NodeKind::Command(CommandId::Declaration) => {
                    self.declare(source, node);
                }
                NodeKind::Heading(level) => {
                    let first_group = node.children.first().unwrap().span.start;
                    if source[at..first_group].contains('*') {
                        current = None;
                        continue;
                    }
                    let (title, number) = match level {
                        HeadingLevel::Section => {
                            self.section += 1;
                            self.subsection = 0;
                            for (value, scoped) in self.counters.values_mut() {
                                if *scoped {
                                    *value = 0;
                                }
                            }
                            ("Section", self.section.to_string())
                        }
                        HeadingLevel::Subsection => {
                            self.subsection += 1;
                            ("Section", format!("{}.{}", self.section, self.subsection))
                        }
                        _ => {
                            current = None;
                            continue;
                        }
                    };
                    self.text.insert(at, format!("{number} "));
                    current = Some(Target { title, number });
                }
                NodeKind::Environment => {
                    let Some(name) = environment(text) else { continue };
                    let mut target = None;
                    if let Some(&(counter, title)) = self.theorems.get(name) {
                        let number = self.step(counter);
                        self.text.insert(at, format!("{title} {number}"));
                        target = Some(Target { title, number });
                    }
                    self.visit(source, &node.children, target);
                }
                NodeKind::Command(CommandId::Item) => {
                    current = None;
                    if node.children.is_empty() && parent == Some("enumerate") {
                        item += 1;
                        self.text.insert(at, format!("{item}."));
                        current = Some(Target { title: "Item", number: item.to_string() });
                    }
                }
                NodeKind::Command(CommandId::Reference) => {
                    let Some(key) =
                        node.children.last().and_then(|g| argument(source, g)).and_then(literal)
                    else {
                        continue;
                    };
                    if text.starts_with("\\label") {
                        self.label(key, current.clone());
                    } else if text.starts_with("\\bibitem") && parent == Some("thebibliography") {
                        item += 1;
                        let number = if node.children.len() == 1 {
                            Some(item.to_string())
                        } else {
                            argument(source, &node.children[0]).and_then(literal).map(str::to_owned)
                        };
                        self.bibliography.entry(key).and_modify(|value| *value = None).or_insert(number);
                    }
                }
                NodeKind::Math(MathKind::Environment { .. }) => {
                    if let Some(rows) = self.rows(source, node) {
                        self.displays.insert(at, rows);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn reference(&self, source: &str, node: &Node) -> Option<String> {
        let text = node.span.slice(source)?;
        let key = argument(source, node.children.last()?)?;
        if text.starts_with("\\cite") || text.starts_with("\\bibitem") {
            let mut numbers = key
                .split(',')
                .map(|key| self.bibliography.get(key.trim())?.as_deref())
                .collect::<Option<Vec<_>>>()?
                .join(", ");
            if text.starts_with("\\cite") && node.children.len() == 2 {
                let note = argument(source, &node.children[0])?;
                if note.contains(['\\', '{', '}', '$', '\n', '\r']) {
                    return None;
                }
                numbers.push_str(", ");
                numbers.push_str(&note.replace('~', "\u{a0}"));
            }
            return Some(format!("[{numbers}]"));
        }
        let Target { title, number } = self.labels.get(key)?.as_ref()?;
        Some(if text.starts_with("\\label") {
            String::new()
        } else if text.starts_with("\\eqref") {
            format!("({number})")
        } else if text.starts_with("\\cref") && *title == "Equation" {
            format!("{title} ({number})")
        } else if text.starts_with("\\cref") || text.starts_with("\\autoref") {
            format!("{title} {number}")
        } else {
            number.clone()
        })
    }

    // Split only on direct row breaks. A split, gathered or cases block is a
    // single child and never advances its enclosing equation's counter.
    fn rows(&mut self, source: &'s str, node: &Node) -> Option<Vec<Row<'s>>> {
        let name = environment(node.span.slice(source)?)?;
        let mut rows = Vec::new();
        let is_break = |n: &Node| n.span.slice(source) == Some(r"\\");
        for children in node.children.split_inclusive(is_break) {
            let last = children.last()?;
            if children.iter().all(|n| n.kind == NodeKind::Trivia) {
                continue;
            }
            let mut row = Row {
                end: if is_break(last) { last.span.start } else { last.span.end },
                ..Default::default()
            };
            let mut suppressed = false;
            for child in children.iter().filter(|n| n.kind == NodeKind::Command(CommandId::MathMetadata))
            {
                row.metadata.push(child.span);
                let text = child.span.slice(source)?;
                if text.starts_with("\\label") && row.label.is_none() {
                    row.label = Some(literal(argument(source, child.children.first()?)?)?);
                } else if text.starts_with("\\tag") && row.number.is_none() && !suppressed {
                    let tag = literal(argument(source, child.children.first()?)?)?;
                    if tag.contains('_') {
                        return None;
                    }
                    row.number = Some(tag.to_owned());
                } else if matches!(text, "\\notag" | "\\nonumber") && row.number.is_none() {
                    suppressed = true;
                } else {
                    return None;
                }
            }
            if row.number.is_none() && !name.ends_with('*') && !suppressed {
                row.number = Some(self.step("equation"));
            }
            if let Some(key) = row.label {
                self.label(key, row.number.clone().map(|number| Target { title: "Equation", number }));
            }
            rows.push(row);
        }
        (!rows.is_empty()).then_some(rows)
    }

    // RaTeX starts its own equation counter for each call. Use starred
    // environments and attach our document-wide tags at the ends of rows.
    // Edit the renderer input only, mapping metadata through macro expansion.
    pub(super) fn display(&self, source: &str, node: &Node, input: FormulaInput<'_>) -> Option<String> {
        let name = environment(node.span.slice(source)?)?.trim_end_matches('*');
        let rows = self.displays.get(&node.span.start)?;
        let mut result = format!("\\begin{{{name}*}}");
        let mut cursor = 0;
        let mut segments = input.origins().iter().peekable();
        let mut offset = |byte: usize| {
            if byte == node.math_spans()?.body.end {
                return Some(input.latex().len());
            }
            while let Some(segment) = segments.peek() {
                if let FormulaOrigin::Source(span) = segment.origin {
                    if span.start <= byte && byte <= span.end {
                        return Some(segment.input.start + (byte - span.start));
                    }
                }
                segments.next();
            }
            None
        };
        for row in rows {
            if let Some(key) = row.label {
                self.labels.get(key)?.as_ref()?;
            }
            for span in &row.metadata {
                result.push_str(input.latex().get(cursor..offset(span.start)?)?);
                result.push(' ');
                cursor = offset(span.end)?;
            }
            let end = offset(row.end)?;
            result.push_str(input.latex().get(cursor..end)?);
            if let Some(number) = &row.number {
                result.push_str(&format!("\n\\tag{{{number}}}"));
            }
            cursor = end;
        }
        result.push_str(input.latex().get(cursor..)?);
        result.push_str(&format!("\n\\end{{{name}*}}"));
        Some(result)
    }
}
