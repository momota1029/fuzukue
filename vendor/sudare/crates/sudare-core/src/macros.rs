use std::{collections::HashMap, rc::Rc};

use crate::parser::{Argument, command_spec, group_pairs};
use crate::{DiagnosticKind, SourceRange, Token, TokenKind};

const MAX_DEPTH: usize = 32;
const CALL_TOKEN_BUDGET: usize = 8_192;
pub(crate) const DOCUMENT_TOKEN_BUDGET: usize = 131_072;

/// A derived token. Its spelling is the source slice at its origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpandedToken {
    pub kind: TokenKind,
    pub origin: SourceRange,
    /// The source argument body when this token came from an original argument.
    pub argument: Option<SourceRange>,
    /// A template token or parameter slot in a macro definition.
    pub definition: Option<SourceRange>,
    /// A declared operator retains its literal body group. Only the renderer
    /// adds the operator command before this opening brace.
    pub(crate) operator: Option<Operator>,
}

/// The derived tokens of one source invocation, in expansion order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroExpansion {
    pub invocation: SourceRange,
    pub tokens: Vec<ExpandedToken>,
}

impl MacroExpansion {
    /// Maps a hit on a uniquely emitted argument token to that token's source.
    /// Template tokens and duplicated argument tokens open the whole invocation.
    pub fn hit_span(&self, index: usize) -> Option<SourceRange> {
        let token = self.tokens.get(index)?;
        let unique = token.argument.is_some()
            && self
                .tokens
                .iter()
                .filter(|other| other.origin == token.origin)
                .take(2)
                .count()
                == 1;
        Some(if unique { token.origin } else { self.invocation })
    }

    pub(crate) fn hit_spans(&self) -> impl Iterator<Item = SourceRange> + '_ {
        let mut counts = HashMap::with_capacity(self.tokens.len());
        for token in &self.tokens {
            *counts.entry(token.origin).or_insert(0usize) += 1;
        }
        self.tokens.iter().map(move |token| {
            if token.argument.is_some() && counts[&token.origin] == 1 {
                token.origin
            } else {
                self.invocation
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operator {
    Normal,
    Limits,
}

pub(crate) struct Definition<'a> {
    pub(crate) arity: usize,
    /// Includes the source braces, so an operator or a single-atom argument
    /// can retain its grouping without inventing source coordinates.
    pub(crate) group: &'a [Token],
    pub(crate) operator: Option<Operator>,
}

pub(crate) type Scopes<'a> = Vec<HashMap<&'a str, Definition<'a>>>;

pub(crate) fn lookup<'a, 's>(scopes: &'s Scopes<'a>, name: &str) -> Option<&'s Definition<'a>> {
    scopes.iter().rev().find_map(|scope| scope.get(name))
}

pub(crate) fn parameter(source: &str, span: SourceRange) -> Option<usize> {
    match span.slice(source)?.as_bytes() {
        [b'#', digit @ b'1'..=b'9'] => Some(usize::from(*digit - b'1')),
        _ => None,
    }
}

#[derive(Clone)]
struct Piece<'a> {
    token: ExpandedToken,
    trail: Option<Rc<Trail<'a>>>,
    depth: usize,
}

// An argument carries the trail it already had. Only newly instantiated template
// tokens inherit the invoking token's trail, so \id{\id{x}} is finite.
struct Trail<'a> {
    name: &'a str,
    parent: Option<Rc<Trail<'a>>>,
}

impl Trail<'_> {
    fn contains(&self, name: &str) -> bool {
        let mut next = Some(self);
        while let Some(frame) = next {
            if frame.name == name {
                return true;
            }
            next = frame.parent.as_deref();
        }
        false
    }
}

pub(crate) struct CallArgument<'a> {
    pub(crate) span: SourceRange,
    pub(crate) tokens: &'a [Token],
}

