//! Closed Calgary formulas. A binary expression has no implicit precedence.
//! Variables and names use disjoint alphabets, so a name cannot be captured.
use anyhow::{bail, ensure, Context, Result};
use regex::{Captures, Regex};
use std::{collections::BTreeMap, sync::LazyLock};

static MACRO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\([a-z]+|[,;!:])").unwrap());
static SUBSCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"_\{([0-9]+)\}").unwrap());
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z](?:_[0-9]+)?|[()=≠,¬∧∨→↔⊥∀∃]").unwrap());

#[derive(Debug, PartialEq)]
pub(super) enum Expr {
    Bottom,
    Pred(String, Vec<String>),
    Equal(String, String),
    Not(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
    Quantifier(char, String, Box<Expr>),
}

impl Expr {
    pub fn sides(&self, op: char) -> Option<(&Self, &Self)> {
        match self {
            Self::Binary(sign, a, b) if *sign == op => Some((a, b)),
            _ => None,
        }
    }

    pub fn negates(&self, other: &Self) -> bool {
        matches!(self, Self::Not(inner) if inner.as_ref() == other)
    }

    pub fn contains(&self, name: &str) -> bool {
        match self {
            Self::Bottom => false,
            Self::Pred(_, args) => args.iter().any(|value| value == name),
            Self::Equal(a, b) => a == name || b == name,
            Self::Not(expr) | Self::Quantifier(_, _, expr) => expr.contains(name),
            Self::Binary(_, a, b) => a.contains(name) || b.contains(name),
        }
    }

    // A substitution may only change terms. Crossing a binder for the
    // variable being instantiated leaves the entire shadowed formula intact.
    fn same_structure(
        &self,
        other: &Self,
        variable: Option<&str>,
        terms: &mut impl FnMut(&str, &str) -> bool,
    ) -> bool {
        use Expr::*;
        match (self, other) {
            (Bottom, Bottom) => true,
            (Pred(p, a), Pred(q, b)) => {
                p == q && a.len() == b.len() && a.iter().zip(b).all(|(x, y)| terms(x, y))
            }
            (Equal(a, b), Equal(x, y)) => terms(a, x) && terms(b, y),
            (Not(a), Not(b)) => a.same_structure(b, variable, terms),
            (Binary(op, a, b), Binary(sign, x, y)) => {
                op == sign
                    && a.same_structure(x, variable, terms)
                    && b.same_structure(y, variable, terms)
            }
            (Quantifier(q, v, a), Quantifier(r, w, b)) => {
                q == r
                    && v == w
                    && if variable == Some(v.as_str()) {
                        a == b
                    } else {
                        a.same_structure(b, variable, terms)
                    }
            }
            _ => false,
        }
    }

    pub fn has_instance(
        &self,
        operator: char,
        example: &Self,
        allowed: impl FnOnce(&str) -> bool,
    ) -> bool {
        let Self::Quantifier(op, variable, body) = self else {
            return false;
        };
        let mut name = None;
        *op == operator
            && body.same_structure(example, Some(variable), &mut |before, after| {
                if before != variable {
                    return before == after;
                }
                if !is_name(after) {
                    return false;
                }
                name.get_or_insert_with(|| after.to_owned()).as_str() == after
            })
            && name.as_deref().is_none_or(allowed)
    }

    pub fn substitutes(&self, result: &Self, old: &str, new: &str) -> bool {
        let mut used = false;
        self.same_structure(result, None, &mut |before, after| {
            if before == old && after == new {
                used = true;
                true
            } else {
                before == after
            }
        }) && used
    }

    pub fn converts(&self, other: &Self) -> bool {
        let Self::Not(inner) = self else { return false };
        matches!((inner.as_ref(),other), (Self::Quantifier(q,x,a),Self::Quantifier(r,y,b))
            if q!=r && x==y && b.negates(a))
    }

    pub fn de_morgan(&self, other: &Self) -> bool {
        let Self::Not(inner) = self else { return false };
        [('∨','∧'),('∧','∨')].iter().any(|&(op,dual)| {
            matches!((inner.sides(op),other.sides(dual)),(Some((a,b)),Some((x,y))) if x.negates(a) && y.negates(b))
        })
    }
}

fn is_name(s: &str) -> bool {
    matches!(s.as_bytes().first().copied(), Some(b'a'..=b'r'))
}
fn is_var(s: &str) -> bool {
    matches!(s.as_bytes().first().copied(), Some(b's'..=b'z'))
}

struct Parser<'a, 'b> {
    tokens: &'a [&'a str],
    bound: Vec<&'a str>,
    arities: &'b mut BTreeMap<String, usize>,
    fol: bool,
}

