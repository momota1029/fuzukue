/// A half-open UTF-8 byte range in the source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SourceRange {
    pub start: usize,
    pub end: usize,
}

impl SourceRange {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Returns the source slice if the range is ordered and both bounds are valid.
    pub fn slice(self, source: &str) -> Option<&str> {
        source.get(self.start..self.end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: SourceRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Text,
    Space,
    Newline,
    Comment,
    ControlWord,
    ControlSymbol,
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Dollar,
    Star,
    Parameter,
    Verbatim,
    RawEnvironment,
    UnclosedVerbatim,
    OpaqueTail,
}

impl TokenKind {
    pub(crate) fn is_trivia(self) -> bool {
        matches!(self, Self::Space | Self::Newline | Self::Comment)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    pub span: SourceRange,
    pub children: Vec<Node>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Text,
    Trivia,
    Group,
    Heading(HeadingLevel),
    Environment,
    Math(MathKind),
    Command(CommandId),
    MacroDefinition,
    MacroCall,
    Opaque(OpaqueReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadingLevel {
    Chapter,
    Section,
    Subsection,
    Subsubsection,
    Paragraph,
    Subparagraph,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathKind {
    InlineDollar,
    DisplayDollar,
    Parentheses,
    Brackets,
    Environment { open: usize, close: usize },
}

impl MathKind {
    /// Length of the opening delimiter. Environment closers can be shorter.
    pub fn delimiter_len(self) -> usize {
        match self {
            Self::Environment { open, .. } => open,
            Self::InlineDollar => 1,
            Self::DisplayDollar | Self::Parentheses | Self::Brackets => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    Begin,
    End,
    Declaration,
    Reference,
    Item,
    MathMetadata,
    TextFormatting,
    TextSymbol,
    Fraction,
    Root,
    MathFormatting,
    MathSymbol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpaqueReason {
    UnknownCommand,
    UnknownEnvironment,
    UnsafeTail,
    Verbatim,
    Malformed,
    MacroExpansion,
    NestingLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: SourceRange,
    pub kind: DiagnosticKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    UnsafeSyntax,
    UnclosedVerbatim,
    UnclosedEnvironment,
    UnclosedGroup,
    UnclosedMath,
    UnexpectedDelimiter,
    MissingArgument,
    InvalidMacroDefinition,
    InvalidMacroExpansion,
    MacroCycle,
    MacroDepthLimit,
    MacroTokenLimit,
    NestingLimit,
}
