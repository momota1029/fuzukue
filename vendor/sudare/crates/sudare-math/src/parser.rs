use crate::macros::{self, FirstArgument, MacroDef, Macros};
use std::rc::Rc;
use sudare_core::{Snapshot, SourceRange};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
    Inner,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Normal,
    Roman,
    Bold,
    /// `\mathit`: upright-slanted text italic, not the math-italic letters.
    Italic,
    /// `\boldsymbol` and `\bm`.
    BoldItalic,
    /// `\mathcal`.
    Calligraphic,
    /// `\mathbb`.
    Blackboard,
    /// `\mathfrak`.
    Fraktur,
    /// `\mathsf`.
    SansSerif,
    /// `\mathscr`.
    Script,
    /// `\mathtt`.
    Typewriter,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixKind {
    Plain,
    Parentheses,
    Brackets,
    Bars,
    Cases,
    /// `\substack`: centered lines in script style.
    Substack,
    /// `array` with a column specification of `l`, `c` and `r`, two bits per
    /// column (0 centered, 1 left, 2 right).
    Array {
        aligns: u32,
    },
    Aligned,
    AlignedAt(u8),
    Equation,
    Gather,
    Multline,
}
impl MatrixKind {
    pub fn display(self) -> bool {
        matches!(
            self,
            Self::Aligned | Self::AlignedAt(_) | Self::Equation | Self::Gather | Self::Multline
        )
    }
    pub fn alternating(self) -> bool {
        matches!(self, Self::Aligned | Self::AlignedAt(_))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Hat,
    Bar,
    Vec,
    Dot,
    Ddot,
    Tilde,
    WideHat,
    WideTilde,
    Overline,
    Underline,
    OverRightArrow,
    OverLeftArrow,
    OverBrace,
    UnderBrace,
}
/// `\displaystyle` and its relatives, switching the style of the rest of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleMode {
    Display,
    Text,
    Script,
    ScriptScript,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Matrix(MatrixKind),
    MatrixRow,
    MatrixCell,
    Row,
    Group,
    Syntax,
    Symbol(char, Class),
    Operator(&'static str, bool),
    /// `\operatorname{..}` and `\operatorname*{..}`; the children are upright characters.
    OperatorName {
        limits: bool,
    },
    Space(i16),
    Text,
    TextChar(char),
    Tag,
    Fraction,
    /// `\dfrac`, `\tfrac`, `\binom` and relatives: an optional forced style
    /// and, for binomials, no rule but parentheses.
    GeneralFraction {
        display: Option<bool>,
        binom: bool,
    },
    /// `\overset`, `\underset`, `\stackrel`: the annotation comes first, then the base.
    Stack {
        over: bool,
        relation: bool,
    },
    /// `\xrightarrow[under]{over}` and `\xleftarrow`; `under` tells whether the
    /// first child is the optional lower label.
    Arrow {
        right: bool,
        under: bool,
    },
    /// `\not` followed by the atom it strikes through.
    Not,
    /// `\mathrel`, `\mathbin`, `\mathop` and the other class overrides.
    MathClass(Class),
    /// `\boxed`.
    Boxed,
    /// `\displaystyle` and friends, owning the rest of their group.
    StyleSwitch(StyleMode),
    Root,
    Accent(Accent),
    Style(Variant),
    Delimited,
    /// Plain `(..)` or `[..]`: children are open, a row, and close (possibly with scripts).
    Paren,
    /// A user macro call: one source range whose expanded layout has no source order.
    Expansion(Box<Node>),
    /// `\bigl(`-style delimiter of a fixed size 0..=3 and the given spacing class.
    /// Size 4 is `\middle`, as tall as the enclosing `\left`/`\right` pair.
    BigDelimiter(Class, u8),
    Scripts {
        sup: bool,
        sub: bool,
        limits: Option<bool>,
    },
}
/// Children (including nonpainting syntax) partition the parent range exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: Kind,
    pub span: SourceRange,
    pub children: Vec<Node>,
}
impl Node {
    fn leaf(kind: Kind, span: SourceRange) -> Self {
        Self {
            kind,
            span,
            children: vec![],
        }
    }
    fn branch(kind: Kind, span: SourceRange, semantic: Vec<Node>) -> Self {
        let mut children = Vec::new();
        let mut pos = span.start;
        for child in semantic {
            if pos < child.span.start {
                children.push(Self::leaf(
                    Kind::Syntax,
                    SourceRange::new(pos, child.span.start),
                ));
            }
            pos = child.span.end;
            children.push(child);
        }
        if pos < span.end {
            children.push(Self::leaf(Kind::Syntax, SourceRange::new(pos, span.end)));
        }
        Self {
            kind,
            span,
            children,
        }
    }
    pub fn semantic_children(&self) -> impl Iterator<Item = &Node> {
        self.children.iter().filter(|n| n.kind != Kind::Syntax)
    }
    /// Lossless terminal ownership; concatenating these source slices recovers the input.
    pub fn leaves(&self) -> Vec<SourceRange> {
        if self.children.is_empty() {
            vec![self.span]
        } else {
            self.children.iter().flat_map(Self::leaves).collect()
        }
    }
}
impl sudare_core::MathSyntax for Node {
    fn span(&self) -> SourceRange {
        self.span
    }

    fn children(&self) -> &[Self] {
        &self.children
    }

    fn child_role(&self, index: usize) -> sudare_core::MathRole {
        use sudare_core::MathRole;

        let child = &self.children[index];
        if child.kind == Kind::Syntax {
            return MathRole::Syntax;
        }

        let first = || self.semantic_children().next().is_some_and(|first| std::ptr::eq(first, child));
        match (&self.kind, &child.kind) {
            (Kind::Fraction | Kind::GeneralFraction { .. }, _) if first() => MathRole::Numerator,
            (Kind::Fraction | Kind::GeneralFraction { .. }, _) => MathRole::Denominator,
            (Kind::Scripts { .. }, _) if first() => MathRole::ScriptBase,
            (Kind::Scripts { .. }, Kind::Scripts { sup: true, .. }) => MathRole::Superscript,
            (Kind::Scripts { .. }, Kind::Scripts { sub: true, .. }) => MathRole::Subscript,
            (_, Kind::Group) => MathRole::Group,
            (_, Kind::MatrixRow) => MathRole::MatrixRow,
            (_, Kind::MatrixCell) => MathRole::MatrixCell,
            _ => MathRole::Atom,
        }
    }