pub(crate) fn expand<'a>(
    source: &'a str,
    scopes: &Scopes<'a>,
    name: &'a str,
    arguments: &[CallArgument<'a>],
    math: bool,
    previous: Option<&str>,
    document_budget: &mut usize,
) -> Result<Vec<ExpandedToken>, DiagnosticKind> {
    let mut expander = Expander {
        source,
        scopes,
        call_budget: CALL_TOKEN_BUDGET,
        document_budget,
    };
    let mut pieces = Vec::with_capacity(arguments.len());
    for argument in arguments {
        expander.spend(argument.tokens.len())?;
        pieces.push(
            argument
                .tokens
                .iter()
                .map(|token| Piece {
                    token: ExpandedToken {
                        kind: token.kind,
                        origin: token.span,
                        argument: Some(argument.span),
                        definition: None,
                        operator: None,
                    },
                    trail: None,
                    depth: 0,
                })
                .collect::<Vec<_>>(),
        );
    }
    let mut pending = Vec::new();
    let previous = previous.filter(|_| math);
    expander.push_replacement(name, &pieces, None, 0, previous, &mut pending)?;
    let tokens = expander.expand_pending(&mut pending)?;
    validate(source, &tokens, math)?;
    Ok(tokens)
}

struct Expander<'a, 's> {
    source: &'a str,
    scopes: &'s Scopes<'a>,
    call_budget: usize,
    document_budget: &'s mut usize,
}

impl<'a> Expander<'a, '_> {
    fn spend(&mut self, count: usize) -> Result<(), DiagnosticKind> {
        let available = self.call_budget.min(*self.document_budget);
        let spent = count.min(available);
        self.call_budget -= spent;
        *self.document_budget -= spent;
        if spent < count {
            return Err(DiagnosticKind::MacroTokenLimit);
        }
        Ok(())
    }

    fn push_replacement(
        &mut self,
        name: &'a str,
        arguments: &[Vec<Piece<'a>>],
        parent: Option<Rc<Trail<'a>>>,
        depth: usize,
        previous: Option<&str>,
        pending: &mut Vec<Piece<'a>>,
    ) -> Result<(), DiagnosticKind> {
        if parent.as_deref().is_some_and(|trail| trail.contains(name)) {
            return Err(DiagnosticKind::MacroCycle);
        }
        if depth == MAX_DEPTH {
            return Err(DiagnosticKind::MacroDepthLimit);
        }
        let definition = lookup(self.scopes, name).expect("registered macro");
        let operator = definition.operator;
        // In \widetilde\family the accent takes the macro token as its
        // argument. Flattening it to \widetilde\mathcal F loses that boundary.
        let group = definition.group;
        let template =
            if operator.is_some() || (definition.arity == 0 && previous.is_some_and(groups_atom)) {
                group
            } else {
                &group[1..group.len() - 1]
            };
        self.spend(1 + template.len() + usize::from(operator.is_some()))?;
        let trail = Some(Rc::new(Trail { name, parent }));
        // The last stack item is the next token. An expansion can take
        // arguments from tokens already waiting behind its replacement.
        for (index, token) in template.iter().enumerate().rev() {
            if token.kind == TokenKind::Parameter {
                let index = parameter(self.source, token.span).expect("validated parameter");
                let argument = &arguments[index];
                self.spend(argument.len())?;
                pending.extend(argument.iter().rev().cloned().map(|mut piece| {
                    piece.token.definition = piece.token.definition.or(Some(token.span));
                    piece.depth = piece.depth.max(depth + 1);
                    piece
                }));
            } else {
                pending.push(Piece {
                    token: ExpandedToken {
                        kind: token.kind,
                        origin: token.span,
                        argument: None,
                        definition: Some(token.span),
                        operator: if index == 0 { operator } else { None },
                    },
                    trail: trail.clone(),
                    depth: depth + 1,
                });
            }
        }
        Ok(())
    }

    fn expand_pending(
        &mut self,
        pending: &mut Vec<Piece<'a>>,
    ) -> Result<Vec<ExpandedToken>, DiagnosticKind> {
        let mut output = Vec::new();
        let mut previous = None;
        while let Some(piece) = pending.pop() {
            if piece.token.kind == TokenKind::ControlWord {
                let name = piece.token.origin.slice(self.source).expect("token origin");
                if let Some(definition) = lookup(self.scopes, name) {
                    let arguments = (0..definition.arity)
                        .map(|_| Self::take_group(pending))
                        .collect::<Result<Vec<_>, _>>()?;
                    self.push_replacement(
                        name,
                        &arguments,
                        piece.trail,
                        piece.depth,
                        previous,
                        pending,
                    )?;
                    continue;
                }
                previous = Some(name);
            } else if !piece.token.kind.is_trivia() {
                previous = None;
            }
            output.push(piece.token);
        }
        Ok(output)
    }

    fn take_group(pending: &mut Vec<Piece<'a>>) -> Result<Vec<Piece<'a>>, DiagnosticKind> {
        let error = DiagnosticKind::InvalidMacroExpansion;
        while pending.last().is_some_and(|piece| piece.token.kind.is_trivia()) {
            pending.pop();
        }
        if pending.pop().ok_or(error)?.token.kind != TokenKind::OpenBrace {
            return Err(error);
        }

        let mut depth = 1;
        let mut group = Vec::new();
        while let Some(piece) = pending.pop() {
            match piece.token.kind {
                TokenKind::OpenBrace => depth += 1,
                TokenKind::CloseBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(group);
                    }
                }
                _ => {}
            }
            group.push(piece);
        }
        Err(error)
    }
}

