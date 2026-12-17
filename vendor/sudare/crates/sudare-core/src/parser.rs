use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    ops::Range,
};

use ratex_parser::{Mode, macro_expander::MacroExpander};

use crate::{
    CommandId, Diagnostic, DiagnosticKind, HeadingLevel, MathKind, Node, NodeKind, OpaqueReason,
    SourceRange, Token, TokenKind,
};

use crate::lexer::Lexed;
use crate::macros::{self, Definition, MacroExpansion, Operator, Scopes};

const MAX_NESTING: usize = 64;
const MACRO_ARGUMENTS: [Argument; 9] = [Argument::Required; 9];
const OPTIONAL_MACRO_ARGUMENTS: [Argument; 9] = {
    let mut arguments = MACRO_ARGUMENTS;
    arguments[0] = Argument::Optional;
    arguments
};

const CHECKPOINT_INTERVAL: usize = 128;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Checkpoint {
    pub(crate) byte: usize,
    pub(crate) lex_end: usize,
    pub(crate) tokens: usize,
    pub(crate) nodes: usize,
    pub(crate) diagnostics: usize,
    pub(crate) expansions: usize,
    pub(crate) definitions: usize,
    pub(crate) macro_budget: usize,
}

impl Checkpoint {
    pub(crate) const START: Self = Self {
        byte: 0,
        lex_end: 0,
        tokens: 0,
        nodes: 0,
        diagnostics: 0,
        expansions: 0,
        definitions: 0,
        macro_budget: macros::DOCUMENT_TOKEN_BUDGET,
    };
}

#[derive(Clone, Debug)]
pub(crate) struct DefinitionSite {
    pub(crate) name: SourceRange,
    pub(crate) body: Range<usize>,
    arity: usize,
    operator: Option<Operator>,
}

impl DefinitionSite {
    fn definition<'a>(&self, tokens: &'a [Token]) -> Definition<'a> {
        Definition {
            arity: self.arity,
            group: &tokens[self.body.start - 1..=self.body.end],
            operator: self.operator,
        }
    }
}

pub(crate) struct Parsed {
    pub(crate) nodes: Vec<Node>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) expansions: Vec<MacroExpansion>,
    pub(crate) definitions: Vec<DefinitionSite>,
    pub(crate) checkpoints: Vec<Checkpoint>,
}

/// Parse from a top-level checkpoint. A trial cut has at least one real token
/// after it and succeeds only if all prefix items finish without reading past it.
pub(crate) fn parse(
    source: &str,
    lexed: &Lexed,
    start: Checkpoint,
    prefix_tokens: &[Token],
    definitions: &[DefinitionSite],
    cut: Option<usize>,
) -> Option<Parsed> {
    let tokens = &lexed.tokens;
    let mut parser = Parser::new(source, tokens, start);
    for site in definitions {
        parser.inherit(site, prefix_tokens);
    }
    let mut nodes = Vec::new();
    let mut checkpoints = Vec::new();
    let mut index = 0;
    let mut last_checkpoint = 0;
    while index < cut.unwrap_or(tokens.len()) {
        let (node, end) = parser.item(index, tokens.len(), Context::default());
        nodes.push(node);
        index = end;
        if index < tokens.len()
            && parser.observed.get() <= index
            && (index - last_checkpoint >= CHECKPOINT_INTERVAL || cut == Some(index))
        {
            checkpoints.push(Checkpoint {
                byte: tokens[index].span.start,
                lex_end: lexed.frontier(index, tokens[index].span.start, start.lex_end),
                tokens: start.tokens + index,
                nodes: start.nodes + nodes.len(),
                diagnostics: start.diagnostics + parser.diagnostics.len(),
                expansions: start.expansions + parser.expansions.len(),
                definitions: start.definitions + parser.definitions.len(),
                macro_budget: parser.macro_budget,
            });
            last_checkpoint = index;
        }
    }
    if cut.is_some_and(|cut| index != cut || last_checkpoint != cut) {
        return None;
    }
    Some(Parsed {
        nodes,
        diagnostics: parser.diagnostics,
        expansions: parser.expansions,
        definitions: parser.definitions,
        checkpoints,
    })
}

/// Square brackets can nest, but brackets inside braces cannot close an outer option.
pub(crate) fn group_pairs(tokens: impl ExactSizeIterator<Item = TokenKind>) -> Vec<Option<usize>> {
    use TokenKind::*;

    let mut pairs = vec![None; tokens.len()];
    let mut braces = Vec::new();
    let mut brackets = Vec::new();
    for (index, kind) in tokens.enumerate() {
        match kind {
            OpenBrace => braces.push((index, brackets.len())),
            CloseBrace => {
                if let Some((open, floor)) = braces.pop() {
                    brackets.truncate(floor);
                    pairs[open] = Some(index);
                } else {
                    brackets.clear();
                }
            }
            OpenBracket => brackets.push(index),
            CloseBracket => {
                let floor = braces.last().map_or(0, |&(_, floor)| floor);
                if brackets.len() > floor {
                    pairs[brackets.pop().unwrap()] = Some(index);
                }
            }
            _ => {}
        }
    }
    pairs
}