    fn group_body(&self) -> Option<SourceRange> {
        (self.kind == Kind::Group && self.span.end - self.span.start >= 2)
            .then(|| SourceRange::new(self.span.start + 1, self.span.end - 1))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: SourceRange,
    pub reason: &'static str,
}

/// Parse an entire formula body, excluding dollar or bracket math delimiters.
pub fn parse(source: &str) -> Result<Node, Error> {
    if source.len() > 65_536 {
        return Err(Error {
            span: SourceRange::new(0, source.len()),
            reason: "input limit",
        });
    }
    parse_range(
        &Snapshot::parse(source.into()),
        SourceRange::new(0, source.len()),
    )
}
/// Reuse the document lexer's spans and expand supported definitions for native layout.
pub fn parse_range(snapshot: &Snapshot, range: SourceRange) -> Result<Node, Error> {
    parse_range_with(snapshot, range, "")
}
/// Like [`parse_range`], with macro definitions that live outside the snapshot
/// (for example `sudare_core::resolve_preamble(..).source`). The document's own
/// definitions are read after them, so they win. Ranges stay in `snapshot`.
pub fn parse_range_with(
    snapshot: &Snapshot,
    range: SourceRange,
    prelude: &str,
) -> Result<Node, Error> {
    let source = snapshot.source();
    if range.slice(source).is_none() || range.end - range.start > 65_536 {
        return Err(Error {
            span: range,
            reason: "invalid range or input limit",
        });
    }
    let tokens = macros::split(source, snapshot.tokens(), range);
    let mut p = Parser {
        source,
        tokens,
        pos: 0,
        depth: 0,
        end: range.end,
        macros: macros::builtins(),
        budget: 20_000,
        last_expansion: vec![],
        delims: 0,
    };
    let outside = (!prelude.is_empty() && prelude.len() <= 4 * 1024 * 1024)
        .then(|| Snapshot::parse(prelude.to_owned()));
    if let Some(outside) = &outside {
        p.macros.extend(macros::collect(
            outside.source(),
            outside.tokens(),
            usize::MAX,
        ));
    }
    p.macros
        .extend(macros::collect(source, snapshot.tokens(), range.start));
    let children = p.row(None)?;
    if p.pos != p.tokens.len() {
        return Err(p.error("unexpected closing syntax"));
    }
    Ok(Node::branch(Kind::Row, range, children))
}
fn delimiter_size(command: &str) -> Option<(&'static str, &'static str)> {
    match command {
        "\\big" => Some(("\\bigl", "\\bigr")),
        "\\Big" => Some(("\\Bigl", "\\Bigr")),
        "\\bigg" => Some(("\\biggl", "\\biggr")),
        "\\Bigg" => Some(("\\Biggl", "\\Biggr")),
        _ => None,
    }
}

/// The first top-level bar in a set builder is its separator.
fn set_separator(tokens: &mut Vec<Tok<'_>>, command: &'static str) {
    let mut depth = 0usize;
    let mut delimiter = false;
    for (index, &token) in tokens.iter().enumerate() {
        if token.trivia {
            continue;
        }
        if delimiter {
            delimiter = false;
            continue;
        }
        match token.text {
            "{" | "\\left" => {
                depth += 1;
                delimiter = token.text == "\\left";
            }
            "}" | "\\right" => {
                depth = depth.saturating_sub(1);
                delimiter = token.text == "\\right";
            }
            "|" if depth == 0 => {
                let separator = Tok {
                    text: command,
                    ..token
                };
                if command == "\\middle" {
                    tokens.insert(index, separator);
                } else {
                    tokens[index] = separator;
                }
                break;
            }
            _ => {}
        }
    }
}

/// A parser token. `text` is its spelling; expansion output may spell
/// commands that do not appear at `span` in the source.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tok<'a> {
    pub span: SourceRange,
    pub trivia: bool,
    pub text: &'a str,
}
struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Tok<'a>>,
    pos: usize,
    depth: usize,
    end: usize,
    macros: Macros<'a>,
    /// Remaining expansion steps for the whole formula.
    budget: usize,
    /// Tokens of the most recent top-level macro call, kept so that a script
    /// following a multi-atom expansion can be re-parsed onto its last atom.
    last_expansion: Vec<Tok<'a>>,
    /// Open `\left` groups; `\middle` needs one.
    delims: usize,
}
impl<'a> Parser<'a> {
    fn text(&self) -> &'a str {
        self.tokens.get(self.pos).map_or("", |t| t.text)
    }
    fn start(&self) -> usize {
        self.tokens.get(self.pos).map_or(self.end, |t| t.span.start)
    }
    fn consumed(&self) -> usize {
        self.tokens
            .get(self.pos.wrapping_sub(1))
            .map_or(0, |t| t.span.end)
    }
    fn error(&self, reason: &'static str) -> Error {
        Error {
            span: self
                .tokens
                .get(self.pos)
                .map_or(SourceRange::new(self.end, self.end), |t| t.span),
            reason,
        }
    }
    fn trivia(&mut self) {
        while self.tokens.get(self.pos).is_some_and(|t| t.trivia) {
            self.pos += 1;
        }
    }
    fn row(&mut self, stop: Option<&str>) -> Result<Vec<Node>, Error> {
        let mut children = vec![];
        self.trivia();
        let row_start = self.start();
        // `a \over b` and `n \choose k`: everything before the operator is the
        // numerator and everything after it the denominator.
        let mut infix: Option<(Kind, SourceRange, Vec<Node>)> = None;
        loop {
            self.trivia();
            if self.text().is_empty() || stop == Some(self.text()) {
                break;
            }
            if matches!(self.text(), "\\over" | "\\choose") {
                if infix.is_some() {
                    return Err(self.error("ambiguous infix fraction"));
                }
                let kind = if self.text() == "\\over" {
                    Kind::Fraction
                } else {
                    Kind::GeneralFraction {
                        display: None,
                        binom: true,
                    }
                };
                let at = self.tokens[self.pos].span;
                self.pos += 1;
                let numerator = std::mem::take(&mut children);
                infix = Some((kind, at, pair_parens(numerator)));
                continue;
            }
            children.push(self.item()?);
        }
        let Some((kind, at, numerator)) = infix else {
            return Ok(pair_parens(children));
        };
        let end = self.start().max(at.end);
        let first = SourceRange::new(row_start.min(at.start), at.start);
        let second = SourceRange::new(at.end, end);
        let whole = SourceRange::new(first.start, end);
        Ok(vec![Node::branch(
            kind,
            whole,
            vec![
                Node::branch(Kind::Row, first, numerator),
                Node::branch(Kind::Row, second, pair_parens(children)),
            ],
        )])
    }
    /// One atom with its scripts, or a style/font switch owning the rest of the group.
    fn item(&mut self) -> Result<Node, Error> {
        let Some(kind) = switch_kind(self.text()) else {
            return self.atom_with_scripts();
        };
        if self.depth >= 64 {
            return Err(self.error("nesting limit"));
        }
        let start = self.start();
        self.pos += 1;
        self.depth += 1;
        let mut children = vec![];
        let rest = loop {
            self.trivia();
            if matches!(self.text(), "" | "}" | "\\right" | "&" | "\\\\" | "\\end") {
                break Ok(());
            }
            match self.item() {
                Ok(node) => children.push(node),
                Err(e) => break Err(e),
            }
        };
        self.depth -= 1;
        rest?;
        let end = self.start().max(start);
        Ok(Node::branch(
            kind,
            SourceRange::new(start, end),
            pair_parens(children),
        ))
    }
    fn argument(&mut self) -> Result<Node, Error> {
        self.trivia();
        self.atom()
    }
    fn atom_with_scripts(&mut self) -> Result<Node, Error> {
        let base = self.atom()?;
        let start = base.span.start;
        let after_base = self.pos;
        let expansion = matches!(base.kind, Kind::Expansion(_))
            .then(|| std::mem::take(&mut self.last_expansion));
        let operator = operator_base(&base);
        // None follows display/text style; explicit limits override it.
        let mut children = vec![base];
        let mut sup = false;
        let mut sub = false;
        let mut limits = None;
        let mut explicit_limits = false;
        loop {
            let saved = self.pos;
            self.trivia();
            match self.text() {
                "\\limits" | "\\nolimits" if operator && !explicit_limits => {
                    limits = Some(self.text() == "\\limits");
                    explicit_limits = true;
                    self.pos += 1;
                }
                "'" => {
                    if sup {
                        return Err(self.error("duplicate script"));
                    }
                    // `f'` is `f^{\prime}`; a following `^` joins the same superscript.
                    let start = self.start();
                    let mut items = vec![];
                    while self.text() == "'" {
                        let span = self.tokens[self.pos].span;
                        items.push(Node::leaf(Kind::Symbol('′', Class::Ord), span));
                        self.pos += 1;
                    }
                    let after_primes = self.pos;
                    self.trivia();
                    if self.text() == "^" {
                        self.pos += 1;
                        items.push(self.argument()?);
                    } else {
                        self.pos = after_primes;
                    }
                    let span = SourceRange::new(start, items.last().map_or(start, |n| n.span.end));
                    let row = Node::branch(Kind::Row, span, items);
                    let kind = Kind::Scripts {
                        sup: true,
                        sub: false,
                        limits: None,
                    };
                    children.push(Node::branch(kind, span, vec![row]));
                    sup = true;
                }
                "^" | "_" => {
                    let upper = self.text() == "^";
                    if (upper && sup) || (!upper && sub) {
                        return Err(self.error("duplicate script"));
                    }
                    self.pos += 1;
                    let arg = self.argument()?;
                    // Keep source order; the script role is encoded in a group wrapper.
                    let kind = if upper {
                        Kind::Scripts {
                            sup: true,
                            sub: false,
                            limits: None,
                        }
                    } else {
                        Kind::Scripts {
                            sup: false,
                            sub: true,
                            limits: None,
                        }
                    };
                    children.push(Node::branch(kind, arg.span, vec![arg]));
                    if upper {
                        sup = true;
                    } else {
                        sub = true;
                    }
                }
                _ => {
                    self.pos = saved;
                    break;
                }
            }
        }
        let multi = matches!(&children[0].kind, Kind::Expansion(inner)
            if inner.children.iter().filter(|c| c.kind != Kind::Syntax).count() > 1);
        if multi && (sup || sub || explicit_limits) {
            // TeX attaches the script to the last atom of the expansion.
            let mut tokens = expansion.unwrap_or_default();
            tokens.extend(self.tokens[after_base..self.pos].iter().copied());
            return self.expansion_node(SourceRange::new(start, self.consumed()), tokens);
        }
        if sup || sub || explicit_limits {
            Ok(Node::branch(
                Kind::Scripts { sup, sub, limits },
                SourceRange::new(start, self.consumed()),
                children,
            ))
        } else {
            Ok(children.remove(0))
        }
    }
    fn atom(&mut self) -> Result<Node, Error> {
        if self.depth >= 64 {
            return Err(self.error("nesting limit"));
        }
        self.depth += 1;
        let result = self.atom_inner();
        self.depth -= 1;
        result
    }
    fn atom_inner(&mut self) -> Result<Node, Error> {
        let start = self.start();
        let text = self.text().to_owned();
        self.pos += 1;
        if self.macros.contains_key(text.as_str()) {
            return self.macro_call(start, &text);
        }
        let (kind, children) = match text.as_str() {
            "" | "}" | "\\right" => return Err(self.error("unexpected closing syntax or end")),
            "{" => {
                let row_start = self.start();
                let children = self.row(Some("}"))?;
                if self.text() != "}" {
                    return Err(self.error("unclosed group"));
                }
                let row_end = self.start();
                self.pos += 1;
                (
                    Kind::Group,
                    vec![Node::branch(
                        Kind::Row,
                        SourceRange::new(row_start, row_end),
                        children,
                    )],
                )
            }
            "\\tag" => {
                let mut tag = self.text_group(start)?;
                tag.kind = Kind::Tag;
                return Ok(tag);
            }
            "\\label" => {
                self.text_group(start)?;
                return Ok(Node::leaf(
                    Kind::Syntax,
                    SourceRange::new(start, self.consumed()),
                ));
            }
            "\\nonumber" | "\\notag" => {
                return Ok(Node::leaf(
                    Kind::Syntax,
                    SourceRange::new(start, self.consumed()),
                ));
            }
            "\\begin" => return self.matrix(start),
            "\\text" | "\\textrm" | "\\textnormal" | "\\mbox" | "\\hbox" => {
                return self.text_group(start);
            }
            "\\operatorname" => {
                let limits = self.text() == "*";
                if limits {
                    self.pos += 1;
                }
                if self.operator_is_math() {
                    // The name is set in math mode, upright: `d_{\mathrm{c}}`.
                    let body = self.argument()?;
                    return Ok(Node::branch(
                        Kind::OperatorName { limits },
                        SourceRange::new(start, self.consumed()),
                        vec![body],
                    ));
                }
                let mut name = self.operator_group(start)?;
                name.kind = Kind::OperatorName { limits };
                return Ok(name);
            }
            _ if named_operator(&text).is_some() => {
                let (name, limits) = named_operator(&text).unwrap();
                return Ok(Node::leaf(
                    Kind::Operator(name, limits),
                    SourceRange::new(start, self.consumed()),
                ));
            }
            _ if spacing_command(&text).is_some() => {
                let mu = spacing_command(&text).unwrap();
                return Ok(Node::leaf(
                    Kind::Space(mu),
                    SourceRange::new(start, self.consumed()),
                ));
            }
            "\\hat" | "\\bar" | "\\vec" | "\\dot" | "\\ddot" | "\\tilde" | "\\widehat"
            | "\\widetilde" | "\\overline" | "\\underline" | "\\overrightarrow"
            | "\\overleftarrow" | "\\overbrace" | "\\underbrace" => {
                let accent = match text.as_str() {
                    "\\hat" => Accent::Hat,
                    "\\bar" => Accent::Bar,
                    "\\vec" => Accent::Vec,
                    "\\dot" => Accent::Dot,
                    "\\ddot" => Accent::Ddot,
                    "\\tilde" => Accent::Tilde,
                    "\\widehat" => Accent::WideHat,
                    "\\widetilde" => Accent::WideTilde,
                    "\\overline" => Accent::Overline,
                    "\\overrightarrow" => Accent::OverRightArrow,
                    "\\overleftarrow" => Accent::OverLeftArrow,
                    "\\overbrace" => Accent::OverBrace,
                    "\\underbrace" => Accent::UnderBrace,
                    _ => Accent::Underline,
                };
                (Kind::Accent(accent), vec![self.argument()?])
            }
            "\\frac" => (Kind::Fraction, vec![self.argument()?, self.argument()?]),
            "\\dfrac" | "\\tfrac" | "\\cfrac" | "\\binom" | "\\dbinom" | "\\tbinom" => {
                let kind = Kind::GeneralFraction {
                    display: match text.as_str() {
                        "\\dfrac" | "\\cfrac" | "\\dbinom" => Some(true),
                        "\\tfrac" | "\\tbinom" => Some(false),
                        _ => None,
                    },
                    binom: text.contains("binom"),
                };
                (kind, vec![self.argument()?, self.argument()?])
            }
            "\\overset" | "\\underset" | "\\stackrel" => {
                let kind = Kind::Stack {
                    over: text != "\\underset",
                    relation: text == "\\stackrel",
                };
                (kind, vec![self.argument()?, self.argument()?])
            }
            "\\xrightarrow" | "\\xleftarrow" => {
                let right = text == "\\xrightarrow";
                self.trivia();
                let mut children = vec![];
                if self.text() == "[" {
                    self.pos += 1;
                    let row_start = self.start();
                    let inner = self.row(Some("]"))?;
                    if self.text() != "]" {
                        return Err(self.error("unclosed arrow label"));
                    }
                    let row_end = self.start();
                    self.pos += 1;
                    children.push(Node::branch(
                        Kind::Row,
                        SourceRange::new(row_start, row_end),
                        inner,
                    ));
                }
                let under = !children.is_empty();
                children.push(self.argument()?);
                (Kind::Arrow { right, under }, children)
            }
            "\\not" => (Kind::Not, vec![self.argument()?]),
            "\\boxed" => (Kind::Boxed, vec![self.argument()?]),
            "\\mathrel" | "\\mathbin" | "\\mathop" | "\\mathord" | "\\mathopen" | "\\mathclose"
            | "\\mathpunct" | "\\mathinner" => {
                let class = match text.as_str() {
                    "\\mathrel" => Class::Rel,
                    "\\mathbin" => Class::Bin,
                    "\\mathop" => Class::Op,
                    "\\mathopen" => Class::Open,
                    "\\mathclose" => Class::Close,
                    "\\mathpunct" => Class::Punct,
                    "\\mathinner" => Class::Inner,
                    _ => Class::Ord,
                };
                (Kind::MathClass(class), vec![self.argument()?])
            }
            "\\substack" => return self.table(start, MatrixKind::Substack, None),
            "^" | "_" => {
                // A script with no base: TeX scripts an empty nucleus.
                self.pos -= 1;
                return Ok(Node::branch(
                    Kind::Group,
                    SourceRange::new(start, start),
                    vec![],
                ));
            }
            "\\hspace" => {
                if self.text() == "*" {
                    self.pos += 1;
                }
                self.trivia();
                if self.text() != "{" {
                    return Err(self.error("hspace requires braces"));
                }
                self.pos += 1;
                let mut length = String::new();
                while !matches!(self.text(), "" | "}") {
                    length.push_str(self.text());
                    self.pos += 1;
                }
                if self.text() != "}" {
                    return Err(self.error("unclosed hspace"));
                }
                self.pos += 1;
                let mu = length_in_mu(&length).ok_or_else(|| Error {
                    span: SourceRange::new(start, self.consumed()),
                    reason: "unsupported length",
                })?;
                return Ok(Node::leaf(
                    Kind::Space(mu),
                    SourceRange::new(start, self.consumed()),
                ));
            }
            "\\middle" => {
                if self.delims == 0 {
                    return Err(Error {
                        span: SourceRange::new(start, self.consumed()),
                        reason: "middle outside left and right",
                    });
                }
                (Kind::BigDelimiter(Class::Ord, 4), vec![self.delimiter()?])
            }
            "\\sqrt" => {
                self.trivia();
                if self.text() == "[" {
                    return Err(self.error("root index unsupported"));
                }
                (Kind::Root, vec![self.argument()?])
            }
            "\\mathrm" | "\\mathbf" | "\\mathit" | "\\mathcal" | "\\mathbb" | "\\mathfrak"
            | "\\mathsf" | "\\mathscr" | "\\mathtt" | "\\boldsymbol" | "\\bm" | "\\pmb"
            | "\\mathnormal" => (
                Kind::Style(match text.as_str() {
                    "\\mathrm" => Variant::Roman,
                    "\\mathbf" | "\\pmb" => Variant::Bold,
                    "\\mathit" => Variant::Italic,
                    "\\mathcal" => Variant::Calligraphic,
                    "\\mathbb" => Variant::Blackboard,
                    "\\mathfrak" => Variant::Fraktur,
                    "\\mathsf" => Variant::SansSerif,
                    "\\mathscr" => Variant::Script,
                    "\\mathtt" => Variant::Typewriter,
                    "\\mathnormal" => Variant::Normal,
                    _ => Variant::BoldItalic,
                }),
                vec![self.argument()?],
            ),
            "\\big" | "\\Big" | "\\bigg" | "\\Bigg" | "\\bigl" | "\\Bigl" | "\\biggl"
            | "\\Biggl" | "\\bigr" | "\\Bigr" | "\\biggr" | "\\Biggr" | "\\bigm" | "\\Bigm"
            | "\\biggm" | "\\Biggm" => {
                let size = match text
                    .trim_start_matches('\\')
                    .trim_end_matches(['l', 'r', 'm'])
                {
                    "big" => 0,
                    "Big" => 1,
                    "bigg" => 2,
                    _ => 3,
                };
                let class = match text.chars().last() {
                    Some('l') => Class::Open,
                    Some('r') => Class::Close,
                    Some('m') => Class::Rel,
                    _ => Class::Ord,
                };
                (Kind::BigDelimiter(class, size), vec![self.delimiter()?])
            }
            "\\left" => {
                let left = self.delimiter()?;
                let row_start = self.start();
                self.delims += 1;
                let children = self.row(Some("\\right"))?;
                self.delims -= 1;
                if self.text() != "\\right" {
                    return Err(self.error("missing right delimiter"));
                }
                let row_end = self.start();
                self.pos += 1;
                let right = self.delimiter()?;
                (
                    Kind::Delimited,
                    vec![
                        left,
                        Node::branch(Kind::Row, SourceRange::new(row_start, row_end), children),
                        right,
                    ],
                )
            }
            _ => {
                let (c, class) = symbol(&text).ok_or_else(|| Error {
                    span: SourceRange::new(start, self.consumed()),
                    reason: "unsupported atom",
                })?;
                return Ok(Node::leaf(
                    Kind::Symbol(c, class),
                    SourceRange::new(start, self.consumed()),
                ));
            }
        };
        Ok(Node::branch(
            kind,
            SourceRange::new(start, self.consumed()),
            children,
        ))
    }
    fn next_raw(&mut self, stack: &mut Vec<Tok<'a>>) -> Option<Tok<'a>> {
        if let Some(t) = stack.pop() {
            return Some(t);
        }
        let t = *self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(t)
    }
    fn next_solid(&mut self, stack: &mut Vec<Tok<'a>>) -> Option<Tok<'a>> {
        loop {
            let t = self.next_raw(stack)?;
            if !t.trivia {
                return Some(t);
            }
        }
    }
    /// An undelimited argument: one token or one braced group, braces removed.
    fn take_arg(&mut self, stack: &mut Vec<Tok<'a>>) -> Result<Vec<Tok<'a>>, &'static str> {
        const MISSING: &str = "missing macro argument";
        let t = self.next_solid(stack).ok_or(MISSING)?;
        match t.text {
            "{" => self.take_until(stack, "{", "}"),
            "}" => Err(MISSING),
            _ => Ok(vec![t]),
        }
    }
    fn take_until(
        &mut self,
        stack: &mut Vec<Tok<'a>>,
        open: &str,
        close: &str,
    ) -> Result<Vec<Tok<'a>>, &'static str> {
        let mut depth = 1;
        let mut braces = 0usize;
        let mut group = vec![];
        loop {
            let t = self.next_raw(stack).ok_or("unclosed macro argument")?;
            match t.text {
                "{" if open == "[" => braces += 1,
                "}" if open == "[" => {
                    braces = braces.checked_sub(1).ok_or("unclosed macro argument")?;
                }
                "{" => depth += 1,
                text if braces == 0 && text == close => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return Ok(group);
            }
            group.push(t);
        }
    }
    fn apply(&mut self, name: &str, stack: &mut Vec<Tok<'a>>) -> Result<(), &'static str> {
        let def: Rc<MacroDef<'a>> = self.macros.get(name).cloned().ok_or("unknown macro")?;
        let replacement = if let Some(paired) = &def.paired {
            let mut t = self.next_solid(stack).ok_or("missing macro argument")?;
            let star = t.text == "*";
            if star {
                t = self.next_solid(stack).ok_or("missing macro argument")?;
            }
            let size = if !paired.automatic && !star && t.text == "[" {
                let size = self.take_until(stack, "[", "]")?;
                let mut commands = size.iter().filter(|t| !t.trivia);
                let size = commands.next().ok_or("missing delimiter size")?.text;
                if commands.next().is_some() {
                    return Err("unsupported delimiter size");
                }
                let sizing = delimiter_size(size).ok_or("unsupported delimiter size")?;
                t = self.next_solid(stack).ok_or("missing macro argument")?;
                Some(sizing)
            } else if paired.automatic
                && !star
                && let Some(sizing) = delimiter_size(t.text)
            {
                t = self.next_solid(stack).ok_or("missing macro argument")?;
                Some(sizing)
            } else if star != paired.automatic {
                Some(("\\left", "\\right"))
            } else {
                None
            };
            stack.push(t);
            let arg = self.take_arg(stack)?;
            let word = |text| Tok {
                text,
                trivia: false,
                ..t
            };
            let mut out = vec![];
            if let Some((left, _)) = size {
                out.push(word(left));
            }
            out.extend(paired.left.iter().copied());
            out.extend(arg);
            if let Some((_, right)) = size {
                out.push(word(right));
            }
            out.extend(paired.right.iter().copied());
            out
        } else {
            let mut args: Vec<Vec<Tok<'a>>> = vec![];
            for k in 0..def.arity {
                if let (0, Some(default)) = (k, &def.default) {
                    match self.next_solid(stack) {
                        Some(t) if t.text == "[" => args.push(self.take_until(stack, "[", "]")?),
                        Some(t) => {
                            stack.push(t);
                            args.push(default.clone());
                        }
                        None => args.push(default.clone()),
                    }
                } else {
                    args.push(self.take_arg(stack)?);
                }
            }
            match def.first_argument {
                FirstArgument::Verbatim => {}
                FirstArgument::SetSeparator(command) => set_separator(&mut args[0], command),
                FirstArgument::DifferentialOrder => {
                    let order = &mut args[0];
                    if let Some(&token) = order.iter().find(|t| !t.trivia) {
                        let syntax = |text| Tok { text, ..token };
                        order.splice(0..0, [syntax("^"), syntax("{")]);
                        order.push(syntax("}"));
                    }
                }
            }
            let mut out = vec![];
            for t in &def.body {
                match t.text.as_bytes() {
                    [b'#', d @ b'1'..=b'9'] if usize::from(d - b'1') < args.len() => {
                        out.extend(args[usize::from(d - b'1')].iter().copied());
                    }
                    [b'#', ..] => return Err("unsupported macro parameter"),
                    _ => out.push(*t),
                }
            }
            out
        };
        self.budget = self
            .budget
            .checked_sub(1 + replacement.len())
            .ok_or("macro expansion limit")?;
        stack.extend(replacement.into_iter().rev());
        Ok(())
    }
    /// Expand one call into a single atom owning the whole invocation.
    fn macro_call(&mut self, start: usize, name: &str) -> Result<Node, Error> {
        let fail = |p: &Self, reason| Error {
            span: SourceRange::new(start, p.consumed().max(start)),
            reason,
        };
        let mut stack = vec![];
        let mut out = vec![];
        self.apply(name, &mut stack).map_err(|r| fail(self, r))?;
        while let Some(t) = stack.pop() {
            if !t.trivia && self.macros.contains_key(t.text) {
                self.apply(t.text, &mut stack).map_err(|r| fail(self, r))?;
                continue;
            }
            out.push(t);
            if out.len() > 4096 {
                return Err(fail(self, "macro expansion limit"));
            }
        }
        self.last_expansion = out.clone();
        self.expansion_node(SourceRange::new(start, self.consumed()), out)
    }
    /// Parse expanded tokens into one atom that owns the source range `span`.
    fn expansion_node(&mut self, span: SourceRange, tokens: Vec<Tok<'a>>) -> Result<Node, Error> {
        let mut sub = Parser {
            source: self.source,
            tokens,
            pos: 0,
            depth: self.depth,
            end: span.end,
            macros: Macros::new(),
            budget: 0,
            last_expansion: vec![],
            delims: self.delims,
        };
        let children = sub.row(None).map_err(|e| Error {
            span,
            reason: e.reason,
        })?;
        if sub.pos != sub.tokens.len() {
            return Err(Error {
                span,
                reason: "unexpected closing syntax",
            });
        }
        let inner = Node {
            kind: Kind::Row,
            span,
            children,
        };
        Ok(Node {
            kind: Kind::Expansion(Box::new(inner)),
            span,
            children: vec![],
        })
    }
    /// Whether the argument of `\operatorname` needs math mode: it has scripts or
    /// commands, or is a single token without braces.
    fn operator_is_math(&self) -> bool {
        let mut at = self.pos;
        while self.tokens.get(at).is_some_and(|t| t.trivia) {
            at += 1;
        }
        if self.tokens.get(at).map(|t| t.text) != Some("{") {
            return true;
        }
        let mut depth = 0usize;
        for t in &self.tokens[at..] {
            match t.text {
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    if depth == 0 {
                        return false;
                    }
                }
                "^" | "_" => return true,
                "\\{" | "\\}" | "\\%" | "\\$" | "\\#" | "\\&" | "\\_" => {}
                text if spacing_command(text).is_some() => {}
                text if text.starts_with('\\') => return true,
                _ => {}
            }
        }
        false
    }
    fn environment_name(&mut self) -> Result<String, Error> {
        self.trivia();
        if self.text() != "{" {
            return Err(self.error("environment name requires braces"));
        }
        self.pos += 1;
        let mut name = String::new();
        while !matches!(self.text(), "" | "}") {
            if !self
                .text()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '*')
            {
                return Err(self.error("unsupported environment name"));
            }
            name.push_str(self.text());
            self.pos += 1;
        }
        if self.text() != "}" {
            return Err(self.error("unclosed environment name"));
        }
        self.pos += 1;
        Ok(name)
    }

    fn matrix(&mut self, start: usize) -> Result<Node, Error> {
        let name = self.environment_name()?;
        let kind = self.environment_kind(&name)?;
        self.table(start, kind, Some(name))
    }
    fn environment_kind(&mut self, name: &str) -> Result<MatrixKind, Error> {
        let kind = match name {
            "matrix" => MatrixKind::Plain,
            "pmatrix" => MatrixKind::Parentheses,
            "bmatrix" => MatrixKind::Brackets,
            "vmatrix" => MatrixKind::Bars,
            "cases" => MatrixKind::Cases,
            "aligned" | "align" | "align*" | "split" => MatrixKind::Aligned,
            "alignedat" => {
                let columns = self
                    .environment_name()?
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n > 0 && *n <= 32)
                    .ok_or_else(|| self.error("alignedat pair count must be 1..32"))?;
                MatrixKind::AlignedAt(columns)
            }
            "equation" | "equation*" => MatrixKind::Equation,
            "gather" | "gather*" | "gathered" => MatrixKind::Gather,
            "multline" | "multline*" | "multlined" => MatrixKind::Multline,
            "array" => {
                let spec = self.environment_name()?;
                if spec.is_empty() || spec.len() > 16 {
                    return Err(self.error("unsupported array columns"));
                }
                let mut aligns = 0;
                for (i, c) in spec.chars().enumerate() {
                    aligns |= match c {
                        'c' => 0,
                        'l' => 1,
                        'r' => 2,
                        _ => return Err(self.error("unsupported array columns")),
                    } << (2 * i);
                }
                MatrixKind::Array { aligns }
            }
            _ => return Err(self.error("unsupported environment")),
        };
        Ok(kind)
    }
    /// Rows and cells of an environment, or of a braced `\substack` when `name` is `None`.
    fn table(
        &mut self,
        start: usize,
        kind: MatrixKind,
        name: Option<String>,
    ) -> Result<Node, Error> {
        let name = name.unwrap_or_default();
        let braced = name.is_empty();
        if braced {
            self.trivia();
            if self.text() != "{" {
                return Err(self.error("substack requires braces"));
            }
            self.pos += 1;
        }
        let mut rows = vec![];
        let mut row_start = self.start();
        let mut cells = vec![];
        loop {
            let cell_start = self.start();
            let mut atoms = vec![];
            loop {
                self.trivia();
                if matches!(self.text(), "" | "&" | "\\\\" | "\\end")
                    || (braced && self.text() == "}")
                {
                    break;
                }
                atoms.push(self.item()?);
            }
            let atoms = isolate_body(self.source, pair_parens(atoms));
            let cell_end = self.start();
            cells.push(Node::branch(
                Kind::MatrixCell,
                SourceRange::new(cell_start, cell_end),
                atoms,
            ));
            if cells.len() > 64 || rows.len() > 128 {
                return Err(self.error("matrix size limit"));
            }
            if cells.len()
                > match kind {
                    MatrixKind::Equation | MatrixKind::Gather | MatrixKind::Multline => 1,
                    MatrixKind::AlignedAt(n) => n as usize * 2,
                    _ if name == "split" => 2,
                    _ => 64,
                }
            {
                return Err(self.error("too many environment columns"));
            }
            if self.text() == "&" {
                self.pos += 1;
                continue;
            }
            rows.push(Node::branch(
                Kind::MatrixRow,
                SourceRange::new(row_start, cell_end),
                std::mem::take(&mut cells),
            ));
            match self.text() {
                "\\\\" => {
                    self.pos += 1;
                    row_start = self.start();
                    // A final row separator does not create an extra empty row.
                    self.trivia();
                    if self.text() == "[" {
                        let open = self.start();
                        self.pos += 1;
                        let mut length = String::new();
                        while !matches!(self.text(), "" | "]") {
                            length.push_str(self.text());
                            self.pos += 1;
                        }
                        if self.text() != "]" {
                            return Err(self.error("unclosed row spacing"));
                        }
                        self.pos += 1;
                        let span = SourceRange::new(open, self.consumed());
                        let mu = length_in_mu(&length).ok_or(Error {
                            span,
                            reason: "unsupported length",
                        })?;
                        // The extra space belongs to the table, between two rows.
                        rows.push(Node::leaf(Kind::Space(mu), span));
                        row_start = self.start();
                        self.trivia();
                    }
                    if self.text() != "\\end" && !(braced && self.text() == "}") {
                        continue;
                    }
                }
                "\\end" if !braced => {}
                "}" if braced => {}
                _ => return Err(self.error("unclosed environment")),
            }
            self.pos += 1;
            if !braced && self.environment_name()? != name {
                return Err(self.error("mismatched environment"));
            }
            break;
        }
        let row_count = rows.iter().filter(|r| r.kind == Kind::MatrixRow).count();
        if kind == MatrixKind::Equation && row_count != 1 {
            return Err(self.error("equation requires one row"));
        }
        for row in &rows {
            let tags = row
                .semantic_children()
                .flat_map(|c| c.children.iter())
                .filter(|c| c.kind == Kind::Tag)
                .count();
            if tags > 1 || (!kind.display() && tags > 0) {
                return Err(self.error("unsupported tag placement"));
            }
        }
        Ok(Node::branch(
            Kind::Matrix(kind),
            SourceRange::new(start, self.consumed()),
            rows,
        ))
    }

    fn text_group(&mut self, start: usize) -> Result<Node, Error> {
        self.text_body(start, false)
    }

    /// The braced name of `\operatorname`: upright characters, no spaces.
    fn operator_group(&mut self, start: usize) -> Result<Node, Error> {
        self.text_body(start, true)
    }

    fn text_body(&mut self, start: usize, operator: bool) -> Result<Node, Error> {
        self.trivia();
        if self.text() != "{" {
            return Err(self.error("text requires braces"));
        }
        self.pos += 1;
        let mut children = vec![];
        while self.text() != "}" {
            let span = self
                .tokens
                .get(self.pos)
                .ok_or_else(|| self.error("unclosed text"))?
                .span;
            let value = self.text().to_owned();
            if value == "\\ensuremath" && !operator {
                self.pos += 1;
                let argument = self.argument()?;
                children.push(Node::branch(
                    Kind::Group,
                    SourceRange::new(span.start, self.consumed()),
                    vec![argument],
                ));
                continue;
            }
            if value == "$" && !operator {
                // Inline math inside text.
                self.pos += 1;
                let row_start = self.start();
                let inner = self.row(Some("$"))?;
                if self.text() != "$" {
                    return Err(self.error("unclosed math in text"));
                }
                let row_end = self.start();
                self.pos += 1;
                let row = Node::branch(Kind::Row, SourceRange::new(row_start, row_end), inner);
                children.push(Node::branch(
                    Kind::Group,
                    SourceRange::new(span.start, self.consumed()),
                    vec![row],
                ));
                continue;
            }
            if value == "{" {
                if self.depth >= 64 {
                    return Err(self.error("nesting limit"));
                }
                self.depth += 1;
                let child = self.text_body(span.start, operator);
                self.depth -= 1;
                children.push(child?);
                continue;
            }
            self.pos += 1;
            if value.starts_with('%') || (operator && value.trim().is_empty()) {
                continue;
            }
            if let Some(mu) = spacing_command(&value) {
                children.push(Node::leaf(Kind::Space(mu), span));
                continue;
            }
            if value.starts_with('\\') {
                let c = match value.as_str() {
                    "\\{" => '{',
                    "\\}" => '}',
                    "\\%" => '%',
                    "\\$" => '$',
                    "\\#" => '#',
                    "\\&" => '&',
                    "\\_" => '_',
                    "\\ " => ' ',
                    _ => {
                        return Err(Error {
                            span,
                            reason: "unsupported text command",
                        });
                    }
                };
                children.push(Node::leaf(Kind::TextChar(c), span));
            } else {
                for (offset, c) in value.char_indices() {
                    if operator && c.is_whitespace() {
                        continue;
                    }
                    let ch = if c.is_whitespace() { ' ' } else { c };
                    children.push(Node::leaf(
                        Kind::TextChar(ch),
                        SourceRange::new(span.start + offset, span.start + offset + c.len_utf8()),
                    ));
                }
            }
        }
        self.pos += 1;
        Ok(Node::branch(
            Kind::Text,
            SourceRange::new(start, self.consumed()),
            children,
        ))
    }

    fn delimiter(&mut self) -> Result<Node, Error> {
        self.trivia();
        let span = self
            .tokens
            .get(self.pos)
            .ok_or_else(|| self.error("missing delimiter"))?
            .span;
        let c = match self.text() {
            "(" => '(',
            ")" => ')',
            "[" => '[',
            "]" => ']',
            "\\{" => '{',
            "\\}" => '}',
            "|" => '|',
            "." => '\0',
            "\\|" | "\\Vert" | "\\lVert" | "\\rVert" => '∥',
            "\\vert" | "\\lvert" | "\\rvert" => '|',
            "\\langle" => '⟨',
            "\\rangle" => '⟩',
            "\\lfloor" => '⌊',
            "\\rfloor" => '⌋',
            "\\lceil" => '⌈',
            "\\rceil" => '⌉',
            "\\lbrace" => '{',
            "\\rbrace" => '}',
            "\\lbrack" => '[',
            "\\rbrack" => ']',
            _ => return Err(self.error("unsupported delimiter")),
        };
        self.pos += 1;
        Ok(Node::leaf(Kind::Symbol(c, Class::Ord), span))
    }
}
/// Old-style font and style switches, which apply to the rest of their group.
fn switch_kind(text: &str) -> Option<Kind> {
    Some(match text {
        "\\rm" => Kind::Style(Variant::Roman),
        "\\it" => Kind::Style(Variant::Italic),
        "\\bf" => Kind::Style(Variant::Bold),
        "\\sf" => Kind::Style(Variant::SansSerif),
        "\\tt" => Kind::Style(Variant::Typewriter),
        "\\cal" => Kind::Style(Variant::Calligraphic),
        "\\displaystyle" => Kind::StyleSwitch(StyleMode::Display),
        "\\textstyle" => Kind::StyleSwitch(StyleMode::Text),
        "\\scriptstyle" => Kind::StyleSwitch(StyleMode::Script),
        "\\scriptscriptstyle" => Kind::StyleSwitch(StyleMode::ScriptScript),
        _ => return None,
    })
}
/// A TeX length such as `1.5em` or `-3pt` in mu (1/18 em), assuming 10pt per em.
fn length_in_mu(text: &str) -> Option<i16> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let split = text.find(|c: char| c.is_ascii_alphabetic())?;
    let value: f64 = text[..split].parse().ok()?;
    let per_unit = match &text[split..] {
        "em" => 18.,
        "ex" => 18. * 0.43,
        "mu" => 1.,
        "pt" => 1.8,
        "bp" => 1.8 * 72.27 / 72.,
        "mm" => 1.8 * 2.845,
        "cm" => 1.8 * 28.45,
        "in" => 1.8 * 72.27,
        _ => return None,
    };
    let mu = (value * per_unit).round();
    (mu.abs() <= 2000.).then_some(mu as i16)
}
/// Explicit horizontal space in mu (1/18 em).
fn spacing_command(text: &str) -> Option<i16> {
    Some(match text {
        "\\!" | "\\negthinspace" => -3,
        "\\," | "\\thinspace" => 3,
        "\\:" | "\\>" | "\\medspace" => 4,
        "\\;" | "\\thickspace" => 5,
        "\\ " | "\\\n" => 6,
        "\\enspace" => 9,
        "\\quad" => 18,
        "\\qquad" => 36,
        _ => return None,
    })
}
/// Named operators set upright with a function-name spacing; the flag is
/// whether display style puts scripts above and below.
fn named_operator(text: &str) -> Option<(&'static str, bool)> {
    Some(match text {
        "\\sin" => ("sin", false),
        "\\cos" => ("cos", false),
        "\\tan" => ("tan", false),
        "\\cot" => ("cot", false),
        "\\sec" => ("sec", false),
        "\\csc" => ("csc", false),
        "\\arcsin" => ("arcsin", false),
        "\\arccos" => ("arccos", false),
        "\\arctan" => ("arctan", false),
        "\\sinh" => ("sinh", false),
        "\\cosh" => ("cosh", false),
        "\\tanh" => ("tanh", false),
        "\\coth" => ("coth", false),
        "\\log" => ("log", false),
        "\\ln" => ("ln", false),
        "\\lg" => ("lg", false),
        "\\exp" => ("exp", false),
        "\\arg" => ("arg", false),
        "\\deg" => ("deg", false),
        "\\dim" => ("dim", false),
        "\\hom" => ("hom", false),
        "\\ker" => ("ker", false),
        "\\lim" => ("lim", true),
        "\\liminf" => ("lim\u{2009}inf", true),
        "\\limsup" => ("lim\u{2009}sup", true),
        "\\max" => ("max", true),
        "\\min" => ("min", true),
        "\\sup" => ("sup", true),
        "\\inf" => ("inf", true),
        "\\det" => ("det", true),
        "\\gcd" => ("gcd", true),
        "\\Pr" => ("Pr", true),
        _ => return None,
    })
}