fn validate(source: &str, tokens: &[ExpandedToken], math: bool) -> Result<(), DiagnosticKind> {
    use TokenKind::*;

    let error = DiagnosticKind::InvalidMacroExpansion;
    let pairs = group_pairs(tokens.iter().map(|token| token.kind));
    let mut brace_depth = 0;
    for (index, token) in tokens.iter().enumerate() {
        if token.operator.is_some() && !math {
            return Err(error);
        }
        match token.kind {
            OpenBrace if pairs[index].is_some() => brace_depth += 1,
            CloseBrace if brace_depth > 0 => brace_depth -= 1,
            ControlWord | ControlSymbol => {
                let name = token.origin.slice(source).expect("token origin");
                if math && (groups_atom(name) || matches!(name, "\\left" | "\\right" | "\\middle"))
                {
                    // RaTeX consumes just one atom in \mathcal P_i. Keep the
                    // original tokens, including the rest of the text run.
                    // Every nested command and group is still checked below.
                    let atom = tokens[index + 1..].iter().find(|t| !t.kind.is_trivia());
                    if atom.is_none_or(|t| t.kind == CloseBrace) {
                        return Err(error);
                    }
                    continue;
                }
                // Use RaTeX's symbol table for atoms, without admitting arbitrary
                // renderer macros, definitions or commands with side effects.
                let Some(spec) = command_spec(name, math) else {
                    if math && ratex_font::symbols::get_math_symbol(name).is_some() {
                        continue;
                    }
                    return Err(error);
                };
                let mut next = index + 1;
                for argument in spec.arguments {
                    while tokens.get(next).is_some_and(|token| token.kind.is_trivia()) {
                        next += 1;
                    }
                    let expected = argument.token_kind();
                    if tokens.get(next).is_none_or(|token| token.kind != expected) {
                        if matches!(argument, Argument::Required) {
                            return Err(error);
                        }
                        continue;
                    }
                    next = if matches!(argument, Argument::Star) {
                        next + 1
                    } else {
                        pairs[next].ok_or(error)? + 1
                    };
                }
            }
            OpenBrace | CloseBrace | Dollar | Parameter | Verbatim | UnclosedVerbatim
            | RawEnvironment | OpaqueTail => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

// Keep this renderer-specific subset separate from the structural editor's
// group-only argument scanner. In particular, \overset takes two arguments.
fn groups_atom(name: &str) -> bool {
    ratex_parser::functions::FUNCTIONS
        .get(name)
        .is_some_and(|f| {
            f.allowed_in_math
                && f.num_args == 1
                && f.num_optional_args == 0
                && matches!(f.node_type, "font" | "accent" | "mclass")
        })
}
