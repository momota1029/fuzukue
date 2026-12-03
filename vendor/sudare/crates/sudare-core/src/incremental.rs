use crate::lexer::{self, Lexed};
use crate::parser::{self, Checkpoint, Parsed};
use crate::{Diagnostic, DiagnosticKind, Node, Snapshot, SourceEdit, SourceRange, Token, TokenKind};

impl Snapshot {
    pub(crate) fn reparse(&mut self, edit: &SourceEdit) {
        let restart = self
            .checkpoints
            .partition_point(|checkpoint| checkpoint.lex_end <= edit.range.start)
            - 1;
        let start = self.checkpoints[restart];
        let first_suffix = self
            .checkpoints
            .partition_point(|checkpoint| checkpoint.byte < edit.range.end)
            .max(restart + 1);

        // Try nearby old boundaries. A changed definition or exhausted
        // expansion budget can require parsing all the way to EOF.
        for suffix in first_suffix..self.checkpoints.len().min(first_suffix + 3) {
            let end = self.checkpoints[suffix];
            if end.definitions != start.definitions {
                break;
            }
            let new_byte = end.byte - edit.range.end + edit.range.start + edit.replacement.len();
            if new_byte >= self.source.len() {
                break;
            }
            let mut lexed = lexer::lex(&self.source, start.byte, new_byte + 1, start.lex_end);
            let Ok(cut) = lexed.tokens.binary_search_by_key(&new_byte, |token| token.span.start)
            else {
                continue;
            };
            if cut == 0 {
                continue;
            }
            let Some(parsed) = self.parse_region(&lexed, start, Some(cut)) else {
                continue;
            };
            let new_end = *parsed.checkpoints.last().expect("verified cut");
            if new_end.definitions != end.definitions {
                break;
            }
            if new_end.macro_budget != end.macro_budget {
                continue;
            }
            lexed.tokens.truncate(cut);
            self.shift_suffix(suffix, end, new_end);
            self.replace_region(restart, Some((suffix, end)), lexed.tokens, parsed);
            return;
        }

        let lexed = lexer::lex(&self.source, start.byte, self.source.len(), start.lex_end);
        let parsed = self.parse_region(&lexed, start, None).expect("parse through EOF");
        self.replace_region(restart, None, lexed.tokens, parsed);
    }

    fn parse_region(&self, lexed: &Lexed, start: Checkpoint, cut: Option<usize>) -> Option<Parsed> {
        parser::parse(
            &self.source,
            lexed,
            start,
            &self.tokens[..start.tokens],
            &self.definitions[..start.definitions],
            cut,
        )
    }

    fn shift_suffix(&mut self, suffix: usize, old: Checkpoint, new: Checkpoint) {
        if old.byte != new.byte {
            for token in &mut self.tokens[old.tokens..] {
                shift_span(&mut token.span, old, new);
            }
            for node in &mut self.nodes[old.nodes..] {
                shift_node(node, old, new);
            }
            let lexical = lexical_count(&self.diagnostics);
            for diagnostic in &mut self.diagnostics[old.diagnostics + lexical..] {
                shift_span(&mut diagnostic.span, old, new);
            }
            for expansion in &mut self.expansions[old.expansions..] {
                shift_span(&mut expansion.invocation, old, new);
                for token in &mut expansion.tokens {
                    shift_span(&mut token.origin, old, new);
                    if let Some(argument) = &mut token.argument {
                        shift_span(argument, old, new);
                    }
                    if let Some(definition) = &mut token.definition {
                        shift_span(definition, old, new);
                    }
                }
            }
        }
        for site in &mut self.definitions[old.definitions..] {
            shift_span(&mut site.name, old, new);
            site.body = site.body.start - old.tokens + new.tokens
                ..site.body.end - old.tokens + new.tokens;
        }
        for checkpoint in &mut self.checkpoints[suffix + 1..] {
            checkpoint.byte = checkpoint.byte - old.byte + new.byte;
            checkpoint.lex_end = (checkpoint.lex_end - old.byte + new.byte).max(new.lex_end);
            checkpoint.tokens = checkpoint.tokens - old.tokens + new.tokens;
            checkpoint.nodes = checkpoint.nodes - old.nodes + new.nodes;
            checkpoint.diagnostics = checkpoint.diagnostics - old.diagnostics + new.diagnostics;
            checkpoint.expansions = checkpoint.expansions - old.expansions + new.expansions;
        }
    }

    fn replace_region(
        &mut self,
        restart: usize,
        suffix: Option<(usize, Checkpoint)>,
        tokens: Vec<Token>,
        parsed: Parsed,
    ) {
        let start = self.checkpoints[restart];
        let lexical = lexical_count(&self.diagnostics);
        let (suffix, end) = suffix.unwrap_or_else(|| {
            (
                self.checkpoints.len() - 1,
                Checkpoint {
                    tokens: self.tokens.len(),
                    nodes: self.nodes.len(),
                    diagnostics: self.diagnostics.len() - lexical,
                    expansions: self.expansions.len(),
                    definitions: self.definitions.len(),
                    ..Checkpoint::START
                },
            )
        });
        self.tokens.splice(start.tokens..end.tokens, tokens);
        self.nodes.splice(start.nodes..end.nodes, parsed.nodes);
        self.diagnostics.splice(
            start.diagnostics + lexical..end.diagnostics + lexical,
            parsed.diagnostics,
        );
        self.expansions.splice(start.expansions..end.expansions, parsed.expansions);
        self.definitions.splice(start.definitions..end.definitions, parsed.definitions);
        self.checkpoints.splice(restart + 1..suffix + 1, parsed.checkpoints);

        // UnsafeSyntax belongs to lexing and precedes all parser diagnostics.
        match (lexical, lexical_diagnostic(&self.tokens)) {
            (0, Some(diagnostic)) => self.diagnostics.insert(0, diagnostic),
            (1, Some(diagnostic)) => self.diagnostics[0] = diagnostic,
            (1, None) => { self.diagnostics.remove(0); }
            _ => {}
        }
    }
}

pub(crate) fn lexical_diagnostic(tokens: &[Token]) -> Option<Diagnostic> {
    tokens.last().filter(|token| token.kind == TokenKind::OpaqueTail).map(|token| Diagnostic {
        span: token.span,
        kind: DiagnosticKind::UnsafeSyntax,
    })
}

fn lexical_count(diagnostics: &[Diagnostic]) -> usize {
    usize::from(diagnostics.first().is_some_and(|d| d.kind == DiagnosticKind::UnsafeSyntax))
}

fn shift_span(span: &mut SourceRange, old: Checkpoint, new: Checkpoint) {
    // Origins of reused expansions can refer to an unchanged prefix definition.
    if span.start >= old.byte {
        span.start = span.start - old.byte + new.byte;
        span.end = span.end - old.byte + new.byte;
    }
}

fn shift_node(node: &mut Node, old: Checkpoint, new: Checkpoint) {
    shift_span(&mut node.span, old, new);
    for child in &mut node.children {
        shift_node(child, old, new);
    }
}