fn paren_role(n: &Node) -> Option<(char, bool)> {
    match &n.kind {
        Kind::Symbol(c @ ('(' | '['), _) => Some((*c, true)),
        Kind::Symbol(c @ (')' | ']'), _) => Some((*c, false)),
        // `(a+b)^2`: the closing symbol carries the scripts.
        Kind::Scripts { .. } => match n.semantic_children().next().map(|b| &b.kind) {
            Some(Kind::Symbol(c @ (')' | ']'), _)) => Some((*c, false)),
            _ => None,
        },
        _ => None,
    }
}

/// Group matching plain parentheses and brackets of one row into units.
/// Crossing or unmatched ones (`[0,1)`) stay flat.
fn pair_parens(children: Vec<Node>) -> Vec<Node> {
    if !children.iter().any(|n| paren_role(n).is_some_and(|r| !r.1)) {
        return children;
    }
    let mut out: Vec<Node> = Vec::with_capacity(children.len());
    let mut open: Vec<usize> = vec![];
    for node in children {
        match paren_role(&node) {
            Some((_, true)) => {
                open.push(out.len());
                out.push(node);
            }
            Some((close, false)) => {
                let matched = open.last().is_some_and(|&i| {
                    matches!(
                        (&out[i].kind, close),
                        (Kind::Symbol('(', _), ')') | (Kind::Symbol('[', _), ']')
                    )
                });
                if !matched {
                    out.push(node);
                    continue;
                }
                let i = open.pop().unwrap();
                let inner = out.split_off(i + 1);
                let left = out.pop().unwrap();
                let row_span = SourceRange::new(left.span.end, node.span.start);
                let span = SourceRange::new(left.span.start, node.span.end);
                let row = Node::branch(Kind::Row, row_span, inner);
                out.push(Node::branch(Kind::Paren, span, vec![left, row, node]));
            }
            None => out.push(node),
        }
    }
    out
}

