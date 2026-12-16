//! Scope-aware checking of one numbered derivation, with separate rule sets.
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

use super::{
    formula::{self, Expr},
    Options, Report,
};

static REFS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:–[0-9]+)?").unwrap());

type Rule = (&'static str, &'static str, &'static str);
const BASIC: &[Rule] = &[
    ("fxc-nd-proof", "PR", "前提"),
    ("fxc-nd-scope", "AS", "追加仮定"),
    ("fxc-nd-reiteration", "R", "再掲"),
    ("fxc-nd-and-intro", "∧I", "連言の導入"),
    ("fxc-nd-and-elim", "∧E", "連言の除去"),
    ("fxc-nd-if-intro", "→I", "条件文の導入"),
    ("fxc-nd-if-elim", "→E", "条件文の除去"),
    ("fxc-nd-iff-intro", "↔I", "双条件文の導入"),
    ("fxc-nd-iff-elim", "↔E", "双条件文の除去"),
    ("fxc-nd-or-intro", "∨I", "選言の導入"),
    ("fxc-nd-or-elim", "∨E", "選言の除去"),
    ("fxc-nd-not-intro", "¬I", "否定の導入"),
    ("fxc-nd-not-elim", "¬E", "否定の除去"),
    ("fxc-nd-ip", "IP", "背理法"),
    ("fxc-nd-explosion", "X", "爆発律"),
];
const EXTRA: &[Rule] = &[
    ("fxc-dr-ds", "DS", "選言三段論法"),
    ("fxc-dr-mt", "MT", "モードゥス・トレンス"),
    ("fxc-dr-dne", "DNE", "二重否定の除去"),
    ("fxc-dr-lem", "LEM", "排中律の規則"),
    ("fxc-dr-dem", "DeM", "ド・モルガンの規則"),
];
const FOL: &[Rule] = &[
    ("fxc-pr-36-all-elim", "∀E", "全称除去"),
    ("fxc-pr-36-all-intro", "∀I", "全称導入"),
    ("fxc-pr-36-exists-intro", "∃I", "存在導入"),
    ("fxc-pr-36-exists-elim", "∃E", "存在除去"),
    ("fxc-pr-38-cq", "CQ", "量化子変換"),
    ("fxc-pr-39-id-intro", "=I", "同一性導入"),
    ("fxc-pr-39-id-elim", "=E", "同一性除去"),
];

struct Statement {
    expr: Expr,
    // The innermost assumption suffices because every AS has a unique line.
    scope: Option<usize>,
}

enum Citation<'a> {
    Line(&'a Expr),
    Block(&'a Expr, &'a Expr),
}

#[derive(Default)]
pub(super) struct Derivation {
    statements: Vec<Statement>,
    open: Vec<usize>,
    // Start -> (last line, enclosing assumption at discharge).
    closed: BTreeMap<usize, (usize, Option<usize>)>,
    premise_count: usize,
    arities: BTreeMap<String, usize>,
}

impl Derivation {
    fn statement(&self, n: usize) -> Result<&Statement> {
        self.statements
            .get(n.checked_sub(1).context("no line 0")?)
            .with_context(|| format!("missing or forward line {n}"))
    }

    fn visible(&self, scope: Option<usize>) -> bool {
        scope.is_none_or(|id| self.open.contains(&id))
    }

    fn reference(&self, text: &str) -> Result<Citation<'_>> {
        if let Some((first, last)) = text.split_once('–') {
            let (start, end) = (first.parse()?, last.parse()?);
            let &(finish, parent) = self
                .closed
                .get(&start)
                .context("expected discharged subproof")?;
            let last = self.statement(end)?;
            ensure!(
                finish == end && self.visible(parent) && last.scope == Some(start),
                "invalid subproof range {text}"
            );
            Ok(Citation::Block(&self.statement(start)?.expr, &last.expr))
        } else {
            let row = self.statement(text.parse()?)?;
            ensure!(self.visible(row.scope), "line {text} outside open context");
            Ok(Citation::Line(&row.expr))
        }
    }

    fn fresh(&self, name: &str) -> bool {
        !self.statements[..self.premise_count]
            .iter()
            .any(|s| s.expr.contains(name))
            && !self
                .open
                .iter()
                .any(|n| self.statements[n - 1].expr.contains(name))
    }

    fn valid(&self, rule: &str, target: &Expr, refs: &[Citation<'_>]) -> bool {
        use Citation::*;
        use Expr::{Bottom, Equal};
        match (rule, refs) {
            ("PR" | "AS", []) => true,
            ("R", [Line(a)]) => target == *a,
            ("∧I", [Line(a), Line(b)]) | ("→I", [Block(a, b)]) => {
                target.sides(if rule == "∧I" { '∧' } else { '→' }) == Some((*a, *b))
            }
            ("∧E", [Line(src)]) => src
                .sides('∧')
                .is_some_and(|(a, b)| target == a || target == b),
            ("→E", [Line(cond), Line(a)]) => cond.sides('→') == Some((*a, target)),
            ("↔I", [Block(a, b), Block(c, d)]) => {
                a == d
                    && b == c
                    && target
                        .sides('↔')
                        .is_some_and(|(x, y)| (x, y) == (*a, *b) || (x, y) == (*b, *a))
            }
            ("↔E", [Line(iff), Line(side)]) => iff
                .sides('↔')
                .is_some_and(|(x, y)| (x, y) == (*side, target) || (x, y) == (target, *side)),
            ("∨I", [Line(x)]) => target.sides('∨').is_some_and(|(a, b)| *x == a || *x == b),
            ("∨E", [Line(disj), Block(a, b), Block(c, d)]) => {
                *b == target
                    && *d == target
                    && disj
                        .sides('∨')
                        .is_some_and(|(x, y)| (x, y) == (*a, *c) || (x, y) == (*c, *a))
            }
            ("¬I", [Block(a, b)]) => *b == &Bottom && target.negates(a),
            ("¬E", [Line(neg), Line(a)]) => target == &Bottom && neg.negates(a),
            ("IP", [Block(neg, b)]) => *b == &Bottom && neg.negates(target),
            ("X", [Line(src)]) => *src == &Bottom,
            ("DS", [Line(disj), Line(neg)]) => disj.sides('∨').is_some_and(|(a, b)| {
                (neg.negates(a) && target == b) || (neg.negates(b) && target == a)
            }),
            ("MT", [Line(cond), Line(neg)]) => cond
                .sides('→')
                .is_some_and(|(a, b)| neg.negates(b) && target.negates(a)),
            ("DNE", [Line(src)]) => matches!(src,Expr::Not(inner) if inner.negates(target)),
            ("LEM", [Block(a, b), Block(neg, d)]) => neg.negates(a) && target == *b && target == *d,
            ("DeM", [Line(src)]) => src.de_morgan(target) || target.de_morgan(src),
            ("∀E", [Line(src)]) => src.has_instance('∀', target, |_| true),
            ("∀I", [Line(src)]) => {
                target.has_instance('∀', src, |n| self.fresh(n) && !target.contains(n))
            }
            ("∃I", [Line(src)]) => target.has_instance('∃', src, |_| true),
            ("∃E", [Line(src), Block(assumption, last)]) => {
                *last == target
                    && src.has_instance('∃', assumption, |n| {
                        self.fresh(n) && !src.contains(n) && !target.contains(n)
                    })
            }
            ("CQ", [Line(src)]) => src.converts(target) || target.converts(src),
            ("=I", []) => matches!(target,Equal(x,y) if x==y),
            ("=E", [Line(eq), Line(src)]) => {
                matches!(eq,Equal(a,b) if src.substitutes(target,a,b)||src.substitutes(target,b,a))
            }
            _ => false,
        }
    }

    pub fn row(
        &mut self,
        row: &regex::Captures<'_>,
        options: &Options,
        report: &mut Report,
    ) -> Result<()> {
        let n: usize = row[1].parse()?;
        ensure!(
            n == self.statements.len() + 1,
            "nonconsecutive Fitch line {n}"
        );
        let formula = &row[2];
        let plain = formula.trim_start_matches(r"\mid\;");
        let depth = (formula.len() - plain.len()) / r"\mid\;".len();
        let expr = formula::parse(plain, options.fol, &mut self.arities)?;
        let rationale = &row[3];
        let link = &row[4];
        let &(_, label, name) = BASIC
            .iter()
            .chain(EXTRA)
            .chain(FOL)
            .find(|r| r.0 == link)
            .context("unknown Fitch rule link")?;
        ensure!(
            options.additional || !EXTRA.iter().any(|r| r.0 == link),
            "{label} requires --additional"
        );
        ensure!(
            options.fol || !FOL.iter().any(|r| r.0 == link),
            "{label} requires --fol"
        );
        ensure!(
            rationale.contains(&format!("{name}（{label}）")),
            "mismatched rule or link for {label}"
        );
        let enclosing = if label == "AS" {
            depth
                .checked_sub(1)
                .context("assumption requires a scope marker")?
        } else {
            depth
        };
        ensure!(enclosing <= self.open.len(), "skipped an assumption level");
        while self.open.len() > enclosing {
            let start = self.open.pop().unwrap();
            self.closed
                .insert(start, (n - 1, self.open.last().copied()));
        }
        match label {
            "AS" => self.open.push(n),
            "PR" => {
                ensure!(
                    depth == 0 && n == self.premise_count + 1,
                    "premise must precede derivation"
                );
                self.premise_count += 1;
            }
            _ => (),
        }
        let refs = REFS
            .find_iter(rationale)
            .map(|m| self.reference(m.as_str()))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            self.valid(label, &expr, &refs),
            "invalid use of {label} at line {n}"
        );
        self.statements.push(Statement {
            expr,
            scope: self.open.last().copied(),
        });
        *report.rule_uses.entry(label).or_default() += 1;
        report.lines += 1;
        Ok(())
    }

    pub fn finish(&mut self, allow_open: bool, report: &mut Report) -> Result<()> {
        if self.statements.is_empty() {
            return Ok(());
        }
        if !allow_open && !self.open.is_empty() {
            bail!("unclosed assumption at {:?}", self.open)
        }
        report.groups += 1;
        *self = Self::default();
        Ok(())
    }
}