struct DefSignature {
    name: usize,
    arity: usize,
    body: Range<usize>,
    end: usize,
    /// Parameters are `#1#2...` without delimiters.
    plain: bool,
}

#[derive(Clone, Copy, Default)]
struct Context {
    depth: usize,
    math: bool,
}

impl Context {
    fn nested(self) -> Self {
        Self {
            depth: self.depth + 1,
            ..self
        }
    }
}

struct Parser<'a> {
    source: &'a str,
    tokens: &'a [Token],
    pairs: Vec<Option<usize>>,
    diagnostics: Vec<Diagnostic>,
    scopes: Scopes<'a>,
    renderer_names: OnceCell<MacroExpander<'static>>,
    expansions: Vec<MacroExpansion>,
    definitions: Vec<DefinitionSite>,
    token_base: usize,
    macro_budget: usize,
    // Exclusive token frontier, including failed tests at the input limit.
    observed: Cell<usize>,
}

/// Expand calls in host-discovered math (e.g. rows inside opaque environments).
/// Walk the original snapshot in source order so only preceding top-level
/// definitions are visible and all rows share one expansion budget.
pub struct MathExpander<'a> {
    doc: &'a crate::Snapshot,
    remaining: &'a [DefinitionSite],
    parser: Option<Parser<'a>>,
}

impl crate::Snapshot {
    pub fn math_expander(&self) -> MathExpander<'_> {
        MathExpander {
            doc: self,
            remaining: &self.definitions,
            parser: None,
        }
    }
}