/// `\label`, `\tag` and the like belong to the environment, not to the formula.
fn is_meta(source: &str, n: &Node) -> bool {
    match n.kind {
        Kind::Tag => true,
        Kind::Syntax => n.span.slice(source).is_some_and(|t| t.starts_with('\\')),
        _ => false,
    }
}

/// Wrap the formula proper in its own row when a label or tag sits beside it,
/// so growing a selection reaches the formula alone before the labelled cell.
fn isolate_body(source: &str, atoms: Vec<Node>) -> Vec<Node> {
    let body = |n: &Node| !is_meta(source, n) && n.kind != Kind::Syntax;
    let (Some(first), Some(last)) = (atoms.iter().position(body), atoms.iter().rposition(body))
    else {
        return atoms;
    };
    if !atoms.iter().any(|n| is_meta(source, n)) || (first == 0 && last + 1 == atoms.len()) {
        return atoms;
    }
    let mut head = atoms;
    let mut middle = head.split_off(first);
    let tail = middle.split_off(last + 1 - first);
    let span = SourceRange::new(
        middle[0].span.start,
        middle.last().map_or(0, |n| n.span.end),
    );
    head.push(Node::branch(Kind::Row, span, middle));
    head.extend(tail);
    head
}

/// The one visible atom of a macro expansion, if it has exactly one.
fn only_atom(inner: &Node) -> Option<&Node> {
    let mut atoms = inner.children.iter().filter(|c| c.kind != Kind::Syntax);
    match (atoms.next(), atoms.next()) {
        (Some(atom), None) => Some(atom),
        _ => None,
    }
}

