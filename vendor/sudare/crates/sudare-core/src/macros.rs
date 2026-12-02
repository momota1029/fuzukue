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

pub(crate) struct Definition<'a> {
    pub(crate) arity: usize,
    pub(crate) body: &'a [Token],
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
                    },
                    trail: None,
                    depth: 0,
                })
                .collect::<Vec<_>>(),
        );
    }
    let mut pending = Vec::new();
    expander.push_replacement(name, &pieces, None, 0, &mut pending)?;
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
        pending: &mut Vec<Piece<'a>>,
    ) -> Result<(), DiagnosticKind> {
        if parent.as_deref().is_some_and(|trail| trail.contains(name)) {
            return Err(DiagnosticKind::MacroCycle);
        }
        if depth == MAX_DEPTH {
            return Err(DiagnosticKind::MacroDepthLimit);
        }
        let template = lookup(self.scopes, name).expect("registered macro").body;
        self.spend(1 + template.len())?;
        let trail = Some(Rc::new(Trail { name, parent }));
        // The last stack item is the next token. An expansion can take
        // arguments from tokens already waiting behind its replacement.
        for token in template.iter().rev() {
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
        while let Some(piece) = pending.pop() {
            if piece.token.kind == TokenKind::ControlWord {
                let name = piece.token.origin.slice(self.source).expect("token origin");
                if let Some(definition) = lookup(self.scopes, name) {
                    let arguments = (0..definition.arity)
                        .map(|_| Self::take_group(pending))
                        .collect::<Result<Vec<_>, _>>()?;
                    self.push_replacement(name, &arguments, piece.trail, piece.depth, pending)?;
                    continue;
                }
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
        match token.kind {
            OpenBrace if pairs[index].is_some() => brace_depth += 1,
            CloseBrace if brace_depth > 0 => brace_depth -= 1,
            ControlWord | ControlSymbol => {
                let name = token.origin.slice(source).expect("token origin");
                let spec = command_spec(name, math).ok_or(error)?;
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
