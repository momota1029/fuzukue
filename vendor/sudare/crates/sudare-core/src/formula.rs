use std::borrow::Cow;

use crate::macros::Operator;
use crate::{ExpandedToken, MacroExpansion, Node, NodeKind, Snapshot, SourceRange, TokenKind};

/// Upper bound for one expanded renderer input, including host-built rows.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// The origin of one contiguous part of the renderer input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaOrigin {
    Source(SourceRange),
    Expansion {
        invocation: SourceRange,
        token: ExpandedToken,
        hit: SourceRange,
    },
}

/// Half-open UTF-8 byte offsets in the renderer input and their source origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaSegment {
    pub input: SourceRange,
    pub origin: FormulaOrigin,
}

/// Serialized formula body with source origins for the bytes copied into it.
/// Generated control-word separators have no entry in the origin map.
#[derive(Debug)]
pub struct FormulaInput<'a> {
    latex: Cow<'a, str>,
    origins: Vec<FormulaSegment>,
}

impl<'a> FormulaInput<'a> {
    pub fn latex(&self) -> &str {
        &self.latex
    }

    pub fn into_latex(self) -> Cow<'a, str> {
        self.latex
    }

    pub fn origins(&self) -> &[FormulaSegment] {
        &self.origins
    }

    /// Maps a nonempty renderer range within one segment to source bytes.
    /// Template bytes and repeated argument bytes map to the whole invocation.
    pub fn source_range(&self, input: SourceRange) -> Option<SourceRange> {
        if input.slice(&self.latex)?.is_empty() {
            return None;
        }
        let index = self.origins.partition_point(|segment| segment.input.end <= input.start);
        let segment = self.origins.get(index)?;
        if input.start < segment.input.start || input.end > segment.input.end {
            return None;
        }
        let origin = match segment.origin {
            FormulaOrigin::Source(span) => span,
            FormulaOrigin::Expansion { invocation, hit, .. } if hit == invocation => {
                return Some(invocation);
            }
            FormulaOrigin::Expansion { hit, .. } => hit,
        };
        Some(SourceRange::new(
            origin.start + input.start - segment.input.start,
            origin.start + input.end - segment.input.start,
        ))
    }
}

impl Snapshot {
    /// Builds RaTeX input for the top-level formula starting at this source byte.
    /// Unsupported formulas and inputs above 1 MiB have no renderer input.
    pub fn formula_input(&self, start: usize) -> Option<FormulaInput<'_>> {
        let index = self.nodes().binary_search_by_key(&start, |node| node.span.start).ok()?;
        let node = &self.nodes()[index];
        if !node.math_has_supported_syntax() {
            return None;
        }
        let body = node.math_spans()?.body;
        let mut replacements = Vec::new();
        collect_definitions(node, &mut replacements);
        let expansions = self.expansions();
        let first = expansions.partition_point(|expansion| expansion.invocation.start < body.start);
        replacements.extend(expansions[first..].iter()
            .take_while(|expansion| expansion.invocation.end <= body.end)
            .map(|expansion| (expansion.invocation, Some(expansion))));
        self.serialize_formula(body, replacements)
    }

    pub(crate) fn serialize_formula(
        &self,
        body: SourceRange,
        mut replacements: Vec<(SourceRange, Option<&MacroExpansion>)>,
    ) -> Option<FormulaInput<'_>> {
        let source = self.source();
        if replacements.is_empty() {
            let latex = body.slice(source)?;
            return (latex.len() <= MAX_INPUT_BYTES).then(|| FormulaInput {
                latex: Cow::Borrowed(latex),
                origins: vec![FormulaSegment {
                    input: SourceRange::new(0, latex.len()),
                    origin: FormulaOrigin::Source(body),
                }],
            });
        }

        replacements.sort_unstable_by_key(|(span, _)| span.start);
        let mut builder = InputBuilder::default();
        let mut cursor = body.start;
        for (span, expansion) in replacements {
            let unchanged = SourceRange::new(cursor, span.start);
            builder.append(unchanged.slice(source)?, Some(FormulaOrigin::Source(unchanged)))?;

            // A copied control word also needs a separator when the next
            // source command is replaced with letters or removed.
            let tokens = self.tokens();
            let previous = tokens.partition_point(|token| token.span.end < span.start);
            if tokens.get(previous).is_some_and(|token| {
                token.span.start >= cursor && token.span.end == span.start
                    && token.kind == TokenKind::ControlWord
            }) {
                builder.append(" ", None)?;
            }

            if let Some(expansion) = expansion {
                for (&token, hit) in expansion.tokens.iter().zip(expansion.hit_spans()) {
                    let origin = Some(FormulaOrigin::Expansion {
                        invocation: expansion.invocation,
                        token,
                        hit,
                    });
                    if let Some(operator) = token.operator {
                        let prefix = match operator {
                            Operator::Normal => r"\operatorname",
                            Operator::Limits => r"\operatorname*",
                        };
                        builder.append(prefix, origin)?;
                    }
                    builder.append(token.origin.slice(source)?, origin)?;
                    if token.kind == TokenKind::ControlWord {
                        builder.append(" ", None)?;
                    }
                }
            }
            cursor = span.end;
        }
        let tail = SourceRange::new(cursor, body.end);
        builder.append(tail.slice(source)?, Some(FormulaOrigin::Source(tail)))?;
        Some(FormulaInput { latex: Cow::Owned(builder.latex), origins: builder.origins })
    }
}

fn collect_definitions<'a>(
    node: &Node,
    replacements: &mut Vec<(SourceRange, Option<&'a MacroExpansion>)>,
) {
    for child in &node.children {
        if child.kind == NodeKind::MacroDefinition {
            replacements.push((child.span, None));
        }
        collect_definitions(child, replacements);
    }
}

#[derive(Default)]
struct InputBuilder {
    latex: String,
    origins: Vec<FormulaSegment>,
}

impl InputBuilder {
    fn append(&mut self, text: &str, origin: Option<FormulaOrigin>) -> Option<()> {
        let start = self.latex.len();
        if text.len() > MAX_INPUT_BYTES - start {
            return None;
        }
        if !text.is_empty() {
            self.latex.push_str(text);
            if let Some(origin) = origin {
                self.origins.push(FormulaSegment {
                    input: SourceRange::new(start, self.latex.len()),
                    origin,
                });
            }
        }
        Some(())
    }
}