/// Whether `\limits`/`\nolimits` apply and scripts may go above and below.
pub(crate) fn operator_base(n: &Node) -> bool {
    match &n.kind {
        Kind::Symbol(c, _) => big_operator(*c),
        Kind::Operator(..) | Kind::OperatorName { .. } | Kind::MathClass(Class::Op) => true,
        Kind::Accent(Accent::OverBrace | Accent::UnderBrace) => true,
        Kind::Expansion(inner) => only_atom(inner).is_some_and(operator_base),
        _ => false,
    }
}

/// Whether display style puts the scripts of this base above and below.
pub(crate) fn limits_default(n: &Node) -> bool {
    match &n.kind {
        Kind::Symbol(c, _) => big_operator(*c) && !integral(*c),
        Kind::Operator(_, limits) | Kind::OperatorName { limits } => *limits,
        Kind::MathClass(Class::Op) => true,
        Kind::Expansion(inner) => only_atom(inner).is_some_and(limits_default),
        _ => false,
    }
}

/// Braces always take their scripts above and below, even in text style.
pub(crate) fn always_limits(n: &Node) -> bool {
    match &n.kind {
        Kind::Accent(Accent::OverBrace | Accent::UnderBrace) => true,
        Kind::Expansion(inner) => only_atom(inner).is_some_and(always_limits),
        _ => false,
    }
}