impl MathExpander<'_> {
    /// Return the invocation span and its renderer text, or None for a
    /// non-macro. Never take arguments beyond the enclosing formula.
    pub fn expand_at(
        &mut self,
        command: SourceRange,
        end: usize,
    ) -> Result<Option<(SourceRange, String)>, DiagnosticKind> {
        let doc = self.doc;
        let tokens = doc.tokens();
        if self.parser.is_none()
            && self
                .remaining
                .first()
                .is_none_or(|d| d.name.start >= command.start)
        {
            return Ok(None);
        }
        let parser = self
            .parser
            .get_or_insert_with(|| Parser::new(doc.source(), tokens, Checkpoint::START));
        while let Some((site, rest)) = self.remaining.split_first() {
            if tokens[site.body.end].span.end > command.start {
                break;
            }
            parser.inherit(site, tokens);
            self.remaining = rest;
        }
        let Some(name) = command.slice(doc.source()) else {
            return Ok(None);
        };
        let Some(arity) = macros::lookup(&parser.scopes, name).map(|d| d.arity) else {
            return Ok(None);
        };
        let index = tokens.partition_point(|t| t.span.start < command.start);
        let limit = tokens.partition_point(|t| t.span.end <= end);
        if index >= limit || tokens[index].span != command {
            return Ok(None);
        }
        let (call, _) = parser
            .expand_call(index, limit, true, name, arity)
            .map_err(|(_, e)| e)?;
        let text = doc
            .serialize_formula(call.invocation, vec![(call.invocation, Some(&call))])
            .ok_or(DiagnosticKind::MacroTokenLimit)?;
        Ok(Some((call.invocation, text.into_latex().into_owned())))
    }
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, tokens: &'a [Token], start: Checkpoint) -> Self {
        Self {
            source,
            tokens,
            pairs: group_pairs(tokens.iter().map(|token| token.kind)),
            scopes: vec![HashMap::new()],
            renderer_names: OnceCell::new(),
            expansions: Vec::new(),
            definitions: Vec::new(),
            token_base: start.tokens,
            macro_budget: start.macro_budget,
            diagnostics: Vec::new(),
            observed: Cell::new(0),
        }
    }

    fn inherit(&mut self, site: &DefinitionSite, tokens: &'a [Token]) {
        self.scopes[0].insert(
            site.name
                .slice(self.source)
                .expect("definition in snapshot"),
            site.definition(tokens),
        );
    }

    fn nodes(&mut self, mut index: usize, limit: usize, context: Context) -> Vec<Node> {
        let mut nodes = Vec::new();
        while index < limit {
            let (node, end) = self.item(index, limit, context);
            nodes.push(node);
            index = end;
        }
        nodes
    }

    fn scoped_nodes(&mut self, index: usize, limit: usize, context: Context) -> Vec<Node> {
        self.scopes.push(Default::default());
        let nodes = self.nodes(index, limit, context);
        self.scopes.pop();
        nodes
    }

    fn item(&mut self, index: usize, limit: usize, context: Context) -> (Node, usize) {
        use TokenKind::*;

        let kind = self.tokens[index].kind;
        match kind {
            OpenBrace => self.group(index, limit, context),
            Dollar | ControlSymbol if !context.math && self.math_open(index, limit).is_some() => {
                self.math(index, limit, context)
            }
            ControlWord | ControlSymbol => self.command(index, limit, context),
            UnclosedVerbatim => self.problem(
                index,
                index + 1,
                OpaqueReason::Verbatim,
                DiagnosticKind::UnclosedVerbatim,
            ),
            Verbatim => self.opaque(index, index + 1, OpaqueReason::Verbatim),
            RawEnvironment => self.opaque(index, index + 1, OpaqueReason::UnknownEnvironment),
            OpaqueTail => self.opaque(index, index + 1, OpaqueReason::UnsafeTail),
            CloseBrace | Dollar => self.problem(
                index,
                index + 1,
                OpaqueReason::Malformed,
                DiagnosticKind::UnexpectedDelimiter,
            ),
            _ => {
                let node_kind = if kind.is_trivia() {
                    NodeKind::Trivia
                } else {
                    NodeKind::Text
                };
                self.node(index, index + 1, node_kind, Vec::new())
            }
        }
    }

    fn group(&mut self, index: usize, limit: usize, context: Context) -> (Node, usize) {
        let Some(close) = self.paired_close(index, limit) else {
            return self.problem(
                index,
                limit,
                OpaqueReason::Malformed,
                DiagnosticKind::UnclosedGroup,
            );
        };
        if context.depth == MAX_NESTING {
            return self.nesting_limit(index, close + 1);
        }
        let children = self.scoped_nodes(index + 1, close, context.nested());
        self.node(index, close + 1, NodeKind::Group, children)
    }

    fn command(&mut self, index: usize, limit: usize, context: Context) -> (Node, usize) {
        let name = self.text(index);
        match name {
            "\\newcommand" | "\\renewcommand" | "\\DeclareMathOperator"
            | "\\def" | "\\gdef" | "\\edef" | "\\xdef" => {
                return self.macro_definition(index, limit);
            }
            "\\DeclarePairedDelimiter" | "\\DeclarePairedDelimiterX" => {
                return match self.declaration_end(index, limit) {
                    Some(end) => self.node(index, end, NodeKind::MacroDefinition, Vec::new()),
                    None => self.problem(
                        index,
                        limit,
                        OpaqueReason::UnknownCommand,
                        DiagnosticKind::UnclosedGroup,
                    ),
                };
            }
            "\\begin" => {
                return match self.environment_end(index, limit) {
                    Some(end) => self.opaque(index, end, OpaqueReason::UnknownEnvironment),
                    None => self.problem(
                        index,
                        limit,
                        OpaqueReason::UnknownEnvironment,
                        DiagnosticKind::UnclosedEnvironment,
                    ),
                };
            }
            "\\end" => {
                return self.problem(
                    index,
                    limit,
                    OpaqueReason::UnknownEnvironment,
                    DiagnosticKind::UnclosedEnvironment,
                );
            }
            "\\(" | "\\[" | "\\)" | "\\]" | "\\" => {
                return self.problem(
                    index,
                    index + 1,
                    OpaqueReason::Malformed,
                    DiagnosticKind::UnexpectedDelimiter,
                );
            }
            _ => {}
        }

        if let Some(definition) = macros::lookup(&self.scopes, name) {
            let arity = definition.arity;
            return self.macro_call(index, limit, context, name, arity);
        }

        let Some(spec) = command_spec(name, context.math) else {
            return match self.unknown_arguments(index + 1, limit) {
                Some(end) => self.opaque(index, end, OpaqueReason::UnknownCommand),
                None => self.problem(
                    index,
                    limit,
                    OpaqueReason::UnknownCommand,
                    DiagnosticKind::UnclosedGroup,
                ),
            };
        };
        let (arguments, end) = match self.scan_arguments(index + 1, limit, spec.arguments) {
            Ok(result) => result,
            Err((end, diagnostic)) => {
                return self.problem(index, end, OpaqueReason::Malformed, diagnostic);
            }
        };
        let children = arguments
            .into_iter()
            .map(|open| self.group(open, end, context).0)
            .collect();
        self.node(index, end, spec.kind, children)
    }

    fn macro_definition(&mut self, index: usize, limit: usize) -> (Node, usize) {
        let Some((name, arity, body, end)) = self.scan_definition(index, limit) else {
            let end = self.rejected_definition_end(index, limit);
            return self.problem(
                index,
                end,
                OpaqueReason::MacroExpansion,
                DiagnosticKind::InvalidMacroDefinition,
            );
        };
        self.bind(index, name, arity, body);
        self.node(index, end, NodeKind::MacroDefinition, Vec::new())
    }

    /// A rejected definition only hides its own source, unless it may change the
    /// meaning of a user macro that is already visible. Then the rest of the scope
    /// stays visible as source, because later calls could consume other arguments.
    fn rejected_definition_end(&self, index: usize, limit: usize) -> usize {
        if self.text(index) == "\\DeclareMathOperator" {
            return self.declaration_end(index, limit).unwrap_or(limit);
        }
        let local = self.definition_extent(index, limit);
        // A rejected `\newcommand` never changes an existing macro.
        let changes_meaning = self.text(index) != "\\newcommand";
        match self.definition_target(index, limit) {
            Some(name) if changes_meaning && macros::lookup(&self.scopes, name).is_some() => limit,
            _ => local,
        }
    }

    /// The control word a definition command is about, when it can be read.
    fn definition_target(&self, index: usize, limit: usize) -> Option<&'a str> {
        let name = if matches!(self.text(index), "\\newcommand" | "\\renewcommand") {
            self.definition_head(index, limit)?.0
        } else {
            self.def_signature(index, limit)?.name
        };
        Some(self.text(name))
    }

    /// The source a definition command covers, as far as it can be told locally.
    fn definition_extent(&self, index: usize, limit: usize) -> usize {
        let extent = if matches!(self.text(index), "\\newcommand" | "\\renewcommand") {
            self.definition_head(index, limit)
                .and_then(|(_, after)| self.definition_tail_end(after, limit))
                .or_else(|| self.unknown_definition_end(index, limit))
                // An unclosed group swallows the rest of its scope.
                .unwrap_or(limit)
        } else {
            self.def_signature(index, limit)
                .map_or(index + 1, |def| def.end)
        };
        extent.max(index + 1)
    }

    /// `\newcommand{\name}`, `\newcommand*{\name}` and `\newcommand\name`.
    /// Returns the name token and the first token after it.
    fn definition_head(&self, index: usize, limit: usize) -> Option<(usize, usize)> {
        let mut next = self.skip_trivia(index + 1, limit);
        if self.at(next, limit, TokenKind::Star) {
            next = self.skip_trivia(next + 1, limit);
        }
        let (name, after) = if self.at(next, limit, TokenKind::OpenBrace) {
            let close = self.paired_close(next, limit)?;
            (self.single_item(next, close)?, close + 1)
        } else {
            (next, next + 1)
        };
        self.at(name, limit, TokenKind::ControlWord)
            .then_some((name, after))
    }

    /// `[n]` and the body group after a definition name.
    fn definition_tail_end(&self, after: usize, limit: usize) -> Option<usize> {
        let mut end = after;
        let next = self.skip_trivia(end, limit);
        if self.at(next, limit, TokenKind::OpenBracket) {
            end = self.paired_close(next, limit)? + 1;
        }
        let next = self.skip_trivia(end, limit);
        if self.at(next, limit, TokenKind::OpenBracket) {
            end = self.paired_close(next, limit)? + 1;
        }
        let next = self.skip_trivia(end, limit);
        self.at(next, limit, TokenKind::OpenBrace)
            .then(|| self.paired_close(next, limit).map(|close| close + 1))?
    }

    fn declaration_end(&self, index: usize, limit: usize) -> Option<usize> {
        let mut start = self.skip_trivia(index + 1, limit);
        if self.at(start, limit, TokenKind::Star) {
            start = self.skip_trivia(start + 1, limit);
        }
        if self.at(start, limit, TokenKind::ControlWord) {
            start += 1;
        }
        self.unknown_arguments(start, limit)
    }

    /// `\def\name#1#2{body}` without delimiters supported only.
    fn def_signature(&self, index: usize, limit: usize) -> Option<DefSignature> {
        let name = self.skip_trivia(index + 1, limit);
        if !self.at(name, limit, TokenKind::ControlWord) {
            return None;
        }
        let mut next = name + 1;
        let mut arity = 0;
        let mut plain = true;
        loop {
            if next >= limit {
                self.observe(limit);
                return None;
            }
            match self.tokens[next].kind {
                TokenKind::OpenBrace => break,
                TokenKind::Parameter => {
                    plain &= macros::parameter(self.source, self.tokens[next].span) == Some(arity);
                    arity += 1;
                }
                kind if kind.is_trivia() => plain &= arity == 0,
                TokenKind::Dollar
                | TokenKind::CloseBrace
                | TokenKind::OpaqueTail
                | TokenKind::Verbatim
                | TokenKind::UnclosedVerbatim
                | TokenKind::RawEnvironment => return None,
                _ => plain = false,
            }
            next += 1;
        }
        self.observe(next);
        let close = self.paired_close(next, limit)?;
        Some(DefSignature {
            name,
            arity,
            body: next + 1..close,
            end: close + 1,
            plain: plain && arity <= 9,
        })
    }

    fn scan_definition(
        &self,
        index: usize,
        limit: usize,
    ) -> Option<(usize, usize, Range<usize>, usize)> {
        let command = self.text(index);
        let (name_index, arity, body, end) = if matches!(command, "\\def" | "\\gdef") {
            // A global definition only matches the local one at the top level.
            if command == "\\gdef" && self.scopes.len() != 1 {
                return None;
            }
            let def = self.def_signature(index, limit).filter(|def| def.plain)?;
            (def.name, def.arity, def.body, def.end)
        } else if command == "\\DeclareMathOperator" {
            let (name, after) = self.definition_head(index, limit)?;
            let (groups, end) = self.scan_arguments(after, limit, &[Argument::Required]).ok()?;
            let body = groups[0] + 1..end - 1;
            if self.skip_trivia(body.start, body.end) == body.end {
                return None;
            }
            (name, 0, body, end)
        } else if matches!(command, "\\newcommand" | "\\renewcommand") {
            let (name_index, after) = self.definition_head(index, limit)?;
            let (groups, end) = self
                .scan_arguments(after, limit, &[Argument::Optional, Argument::Required])
                .ok()?;
            let arity = if groups.len() == 2 {
                self.macro_arity(groups[0], limit)?
            } else {
                0
            };
            (
                name_index,
                arity,
                groups[groups.len() - 1] + 1..end - 1,
                end,
            )
        } else {
            return None;
        };
        let name = self.text(name_index);
        let defined = macros::lookup(&self.scopes, name).is_some();
        let known = || {
            command_spec(name, true).is_some()
                || command_spec(name, false).is_some()
                || self
                    .renderer_names
                    .get_or_init(|| MacroExpander::new("", Mode::Math))
                    .is_defined(name)
        };
        let structural = matches!(
            name,
            "\\newcommand"
                | "\\renewcommand"
                | "\\DeclareMathOperator"
                | "\\begin"
                | "\\end"
                | "\\def"
                | "\\gdef"
                | "\\edef"
                | "\\xdef"
                | "\\let"
                | "\\left"
                | "\\right"
                | "\\middle"
                | "\\verb"
        );
        // Plain `\newcommand` must not shadow a name another reader already gives
        // a meaning to. A renewal or `\def` may, as the user macro wins everywhere.
        let accepted = if command == "\\DeclareMathOperator" {
            // Package aliases such as \argmax can also be RaTeX shortcuts.
            // Bind the author's spelling, but never replace a syntax primitive.
            !defined
                && !structural
                && command_spec(name, true).is_none()
                && command_spec(name, false).is_none()
                && !ratex_parser::functions::FUNCTIONS.contains_key(name)
                && ratex_font::symbols::get_math_symbol(name).is_none()
        } else if command == "\\newcommand" {
            !defined && !structural && !known()
        } else {
            !structural
        };
        if !accepted {
            return None;
        }
        if self.tokens[body.clone()].iter().any(|token| {
            token.kind == TokenKind::Parameter
                && macros::parameter(self.source, token.span).is_none_or(|index| index >= arity)
        }) {
            return None;
        }
        Some((name_index, arity, body, end))
    }

    fn bind(&mut self, index: usize, name: usize, arity: usize, body: Range<usize>) {
        let operator = (self.text(index) == "\\DeclareMathOperator").then(|| {
            if self.tokens[self.skip_trivia(index + 1, name)].kind == TokenKind::Star {
                Operator::Limits
            } else {
                Operator::Normal
            }
        });
        let mut site = DefinitionSite {
            name: self.tokens[name].span,
            arity,
            body,
            operator,
        };
        let definition = site.definition(self.tokens);
        if self.scopes.len() == 1 {
            site.body.start += self.token_base;
            site.body.end += self.token_base;
            self.definitions.push(site);
        }
        let name = self.text(name);
        self.scopes
            .last_mut()
            .expect("macro scope")
            .insert(name, definition);
    }

    fn macro_arity(&self, open: usize, limit: usize) -> Option<usize> {
        let close = self.paired_close(open, limit)?;
        match self.text(self.single_item(open, close)?).as_bytes() {
            [digit @ b'0'..=b'9'] => Some(usize::from(*digit - b'0')),
            _ => None,
        }
    }

    fn renewal_signature(
        &self,
        index: usize,
        limit: usize,
    ) -> Option<(&'a str, &'static [Argument], usize)> {
        use Argument::{Optional, Required};

        let mut name = self.skip_trivia(index + 1, limit);
        if self.at(name, limit, TokenKind::Star) {
            name = self.skip_trivia(name + 1, limit);
        }
        let (name, after_name) = if self.at(name, limit, TokenKind::OpenBrace) {
            let close = self.paired_close(name, limit)?;
            (self.single_item(name, close)?, close + 1)
        } else {
            (name, name + 1)
        };
        if !self.at(name, limit, TokenKind::ControlWord) {
            return None;
        }
        let (groups, end) = self
            .scan_arguments(after_name, limit, &[Optional, Optional, Required])
            .ok()?;
        let arity = if groups.len() > 1 {
            self.macro_arity(groups[0], limit)?
        } else {
            0
        };
        let arguments = if groups.len() == 3 {
            if arity == 0 {
                return None;
            }
            &OPTIONAL_MACRO_ARGUMENTS[..arity]
        } else {
            &MACRO_ARGUMENTS[..arity]
        };
        Some((self.text(name), arguments, end))
    }

    fn single_item(&self, open: usize, close: usize) -> Option<usize> {
        let item = self.skip_trivia(open + 1, close);
        (item < close && self.skip_trivia(item + 1, close) == close).then_some(item)
    }

    fn macro_call(
        &mut self,
        index: usize,
        limit: usize,
        context: Context,
        name: &'a str,
        arity: usize,
    ) -> (Node, usize) {
        match self.expand_call(index, limit, context.math, name, arity) {
            Ok((call, end)) => {
                self.expansions.push(call);
                self.node(index, end, NodeKind::MacroCall, Vec::new())
            }
            Err((end, kind)) => self.problem(index, end, OpaqueReason::MacroExpansion, kind),
        }
    }

    fn expand_call(
        &mut self,
        index: usize,
        limit: usize,
        math: bool,
        name: &'a str,
        arity: usize,
    ) -> Result<(MacroExpansion, usize), (usize, DiagnosticKind)> {
        let (groups, end) = self.scan_arguments(index + 1, limit, &MACRO_ARGUMENTS[..arity])?;
        let arguments = groups
            .into_iter()
            .map(|open| {
                let close = self.pairs[open].expect("scanned argument");
                macros::CallArgument {
                    span: SourceRange::new(
                        self.tokens[open].span.end,
                        self.tokens[close].span.start,
                    ),
                    tokens: &self.tokens[open + 1..close],
                }
            })
            .collect::<Vec<_>>();
        let previous = self.tokens[..index]
            .iter()
            .rev()
            .find(|t| !t.kind.is_trivia())
            .filter(|t| t.kind == TokenKind::ControlWord)
            .and_then(|t| t.span.slice(self.source));
        let tokens = macros::expand(
            self.source,
            &self.scopes,
            name,
            &arguments,
            math,
            previous,
            &mut self.macro_budget,
        ).map_err(|kind| (end, kind))?;
        Ok((MacroExpansion { invocation: self.span(index, end), tokens }, end))
    }

    fn scan_arguments(
        &self,
        mut end: usize,
        limit: usize,
        spec: &[Argument],
    ) -> Result<(Vec<usize>, usize), (usize, DiagnosticKind)> {
        let mut arguments = Vec::new();
        for argument in spec {
            let next = self.skip_trivia(end, limit);
            if !self.at(next, limit, argument.token_kind()) {
                if matches!(argument, Argument::Required) {
                    return Err((end, DiagnosticKind::MissingArgument));
                }
                continue;
            }
            if matches!(argument, Argument::Star) {
                end = next + 1;
                continue;
            }
            let close = self
                .paired_close(next, limit)
                .ok_or((limit, DiagnosticKind::UnclosedGroup))?;
            arguments.push(next);
            end = close + 1;
        }
        Ok((arguments, end))
    }

    fn unknown_arguments(&self, mut end: usize, limit: usize) -> Option<usize> {
        loop {
            let next = self.skip_trivia(end, limit);
            if !self.at(next, limit, TokenKind::OpenBrace)
                && !self.at(next, limit, TokenKind::OpenBracket)
            {
                return Some(end);
            }
            if self.at(next, limit, TokenKind::OpenBracket) {
                // A lone `[` after an unknown command is a bracket atom such as
                // the start of `[0,1)`, not an optional argument.
                let Some(close) = self.paired_close(next, limit) else {
                    return Some(end);
                };
                end = close + 1;
                continue;
            }
            end = self.paired_close(next, limit)? + 1;
        }
    }

    fn environment_end(&self, index: usize, limit: usize) -> Option<usize> {
        let (name, mut next) = self.environment_name(index + 1, limit)?;
        let mut names = vec![name];
        while next < limit {
            match self.tokens[next].kind {
                TokenKind::OpenBrace => next = self.paired_close(next, limit)? + 1,
                TokenKind::OpaqueTail | TokenKind::CloseBrace => return None,
                TokenKind::ControlWord | TokenKind::ControlSymbol => match self.text(next) {
                    "\\begin" => {
                        let (name, end) = self.environment_name(next + 1, limit)?;
                        names.push(name);
                        next = end;
                    }
                    "\\end" => {
                        let (name, end) = self.environment_name(next + 1, limit)?;
                        if names.pop()? != name {
                            return None;
                        }
                        if names.is_empty() {
                            return Some(end);
                        }
                        next = end;
                    }
                    _ => next = self.protected_command_end(next, limit, false)?,
                },
                _ => next += 1,
            }
        }
        None
    }

    fn environment_name(&self, index: usize, limit: usize) -> Option<(&str, usize)> {
        let open = self.skip_trivia(index, limit);
        if !self.at(open, limit, TokenKind::OpenBrace) {
            return None;
        }
        let close = self.paired_close(open, limit)?;
        let name = &self.source[self.tokens[open].span.end..self.tokens[close].span.start];
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"*-_@:".contains(&b))
        {
            return None;
        }
        Some((name, close + 1))
    }

    fn math(&mut self, index: usize, limit: usize, context: Context) -> (Node, usize) {
        let (kind, open_end) = self.math_open(index, limit).unwrap();
        // Boundary scanning sees the same local definitions as the body parse.
        // Discard its temporary bindings before parsing the confirmed body.
        self.scopes.push(Default::default());
        let boundary = self.math_end(open_end, limit, kind);
        self.scopes.pop();
        let Some((close, end)) = boundary else {
            return self.problem(
                index,
                limit,
                OpaqueReason::Malformed,
                DiagnosticKind::UnclosedMath,
            );
        };
        if context.depth == MAX_NESTING {
            return self.nesting_limit(index, end);
        }
        let children = self.scoped_nodes(
            open_end,
            close,
            Context {
                math: true,
                ..context.nested()
            },
        );
        self.node(index, end, NodeKind::Math(kind), children)
    }

    fn math_open(&self, index: usize, limit: usize) -> Option<(MathKind, usize)> {
        let (kind, width) = match self.text(index) {
            "$" if self.at(index + 1, limit, TokenKind::Dollar) => (MathKind::DisplayDollar, 2),
            "$" => (MathKind::InlineDollar, 1),
            "\\(" => (MathKind::Parentheses, 1),
            "\\[" => (MathKind::Brackets, 1),
            _ => return None,
        };
        Some((kind, index + width))
    }

    fn math_end(
        &mut self,
        mut index: usize,
        limit: usize,
        math: MathKind,
    ) -> Option<(usize, usize)> {
        use MathKind::*;
        use TokenKind::*;

        // Unsupported renewals still determine which delimiters belong to their arguments.
        let mut boundary_signatures = HashMap::new();
        while index < limit {
            match self.tokens[index].kind {
                Dollar if math == InlineDollar => return Some((index, index + 1)),
                Dollar if math == DisplayDollar && self.at(index + 1, limit, Dollar) => {
                    return Some((index, index + 2));
                }
                ControlWord | ControlSymbol => {
                    let name = self.text(index);
                    index = match (math, name) {
                        (Parentheses, "\\)") | (Brackets, "\\]") => {
                            return Some((index, index + 1));
                        }
                        (_, "\\begin") => self.environment_end(index, limit)?,
                        (_, "\\end") => return None,
                        (_, "\\def" | "\\gdef" | "\\edef" | "\\xdef") => {
                            if let Some((name, arity, body, end)) =
                                self.scan_definition(index, limit)
                            {
                                self.bind(index, name, arity, body);
                                boundary_signatures.remove(self.text(name));
                                end
                            } else {
                                self.def_signature(index, limit)?.end
                            }
                        }
                        (_, "\\newcommand" | "\\renewcommand" | "\\DeclareMathOperator") => {
                            if let Some((name, arity, body, end)) =
                                self.scan_definition(index, limit)
                            {
                                self.bind(index, name, arity, body);
                                boundary_signatures.remove(self.text(name));
                                end
                            } else if name == "\\renewcommand" {
                                let (name, arguments, end) =
                                    self.renewal_signature(index, limit)?;
                                boundary_signatures.insert(name, arguments);
                                end
                            } else {
                                self.unknown_definition_end(index, limit)?
                            }
                        }
                        _ => match boundary_signatures.get(name) {
                            Some(arguments) => {
                                self.protected_arguments_end(index, limit, arguments)?
                            }
                            None => self.protected_command_end(index, limit, true)?,
                        },
                    };
                }
                OpenBrace => index = self.paired_close(index, limit)? + 1,
                OpaqueTail | CloseBrace => return None,
                _ => index += 1,
            }
        }
        None
    }

    fn protected_command_end(&self, index: usize, limit: usize, math: bool) -> Option<usize> {
        let name = self.text(index);
        let arguments = if let Some(definition) = macros::lookup(&self.scopes, name) {
            &MACRO_ARGUMENTS[..definition.arity]
        } else if let Some(spec) = command_spec(name, math) {
            spec.arguments
        } else if matches!(name, "\\newcommand" | "\\renewcommand") {
            return self.unknown_definition_end(index, limit);
        } else {
            return self.unknown_arguments(index + 1, limit);
        };
        self.protected_arguments_end(index, limit, arguments)
    }

    fn protected_arguments_end(
        &self,
        index: usize,
        limit: usize,
        arguments: &[Argument],
    ) -> Option<usize> {
        match self.scan_arguments(index + 1, limit, arguments) {
            Ok((_, end)) | Err((end, DiagnosticKind::MissingArgument)) => Some(end),
            Err(_) => None,
        }
    }

    fn unknown_definition_end(&self, index: usize, limit: usize) -> Option<usize> {
        let next = self.skip_trivia(index + 1, limit);
        let start = if self.at(next, limit, TokenKind::Star) {
            next + 1
        } else {
            index + 1
        };
        self.unknown_arguments(start, limit)
    }

    fn paired_close(&self, index: usize, limit: usize) -> Option<usize> {
        let close = self.pairs[index].filter(|&close| close < limit);
        self.observe(close.unwrap_or(limit));
        close
    }

    fn skip_trivia(&self, mut index: usize, limit: usize) -> usize {
        while index < limit && self.tokens[index].kind.is_trivia() {
            index += 1;
        }
        self.observe(index);
        index
    }

    fn at(&self, index: usize, limit: usize, kind: TokenKind) -> bool {
        self.observe(index);
        index < limit && self.tokens[index].kind == kind
    }

    fn observe(&self, index: usize) {
        self.observed.set(self.observed.get().max(index + 1));
    }

    fn text(&self, index: usize) -> &'a str {
        let span = self.tokens[index].span;
        &self.source[span.start..span.end]
    }

    fn node(&self, start: usize, end: usize, kind: NodeKind, children: Vec<Node>) -> (Node, usize) {
        let span = self.span(start, end);
        (
            Node {
                kind,
                span,
                children,
            },
            end,
        )
    }

    fn span(&self, start: usize, end: usize) -> SourceRange {
        SourceRange::new(self.tokens[start].span.start, self.tokens[end - 1].span.end)
    }

    fn opaque(&self, start: usize, end: usize, reason: OpaqueReason) -> (Node, usize) {
        self.node(start, end, NodeKind::Opaque(reason), Vec::new())
    }

    fn problem(
        &mut self,
        start: usize,
        end: usize,
        reason: OpaqueReason,
        kind: DiagnosticKind,
    ) -> (Node, usize) {
        self.diagnostics.push(Diagnostic {
            span: self.span(start, end),
            kind,
        });
        self.opaque(start, end, reason)
    }

    fn nesting_limit(&mut self, start: usize, end: usize) -> (Node, usize) {
        self.problem(
            start,
            end,
            OpaqueReason::NestingLimit,
            DiagnosticKind::NestingLimit,
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Argument {
    Star,
    Optional,
    Required,
}

impl Argument {
    pub(crate) fn token_kind(self) -> TokenKind {
        match self {
            Self::Star => TokenKind::Star,
            Self::Optional => TokenKind::OpenBracket,
            Self::Required => TokenKind::OpenBrace,
        }
    }
}

pub(crate) struct CommandSpec {
    pub(crate) kind: NodeKind,
    pub(crate) arguments: &'static [Argument],
}

pub(crate) fn command_spec(name: &str, math: bool) -> Option<CommandSpec> {
    use Argument::*;
    use CommandId::*;
    use HeadingLevel::*;
    use NodeKind::{Command, Heading};

    let (kind, arguments): (_, &[_]) = match name {
        "\\chapter" if !math => (Heading(Chapter), &[Star, Optional, Required]),
        "\\section" if !math => (Heading(Section), &[Star, Optional, Required]),
        "\\subsection" if !math => (Heading(Subsection), &[Star, Optional, Required]),
        "\\subsubsection" if !math => (Heading(Subsubsection), &[Star, Optional, Required]),
        "\\paragraph" if !math => (Heading(Paragraph), &[Star, Optional, Required]),
        "\\subparagraph" if !math => (Heading(Subparagraph), &[Star, Optional, Required]),
        "\\textbf" | "\\textit" | "\\emph" | "\\texttt" => (Command(TextFormatting), &[Required]),
        "\\%" | "\\$" | "\\&" | "\\#" | "\\_" | "\\{" | "\\}" | "\\ " | "\\\\" => {
            (Command(TextSymbol), &[])
        }
        "\\frac" | "\\dfrac" | "\\tfrac" if math => (Command(Fraction), &[Required, Required]),
        "\\sqrt" if math => (Command(Root), &[Optional, Required]),
        "\\operatorname" if math => (Command(MathFormatting), &[Star, Required]),
        "\\mathbf" | "\\mathrm" | "\\mathit" | "\\mathcal" | "\\text" if math => {
            (Command(MathFormatting), &[Required])
        }
        "\\alpha" | "\\beta" | "\\gamma" | "\\delta" | "\\epsilon" | "\\theta" | "\\lambda"
        | "\\mu" | "\\pi" | "\\rho" | "\\sigma" | "\\phi" | "\\psi" | "\\omega" | "\\Gamma"
        | "\\Delta" | "\\Theta" | "\\Lambda" | "\\Pi" | "\\Sigma" | "\\Phi" | "\\Psi"
        | "\\Omega" | "\\sum" | "\\prod" | "\\int" | "\\infty" | "\\cdot" | "\\times" | "\\pm"
        | "\\leq" | "\\geq" | "\\neq" | "\\to" | "\\in" | "\\ldots" | "\\sin" | "\\cos"
        | "\\lVert" | "\\rVert" | "\\Vert" | "\\|"
        | "\\tan" | "\\log" | "\\ln" | "\\exp" | "\\lim" | "\\," | "\\;" | "\\!"
            if math =>
        {
            (Command(MathSymbol), &[])
        }
        _ => return None,
    };
    Some(CommandSpec { kind, arguments })
}