impl<'a> Parser<'a, '_> {
    fn take(&mut self) -> Result<&'a str> {
        let (token, rest) = self.tokens.split_first().context("missing formula term")?;
        self.tokens = rest;
        Ok(token)
    }
    fn term(&mut self) -> Result<String> {
        let token = self.take()?;
        ensure!(
            is_name(token) || self.bound.contains(&token),
            "invalid term or free variable {token}"
        );
        Ok(token.to_owned())
    }
    fn atom(&mut self, depth: usize) -> Result<Expr> {
        use Expr::*;
        ensure!(depth < 64, "Fitch formula too deep");
        match self
            .tokens
            .first()
            .copied()
            .context("empty Fitch formula")?
        {
            "(" => {
                self.take()?;
                let inner = self.expression(depth + 1)?;
                ensure!(self.take()? == ")", "unclosed grouping");
                Ok(inner)
            }
            "⊥" => {
                self.take()?;
                Ok(Bottom)
            }
            "¬" => {
                self.take()?;
                Ok(Not(Box::new(self.atom(depth + 1)?)))
            }
            "∀" | "∃" if self.fol => {
                let op = self.take()?.chars().next().unwrap();
                let var = self.take()?;
                ensure!(is_var(var), "expected variable after {op}");
                self.bound.push(var);
                let body = self.atom(depth + 1)?;
                self.bound.pop();
                Ok(Quantifier(op, var.to_owned(), Box::new(body)))
            }
            t if self.fol && (is_name(t) || is_var(t)) => {
                let a = self.term()?;
                let op = self.take()?;
                ensure!(matches!(op, "=" | "≠"), "expected equality");
                let eq = Equal(a, self.term()?);
                Ok(if op == "=" { eq } else { Not(Box::new(eq)) })
            }
            t if t.as_bytes()[0].is_ascii_uppercase() => {
                self.take()?;
                ensure!(self.fol || t.len() == 1, "subscripts require --fol");
                let mut args = Vec::new();
                if self.fol && self.tokens.first() == Some(&"(") {
                    self.take()?;
                    loop {
                        args.push(self.term()?);
                        match self.take()? {
                            ")" => break,
                            "," => (),
                            _ => bail!("expected comma or closing parenthesis"),
                        }
                    }
                }
                ensure!(
                    *self.arities.entry(t.to_owned()).or_insert(args.len()) == args.len(),
                    "changed arity of {t}"
                );
                Ok(Pred(t.to_owned(), args))
            }
            _ => bail!("unexpected formula token (first-order syntax requires --fol)"),
        }
    }

    fn expression(&mut self, depth: usize) -> Result<Expr> {
        let lhs = self.atom(depth)?;
        if matches!(self.tokens.first().copied(), Some("∧" | "∨" | "→" | "↔")) {
            let op = self.take()?.chars().next().unwrap();
            Ok(Expr::Binary(op, Box::new(lhs), Box::new(self.atom(depth)?)))
        } else {
            Ok(lhs)
        }
    }
}

pub(super) fn parse(input: &str, fol: bool, arities: &mut BTreeMap<String, usize>) -> Result<Expr> {
    ensure!(input.len() <= 16384, "Fitch formula too long");
    let expanded = MACRO.replace_all(input, |c: &Captures| match &c[1] {
        "land" => "∧",
        "lor" => "∨",
        "to" => "→",
        "leftrightarrow" => "↔",
        "neg" => "¬",
        "bot" => "⊥",
        "forall" if fol => "∀",
        "exists" if fol => "∃",
        "ne" | "neq" if fol => "≠",
        "," | ";" | "!" | ":" | "quad" if fol => "",
        "left" if fol && input[c.get(0).unwrap().end()..].starts_with('(') => "",
        "right" if fol && input[c.get(0).unwrap().end()..].starts_with(')') => "",
        _ => "?",
    });
    let text: String = SUBSCRIPT
        .replace_all(&expanded, "_$1")
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            _ => c,
        })
        .collect();
    let tokens: Vec<_> = TOKEN.find_iter(&text).map(|t| t.as_str()).collect();
    ensure!(
        tokens.iter().map(|t| t.len()).sum::<usize>() == text.len(),
        "invalid Fitch formula token"
    );
    let mut parser = Parser {
        tokens: &tokens,
        bound: Vec::new(),
        arities,
        fol,
    };
    let expr = parser.expression(0)?;
    ensure!(parser.tokens.is_empty(), "missing grouping or extra input");
    Ok(expr)
}