/// Large operators drawn from the size fonts and centered on the math axis.
pub(crate) fn big_operator(c: char) -> bool {
    matches!(
        c,
        '∑' | '∏'
            | '∐'
            | '⋃'
            | '⋂'
            | '⋀'
            | '⋁'
            | '⨁'
            | '⨂'
            | '⨀'
            | '⨄'
            | '⨆'
            | '∫'
            | '∬'
            | '∭'
            | '∮'
    )
}

/// Integrals keep their scripts beside them even in display style.
pub(crate) fn integral(c: char) -> bool {
    matches!(c, '∫' | '∬' | '∭' | '∮')
}

/// Commands whose glyph needs several font characters or extra space.
fn composite_symbol(text: &str) -> Option<(char, Class)> {
    Some(match text {
        "\\coloneqq" | "\\coloneq" | "\\colonequals" => ('≔', Class::Rel),
        "\\eqqcolon" | "\\eqcolon" => ('≕', Class::Rel),
        "\\Coloneqq" => ('⩴', Class::Rel),
        "\\longrightarrow" => ('⟶', Class::Rel),
        "\\longleftarrow" => ('⟵', Class::Rel),
        "\\longleftrightarrow" => ('⟷', Class::Rel),
        "\\Longrightarrow" => ('⟹', Class::Rel),
        "\\Longleftarrow" => ('⟸', Class::Rel),
        "\\Longleftrightarrow" => ('⟺', Class::Rel),
        "\\longmapsto" => ('⟼', Class::Rel),
        "\\implies" => ('\u{e100}', Class::Rel),
        "\\impliedby" => ('\u{e101}', Class::Rel),
        "\\iff" => ('\u{e102}', Class::Rel),
        "\\colon" => (':', Class::Punct),
        "\\setminus" => ('\\', Class::Bin),
        _ => return None,
    })
}

