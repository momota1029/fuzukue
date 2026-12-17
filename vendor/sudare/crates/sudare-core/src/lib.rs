//! A lossless UTF-8 source model and a conservative parser for a subset of LaTeX.

mod cursor;
mod edit;
mod formula;
#[cfg(feature = "fs")]
mod fs_provider;
mod incremental;
mod lexer;
mod macros;
mod math_edit;
mod parser;
mod preamble;
mod syntax;

pub use cursor::{Affinity, MathSpans, Selection, Side, SourcePoint, TextProjection};
pub use edit::{EditBuffer, EditError, SourceEdit};
pub use formula::{FormulaInput, FormulaOrigin, FormulaSegment, MAX_INPUT_BYTES as MAX_FORMULA_BYTES};
#[cfg(feature = "fs")]
pub use fs_provider::FsProvider;
pub use macros::{ExpandedToken, MacroExpansion};
pub use math_edit::{MathEditor, MathMotion, MathRole, MathSyntax};
pub use parser::MathExpander;
pub use preamble::{
    FileProvider, Limits, Preamble, PreambleDiagnostic, PreambleProblem, preamble_directives,
    resolve_preamble,
};
pub use syntax::{
    CommandId, Diagnostic, DiagnosticKind, HeadingLevel, MathKind, Node, NodeKind, OpaqueReason,
    SourceRange, Token, TokenKind,
};

/// A source version within one document buffer, including host document replacements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(u64);

impl Revision {
    fn next(self) -> Self {
        Self(self.0.checked_add(1).expect("document revision overflow"))
    }
}

/// A source buffer and the syntax and diagnostics derived from it.
#[derive(Clone, Debug)]
pub struct Snapshot {
    source: String,
    revision: Revision,
    tokens: Vec<Token>,
    nodes: Vec<Node>,
    diagnostics: Vec<Diagnostic>,
    expansions: Vec<MacroExpansion>,
    definitions: Vec<parser::DefinitionSite>,
    checkpoints: Vec<parser::Checkpoint>,
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        // Checkpoint spacing depends on edit history.
        self.source == other.source
            && self.revision == other.revision
            && self.tokens == other.tokens
            && self.nodes == other.nodes
            && self.diagnostics == other.diagnostics
            && self.expansions == other.expansions
    }
}

impl Eq for Snapshot {}

impl Snapshot {
    pub fn parse(source: String) -> Self {
        let lexed = lexer::lex(&source, 0, source.len(), 0);
        let start = parser::Checkpoint::START;
        let parsed = parser::parse(&source, &lexed, start, &[], &[], None).expect("full parse");
        let mut diagnostics = parsed.diagnostics;
        if let Some(diagnostic) = incremental::lexical_diagnostic(&lexed.tokens) {
            diagnostics.insert(0, diagnostic);
        }
        let mut checkpoints = parsed.checkpoints;
        checkpoints.insert(0, start);
        Self {
            source,
            revision: Revision::default(),
            tokens: lexed.tokens,
            nodes: parsed.nodes,
            diagnostics,
            expansions: parsed.expansions,
            definitions: parsed.definitions,
            checkpoints,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Tokens partition the entire source into contiguous, nonempty spans.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Top-level nodes partition the source. Children describe subregions of a node.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Successful macro invocations in source order, with derived tokens and their origins.
    pub fn expansions(&self) -> &[MacroExpansion] {
        &self.expansions
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}
