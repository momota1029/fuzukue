//! A small real expression language. Both the equation field and the Yulang
//! reader build this tree. Only the field accepts typographic shortcuts.
use super::Problem;
use std::f64::consts::{E, PI, TAU};

const MAX_NODES: usize = 128;
const MAX_DEPTH: usize = 32;
pub(super) const TRIG_LIMIT: f64 = 1.0e8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Function {
    Sin,
    Cos,
    Tan,
    Abs,
    Sqrt,
    Exp,
    Ln,
    Log,
}

impl Function {
    fn name(self) -> &'static str {
        match self {
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Tan => "tan",
            Self::Abs => "abs",
            Self::Sqrt => "sqrt",
            Self::Exp => "exp",
            Self::Ln => "ln",
            Self::Log => "log",
        }
    }

    fn eval(self, v: f64) -> f64 {
        if !v.is_finite() {
            return f64::NAN;
        }
        match self {
            Self::Sin | Self::Cos | Self::Tan if v.abs() > TRIG_LIMIT => f64::NAN,
            Self::Sin => v.sin(),
            Self::Cos => v.cos(),
            Self::Tan if v.cos().abs() < 1e-12 => f64::NAN,
            Self::Tan => v.tan(),
            Self::Abs => v.abs(),
            Self::Sqrt => v.sqrt(),
            Self::Exp => v.exp(),
            Self::Ln => v.ln(),
            Self::Log => v.log10(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Number(f64),
    Variable(char),
    Neg(Box<Expr>),
    Apply(Function, Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Equation {
    Y(Expr),
    X(Expr),
    Parametric {
        x: Expr,
        y: Expr,
        start: f64,
        end: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Number(f64),
    Variable(char),
    Function(Function),
    Pow,
    Symbol(char),
    End,
}

#[derive(Clone, Copy, Debug)]
struct Lexeme {
    token: Token,
    col: usize,
}
struct Parser {
    tokens: Vec<Lexeme>,
    pos: usize,
    variable: char,
    strict: bool,
    nodes: usize,
    in_abs: usize,
}
type Error = (usize, Problem);
type Parsed<T> = Result<T, Error>;

fn normalize(ch: char) -> char {
    match ch {
        '！'..='～' => char::from_u32(ch as u32 - 0xfee0)
            .unwrap()
            .to_ascii_lowercase(),
        '−' | '–' => '-',
        '×' | '·' | '⋅' | '・' => '*',
        '÷' | '⁄' => '/',
        'Π' => 'π',
        _ => ch.to_ascii_lowercase(),
    }
}

pub(crate) fn decimal(v: f64) -> String {
    // Yulang's floating point literals must keep a decimal point even for
    // integers. Avoid expanding very small values into a long row of zeros.
    if v != 0. && v.abs() < 0.000001 {
        let s = format!("{v:e}");
        let (m, e) = s.split_once('e').unwrap();
        return format!("{m}{}e{e}", if m.contains('.') { "" } else { ".0" });
    }
    let s = v.to_string();
    if v.fract() == 0. {
        format!("{s}.0")
    } else {
        s
    }
}

pub(crate) fn literal(raw: &str) -> Option<f64> {
    let v = raw.parse::<f64>().ok()?;
    (v.abs() <= 1.0e12 && (v == 0. || v.abs() >= 1.0e-12)).then_some(v)
}

fn lex(input: &str, strict: bool) -> Parsed<Vec<Lexeme>> {
    if input.len() > 4096 {
        return Err((1, Problem::Complex));
    }
    if strict && input.contains("--") {
        return Err((1, Problem::Syntax));
    }
    let s: Vec<_> = input
        .chars()
        .map(|c| if strict { c } else { normalize(c) })
        .collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if tokens.len() > MAX_NODES * 4 {
            return Err((i + 1, Problem::Complex));
        }
        let start = i;
        let col = i + 1;
        let c = s[i];
        i += 1;
        let token = match c {
            c if c.is_whitespace() => continue,
            '(' | ')' | '+' | '-' | '/' | ',' => Token::Symbol(c),
            '*' if !strict && s.get(i) == Some(&'*') => {
                i += 1;
                Token::Symbol('^')
            }
            '*' => Token::Symbol('*'),
            '^' | '=' | '[' | ']' | '|' if !strict => Token::Symbol(c),
            'π' if !strict => Token::Variable('π'),
            '√' if !strict => Token::Function(Function::Sqrt),
            '⁰' | '¹' | '²' | '³' | '⁴' | '⁵' | '⁶' | '⁷' | '⁸' | '⁹' | '⁻' if !strict =>
            {
                tokens.push(Lexeme {
                    token: Token::Symbol('^'),
                    col,
                });
                if c == '⁻' {
                    tokens.push(Lexeme {
                        token: Token::Symbol('-'),
                        col,
                    });
                } else {
                    i -= 1;
                }
                let mut value = 0.;
                let first = i;
                while let Some(&digit) = s.get(i) {
                    let Some(n) = "⁰¹²³⁴⁵⁶⁷⁸⁹".chars().position(|d| d == digit)
                    else {
                        break;
                    };
                    value = value * 10. + n as f64;
                    i += 1;
                }
                if i == first || value > 1.0e12 {
                    return Err((col, Problem::Number));
                }
                Token::Number(value)
            }
            '0'..='9' | '.' => {
                while s.get(i).is_some_and(char::is_ascii_digit) {
                    i += 1;
                }
                if c != '.' && s.get(i) == Some(&'.') {
                    i += 1;
                    if strict && !s.get(i).is_some_and(char::is_ascii_digit) {
                        return Err((col, Problem::Number));
                    }
                    while s.get(i).is_some_and(char::is_ascii_digit) {
                        i += 1;
                    }
                }
                if s.get(i) == Some(&'e') {
                    let mut j = i + 1;
                    if matches!(s.get(j), Some('+' | '-')) {
                        j += 1;
                    }
                    if s.get(j).is_some_and(char::is_ascii_digit) {
                        i = j + 1;
                        while s.get(i).is_some_and(char::is_ascii_digit) {
                            i += 1;
                        }
                    }
                }
                if (strict && c == '.') || s.get(i) == Some(&'.') {
                    return Err((col, Problem::Number));
                }
                let raw: String = s[start..i].iter().collect();
                Token::Number(literal(&raw).ok_or((col, Problem::Number))?)
            }
            'a'..='z' => {
                while s
                    .get(i)
                    .is_some_and(|c| c.is_ascii_lowercase() || *c == '_')
                {
                    i += 1;
                }
                let raw: String = s[start..i].iter().collect();
                if raw.len() == 1 && "abcxyt".contains(c) {
                    Token::Variable(c)
                } else if !strict && raw.len() == 1 && "fgh".contains(c) {
                    Token::Symbol(c)
                } else if !strict && raw.len() > 1 && raw.chars().all(|v| "abcxyt".contains(v)) {
                    for (j, v) in raw.chars().enumerate() {
                        tokens.push(Lexeme {
                            token: Token::Variable(v),
                            col: col + j,
                        });
                    }
                    continue;
                } else {
                    let name = if strict {
                        raw.strip_prefix("plot_").ok_or((col, Problem::Name))?
                    } else {
                        raw.as_str()
                    };
                    match name {
                        "sin" => Token::Function(Function::Sin),
                        "cos" => Token::Function(Function::Cos),
                        "tan" => Token::Function(Function::Tan),
                        "abs" => Token::Function(Function::Abs),
                        "exp" => Token::Function(Function::Exp),
                        "ln" => Token::Function(Function::Ln),
                        "log" => Token::Function(Function::Log),
                        "sqrt" => Token::Function(Function::Sqrt),
                        "pi" => Token::Variable('π'),
                        "e" => Token::Variable('e'),
                        "pow" => Token::Pow,
                        _ => return Err((col, Problem::Name)),
                    }
                }
            }
            _ => return Err((col, Problem::Syntax)),
        };
        tokens.push(Lexeme { token, col });
    }
    tokens.push(Lexeme {
        token: Token::End,
        col: i + 1,
    });
    Ok(tokens)
}

impl Parser {
    fn new(text: &str, variable: char, strict: bool) -> Parsed<Self> {
        Ok(Self {
            tokens: lex(text, strict)?,
            pos: 0,
            variable,
            strict,
            nodes: 0,
            in_abs: 0,
        })
    }

    fn token(&self) -> Token {
        self.tokens[self.pos].token
    }
    fn error(&self, kind: Problem) -> Error {
        (self.tokens[self.pos].col, kind)
    }
    fn take(&mut self, expected: char) -> bool {
        if self.token() != Token::Symbol(expected) {
            return false;
        }
        self.pos += 1;
        true
    }
    fn require(&mut self, expected: char) -> Parsed<()> {
        if self.take(expected) {
            Ok(())
        } else {
            Err(self.error(Problem::Syntax))
        }
    }
    fn end(&self) -> Parsed<()> {
        if self.token() == Token::End {
            Ok(())
        } else {
            Err(self.error(Problem::Syntax))
        }
    }
    fn node(&mut self) -> Parsed<()> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.error(Problem::Complex));
        }
        Ok(())
    }

    // Pratt binding powers. Exponentiation associates to the right and
    // binds more tightly than a unary sign, so -x^2 and (-x)^2 differ.
    fn expr(&mut self, min: u8, depth: usize) -> Parsed<Expr> {
        // A negative operand needs explicit grouping in Yulang, including
        // double negatives. Do not count those extra parentheses as nodes.
        if depth
            > if self.strict {
                MAX_DEPTH * 2
            } else {
                MAX_DEPTH
            }
        {
            return Err(self.error(Problem::Complex));
        }
        let t = self.token();
        if !matches!(t, Token::Symbol('(' | '+')) {
            self.node()?;
        }
        let error = self.error(Problem::Syntax);
        if t == Token::End {
            return Err(error);
        }
        self.pos += 1;
        let mut left = match t {
            Token::Number(n) => Expr::Number(n),
            Token::Variable(v)
                if "πe".contains(v)
                    || self.variable == v
                    || (self.variable != ' ' && "abc".contains(v)) =>
            {
                Expr::Variable(v)
            }
            Token::Variable(_) => return Err((error.0, Problem::Variable)),
            Token::Symbol('-') => {
                if self.strict && self.token() == Token::Symbol('-') {
                    return Err(error);
                }
                Expr::Neg(Box::new(self.expr(5, depth + 1)?))
            }
            Token::Symbol('+') if !self.strict => self.expr(5, depth + 1)?,
            Token::Symbol('(') => {
                let a = self.expr(0, depth + 1)?;
                self.require(')')?;
                a
            }
            Token::Symbol('|') => {
                self.in_abs += 1;
                let a = self.expr(0, depth + 1)?;
                self.require('|')?;
                self.in_abs -= 1;
                Expr::Apply(Function::Abs, Box::new(a))
            }
            Token::Function(f) => {
                let a = if self.take('(') {
                    let a = self.expr(0, depth + 1)?;
                    self.require(')')?;
                    a
                } else if !self.strict {
                    self.expr(5, depth + 1)?
                } else {
                    return Err(error);
                };
                Expr::Apply(f, Box::new(a))
            }
            Token::Pow => {
                self.require('(')?;
                let a = self.expr(0, depth + 1)?;
                self.require(',')?;
                let b = self.expr(0, depth + 1)?;
                self.require(')')?;
                Expr::Binary('^', Box::new(a), Box::new(b))
            }
            _ => return Err(error),
        };
        loop {
            let (op, l, r, implicit) = match self.token() {
                Token::Symbol(c @ ('+' | '-')) => (c, 1, 2, false),
                Token::Symbol(c @ ('*' | '/')) => (c, 3, 4, false),
                Token::Symbol('^') => ('^', 7, 6, false),
                Token::Symbol('|') if self.in_abs == 0 => ('*', 3, 4, true),
                Token::Variable(_) | Token::Function(_) | Token::Symbol('(') | Token::Pow
                    if !self.strict =>
                {
                    ('*', 3, 4, true)
                }
                _ => break,
            };
            if l < min {
                break;
            }
            self.node()?;
            if !implicit {
                self.pos += 1;
            }
            let right = self.expr(r, depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }
}

pub(crate) fn scalar(text: &str) -> Option<f64> {
    let mut parser = Parser::new(text, ' ', false).ok()?;
    let value = parser.expr(0, 0).ok()?.eval(0., [0.; 3]);
    parser.end().ok()?;
    (value.is_finite() && (value == 0. || value.abs() >= 1.0e-12)).then_some(value)
}

// Lexer columns count Unicode scalar values. Both editors send byte offsets.
fn byte_offsets(line: &str) -> Vec<usize> {
    line.char_indices()
        .map(|(i, _)| i)
        .chain([line.len()])
        .collect()
}

/// A single token, never a substring of a decimal, a power written with
/// superscripts, or an exponent in scientific notation.
pub(super) fn number_at(
    line: &str,
    selection: std::ops::Range<usize>,
) -> Option<(std::ops::Range<usize>, f64)> {
    let tokens = lex(line, false).ok()?;
    let bytes = byte_offsets(line);
    // A selection may include the leading sign. Leave the operator in
    // place so x-2 and -2² keep their meaning after the replacement.
    let selected = line.get(selection.clone())?.trim();
    let selected = selected
        .strip_prefix(|c| matches!(normalize(c), '+' | '-'))
        .unwrap_or(selected)
        .trim_start();
    for pair in tokens.windows(2) {
        let Token::Number(n) = pair[0].token else {
            continue;
        };
        let start = bytes[pair[0].col - 1];
        let literal = line[start..bytes[pair[1].col - 1]].trim_end();
        if !literal.starts_with(|c: char| matches!(normalize(c), '0'..='9' | '.')) {
            continue;
        }
        let end = start + literal.len();
        if (selection.is_empty() && (start..=end).contains(&selection.start))
            || (selected == literal && selection.start <= start && selection.end >= end)
        {
            return Some((start..end, n));
        }
    }
    None
}

/// Freeze one row only. Lexing prevents e.g. replacing the 'a' of tan and
/// lets us keep operators, full-width notation and the user's spacing.
pub(super) fn substitute(line: &str, name: char, value: &str) -> Option<String> {
    let tokens = lex(line, false).ok()?;
    let bytes = byte_offsets(line);
    let mut next = String::new();
    let mut at = 0;
    let number =
        value.starts_with(|c: char| c.is_ascii_digit() || c == '.') && literal(value).is_some();
    for (i, item) in tokens.iter().enumerate() {
        if item.token != Token::Variable(name) {
            continue;
        }
        next.push_str(&line[at..bytes[item.col - 1]]);
        // 2a, xa and ab must not become a joined number or identifier.
        // Parentheses also preserve the sign of the base of a power.
        let implicit = i > 0
            && matches!(
                tokens[i - 1].token,
                Token::Number(_) | Token::Variable(_) | Token::Symbol(')' | '|')
            );
        if number && !implicit {
            next.push_str(value);
        } else {
            next.push('(');
            next.push_str(value);
            next.push(')');
        }
        at = bytes[item.col];
    }
    if at == 0 {
        return None;
    }
    next.push_str(&line[at..]);
    Equation::parse(&next).ok()?;
    Some(next)
}

impl Expr {
    pub(crate) fn read_yu(raw: &str, var: char) -> Option<Self> {
        let mut parser = Parser::new(raw, var, true).ok()?;
        let expr = parser.expr(0, 0).ok()?;
        parser.end().ok()?;
        Some(expr)
    }

    pub(crate) fn eval(&self, u: f64, params: [f64; 3]) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Variable('π') => PI,
            Self::Variable('e') => E,
            Self::Variable(v @ 'a'..='c') => params[(*v as u8 - b'a') as usize],
            Self::Variable(_) => u,
            Self::Neg(e) => -e.eval(u, params),
            Self::Apply(f, a) => f.eval(a.eval(u, params)),
            Self::Binary(op, a, b) => {
                let a = a.eval(u, params);
                let b = b.eval(u, params);
                if !a.is_finite() || !b.is_finite() {
                    return f64::NAN;
                }
                match op {
                    '+' => a + b,
                    '-' => a - b,
                    '*' => a * b,
                    '/' => a / b,
                    '^' if a == 0. && b <= 0. => f64::NAN,
                    '^' if b.abs() <= 1024. => a.powf(b),
                    _ => f64::NAN,
                }
            }
        }
    }

    // Parenthesize when reparsing could change the tree, including sums
    // inside right operands. This preserves floating point evaluation order.
    fn format(&self, yu: bool, outer: u8) -> String {
        let (s, level) = match self {
            Self::Number(n) => return if yu { decimal(*n) } else { n.to_string() },
            Self::Variable(c) => {
                return match (yu, c) {
                    (true, 'π') => "plot_pi".into(),
                    (true, 'e') => "plot_e".into(),
                    _ => c.to_string(),
                }
            }
            Self::Neg(v) => (format!("-{}", v.format(yu, if yu { 6 } else { 5 })), 5),
            Self::Apply(f, v) => {
                return format!(
                    "{}{}({})",
                    if yu { "plot_" } else { "" },
                    f.name(),
                    v.format(yu, 0)
                )
            }
            Self::Binary('^', a, b) if yu => {
                return format!("plot_pow({}, {})", a.format(yu, 0), b.format(yu, 0))
            }
            // A signed exponent is a valid prefix expression. Extra pairs
            // of parentheses around each sign would increase the depth on
            // every reopen (x^-x^-x is already right-associative).
            Self::Binary('^', a, b) => (format!("{}^{}", a.format(yu, 8), b.format(yu, 5)), 7),
            Self::Binary(op, a, b) => {
                let n = if matches!(op, '+' | '-') { 1 } else { 3 };
                let gap = if yu || n == 1 { " " } else { "" };
                (
                    format!("{}{gap}{op}{gap}{}", a.format(yu, n), b.format(yu, n + 1)),
                    n,
                )
            }
        };
        if level < outer {
            format!("({s})")
        } else {
            s
        }
    }
    pub(crate) fn code(&self) -> String {
        self.format(true, 0)
    }
}

impl Equation {
    pub(crate) fn parse(text: &str) -> Parsed<Self> {
        let row = Self::field(text)?;
        // Both forms must fit the same editing budget. Mixed pow(...) and
        // infix powers can produce more grouping on reopening than the
        // input needed. Reject that case before it can reach a manuscript.
        let canonical = row.text();
        if canonical != text && Self::field(&canonical).as_ref() != Ok(&row) {
            return Err((1, Problem::Complex));
        }
        Ok(row)
    }

    fn field(text: &str) -> Parsed<Self> {
        let mut p = Parser::new(text, 'x', false)?;
        // A tuple at the outer level denotes a parametric curve. Parentheses
        // around a scalar subexpression remain ordinary grouping.
        let tokens = &p.tokens;
        let first = tokens[0].token;
        let mut level = 0;
        let pair = first == Token::Symbol('(')
            && tokens.iter().any(|item| {
                match item.token {
                    Token::Symbol('(') => level += 1,
                    Token::Symbol(')') => level -= 1,
                    Token::Symbol(',') if level == 1 => return true,
                    _ => {}
                }
                false
            });
        if pair {
            p.variable = 't';
            p.require('(')?;
            let x = p.expr(0, 0)?;
            p.require(',')?;
            let y = p.expr(0, 0)?;
            p.require(')')?;
            let (start, end) = if p.take('[') {
                p.variable = ' ';
                let lo = p.expr(0, 0)?.eval(0., [0.; 3]);
                p.require(',')?;
                let hi = p.expr(0, 0)?.eval(0., [0.; 3]);
                p.require(']')?;
                (lo, hi)
            } else {
                (0., TAU)
            };
            p.end()?;
            if !super::interval(start, end) {
                return Err(p.error(Problem::Range));
            }
            return Ok(Self::Parametric { x, y, start, end });
        }
        if let Token::Symbol('f' | 'g' | 'h') = first {
            p.pos += 1;
            p.require('(')?;
            let Token::Variable(v @ ('x' | 'y')) = p.token() else {
                return Err(p.error(Problem::Variable));
            };
            p.variable = v;
            p.pos += 1;
            p.require(')')?;
            p.require('=')?;
        } else if let Token::Variable(v @ ('x' | 'y')) = first {
            if p.tokens[1].token == Token::Symbol('=') {
                p.pos += 2;
                p.variable = if v == 'x' { 'y' } else { 'x' };
            }
        }
        let expression = p.expr(0, 0)?;
        p.end()?;
        Ok(if p.variable == 'x' {
            Self::Y(expression)
        } else {
            Self::X(expression)
        })
    }
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Y(e) => format!("y = {}", e.format(false, 0)),
            Self::X(e) => format!("x = {}", e.format(false, 0)),
            Self::Parametric { x, y, start, end } => {
                let mut text = format!("({}, {})", x.format(false, 0), y.format(false, 0));
                if *start != 0. || *end != TAU {
                    text.push_str(&format!(" [{start}, {end}]"));
                }
                text
            }
        }
    }
}