/// Everything else comes from KaTeX's own symbol table.
fn table_symbol(text: &str) -> Option<(char, Class)> {
    use ratex_font::Group;
    let info = ratex_font::get_math_symbol(text)?;
    let c = info.codepoint?;
    let class = match info.group {
        Group::Bin => Class::Bin,
        Group::Rel => Class::Rel,
        Group::Open => Class::Open,
        Group::Close => Class::Close,
        Group::Punct => Class::Punct,
        Group::Inner | Group::MathOrd | Group::TextOrd => Class::Ord,
        Group::OpToken if big_operator(c) => Class::Op,
        Group::OpToken | Group::AccentToken | Group::Spacing => return None,
    };
    Some((c, class))
}

fn symbol(text: &str) -> Option<(char, Class)> {
    use Class::*;
    if let Some(found) = composite_symbol(text) {
        return Some(found);
    }
    let c = if text.starts_with('\\') {
        // Explicit subset: never silently interpret unknown commands or accents.
        match text {
            "\\alpha" => 'α',
            "\\beta" => 'β',
            "\\gamma" => 'γ',
            "\\delta" => 'δ',
            "\\epsilon" => 'ϵ',
            "\\varepsilon" => 'ε',
            "\\zeta" => 'ζ',
            "\\eta" => 'η',
            "\\theta" => 'θ',
            "\\vartheta" => 'ϑ',
            "\\iota" => 'ι',
            "\\kappa" => 'κ',
            "\\lambda" => 'λ',
            "\\mu" => 'μ',
            "\\nu" => 'ν',
            "\\xi" => 'ξ',
            "\\pi" => 'π',
            "\\rho" => 'ρ',
            "\\sigma" => 'σ',
            "\\tau" => 'τ',
            "\\upsilon" => 'υ',
            "\\phi" => 'ϕ',
            "\\varphi" => 'φ',
            "\\chi" => 'χ',
            "\\psi" => 'ψ',
            "\\omega" => 'ω',
            "\\Gamma" => 'Γ',
            "\\Delta" => 'Δ',
            "\\Theta" => 'Θ',
            "\\Lambda" => 'Λ',
            "\\Xi" => 'Ξ',
            "\\Pi" => 'Π',
            "\\Sigma" => 'Σ',
            "\\Upsilon" => 'Υ',
            "\\Phi" => 'Φ',
            "\\Psi" => 'Ψ',
            "\\Omega" => 'Ω',
            "\\sum" => '∑',
            "\\int" => '∫',
            "\\leftarrow" => '←',
            "\\Rightarrow" => '⇒',
            "\\Leftarrow" => '⇐',
            "\\leftrightarrow" => '↔',
            "\\Leftrightarrow" => '⇔',
            "\\mapsto" => '↦',
            "\\uparrow" => '↑',
            "\\downarrow" => '↓',
            "\\partial" => '∂',
            "\\nabla" => '∇',
            "\\forall" => '∀',
            "\\exists" => '∃',
            "\\notin" => '∉',
            "\\subset" => '⊂',
            "\\subseteq" => '⊆',
            "\\cup" => '∪',
            "\\cap" => '∩',
            "\\ldots" | "\\dots" | "\\dotsc" | "\\mathellipsis" => '…',
            "\\cdots" | "\\dotsb" | "\\dotsm" | "\\dotsi" => '⋯',
            "\\vdots" => '⋮',
            "\\ddots" => '⋱',
            "\\infty" => '∞',
            "\\times" => '×',
            "\\cdot" => '⋅',
            "\\pm" => '±',
            "\\mp" => '∓',
            "\\le" | "\\leq" => '≤',
            "\\ge" | "\\geq" => '≥',
            "\\ne" | "\\neq" => '≠',
            "\\in" => '∈',
            "\\to" | "\\rightarrow" => '→',
            "\\approx" => '≈',
            "\\equiv" => '≡',
            "\\{" => '{',
            "\\}" => '}',
            _ => return table_symbol(text),
        }
    } else {
        let mut chars = text.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        c
    };
    let class = match c {
        '∑' | '∫' => Op,
        '+' | '-' | '−' | '×' | '⋅' | '±' | '∓' | '*' | '∪' | '∩' => Bin,
        '=' | '<' | '>' | '≤' | '≥' | '≠' | '∈' | '→' | '≈' | '≡' | '←' | '⇒' | '⇐' | '↔' | '⇔'
        | '↦' | '↑' | '↓' | '∉' | '⊂' | '⊆' => Rel,
        '(' | '[' | '{' => Open,
        ')' | ']' | '}' => Close,
        ',' | ';' => Punct,
        '!' | '?' => Close,
        'a'..='z'
        | 'A'..='Z'
        | '0'..='9'
        | 'α'..='ω'
        | 'Γ'
        | 'Δ'
        | 'Θ'
        | 'Λ'
        | 'Ξ'
        | 'Π'
        | 'Σ'
        | 'Υ'
        | 'Φ'
        | 'Ψ'
        | 'Ω'
        | 'ϵ'
        | 'ϕ'
        | 'ϑ'
        | '∞'
        | '∂'
        | '∇'
        | '∀'
        | '∃'
        | '…'
        | '⋯'
        | '⋮'
        | '⋱'
        | '/'
        | '|'
        | '.'
        | ':' => Ord,
        _ => return None,
    };
    Some((if c == '-' { '−' } else { c }, class))
}

/// Find an existing sudare-core block by its absolute source range.
/// The core parser remains responsible for document boundaries.
pub fn document_node(snapshot: &Snapshot, range: SourceRange) -> Option<&sudare_core::Node> {
    fn find(nodes: &[sudare_core::Node], range: SourceRange) -> Option<&sudare_core::Node> {
        for n in nodes {
            if n.span == range {
                return Some(n);
            }
            if n.span.start <= range.start && n.span.end >= range.end {
                if let Some(found) = find(&n.children, range) {
                    return Some(found);
                }
            }
        }
        None
    }
    find(snapshot.nodes(), range)
}

/// Parse a display block already delimited by sudare-core. Opening/closing
/// syntax belongs to the returned environment; offsets address the document.
pub fn parse_document_node(snapshot: &Snapshot, block: &sudare_core::Node) -> Result<Node, Error> {
    parse_document_node_with(snapshot, block, "")
}
/// [`parse_document_node`] with outside definitions, as in [`parse_range_with`].
pub fn parse_document_node_with(
    snapshot: &Snapshot,
    block: &sudare_core::Node,
    prelude: &str,
) -> Result<Node, Error> {
    use sudare_core::{MathKind, NodeKind, OpaqueReason};
    match block.kind {
        NodeKind::Math(MathKind::Brackets | MathKind::DisplayDollar) => {
            let spans = block.math_spans().ok_or(Error {
                span: block.span,
                reason: "invalid display block",
            })?;
            let mut cell = parse_range_with(snapshot, spans.body, prelude)?;
            cell.kind = Kind::MatrixCell;
            let source = snapshot.source();
            let atoms: Vec<Node> = cell
                .children
                .drain(..)
                .filter(|n| n.kind != Kind::Syntax || is_meta(source, n))
                .collect();
            cell = Node::branch(Kind::MatrixCell, spans.body, isolate_body(source, atoms));
            let row = Node::branch(Kind::MatrixRow, spans.body, vec![cell]);
            Ok(Node::branch(
                Kind::Matrix(MatrixKind::Equation),
                spans.whole,
                vec![row],
            ))
        }
        NodeKind::Math(MathKind::Environment { .. }) | NodeKind::Opaque(OpaqueReason::UnknownEnvironment) => {
            let parsed = parse_range_with(snapshot, block.span, prelude)?;
            let valid = {
                let mut children = parsed.semantic_children();
                matches!((children.next(), children.next()), (Some(n), None) if matches!(n.kind, Kind::Matrix(_)))
            };
            if valid {
                Ok(parsed)
            } else {
                Err(Error {
                    span: block.span,
                    reason: "not a supported math environment",
                })
            }
        }
        _ => Err(Error {
            span: block.span,
            reason: "not a display block",
        }),
    }
}
