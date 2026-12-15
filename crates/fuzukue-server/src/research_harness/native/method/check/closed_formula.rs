use std::collections::HashSet;
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use regex::Regex;

use super::message;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)@[A-Za-z][A-Za-z0-9]*|\\[A-Za-z]+|\\.|[A-Za-z][A-Za-z0-9]*|[0-9]+|\s+|.").unwrap()
});
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9]*$").unwrap());
static OPERATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9 ]*$").unwrap());
static RELATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[=<>]|\\(?:in|notin|subset(?:eq)?|supseteq|leq?|geq?|lt|gt|ne|neq|equiv|approx|sim|asymp|propto|succeq|prec|succ|perp))$").unwrap()
});
static TEX: LazyLock<HashSet<&'static str>> = LazyLock::new(|| r"
    \frac \tfrac \sqrt \left \right \big \Big \bigl \bigr \Bigl \Bigr
    \lvert \rvert \lVert \rVert \langle \rangle \lceil \rceil \lfloor \rfloor
    \{ \} \, \; \! \quad \qquad \mid \colon \dots \cdots \ldots
    \in \notin \subset \subseteq \supseteq \cup \cap \setminus \times \varnothing
    \to \mapsto \longrightarrow \circ \cdot \otimes \oplus \odot \pm \mp
    \wedge \vee \neg \implies \Rightarrow \iff \Leftrightarrow
    \le \leq \ge \geq \lt \gt \ne \neq \equiv \approx \sim \asymp \propto
    \succeq \prec \succ \perp \top \infty \partial \nabla \pi
    \sin \cos \log \ln \exp \min \max \sup \inf \ker \det \dim \lim
    \overline \bar \widehat \hat \widetilde \tilde \dot \ddot \star \dagger
    \int \sum \prod \mathinner \substack \Chi
".split_whitespace().collect());
const GREEK: &str = "alpha beta gamma delta epsilon varepsilon zeta eta theta kappa lambda mu nu xi rho sigma tau phi varphi psi omega Delta Sigma Psi Gamma Lambda Omega";

fn display_name(name: &str) -> String {
    let bytes = name.as_bytes();
    if GREEK.split_whitespace().any(|candidate| candidate == name) {
        format!("\\{name}")
    } else if bytes.len() == 1 {
        name.to_owned()
    } else if bytes[1..].iter().all(u8::is_ascii_digit) {
        format!("{}_{{{}}}", &name[..1], &name[1..])
    } else {
        format!("\\mathrm{{{name}}}")
    }
}

struct Formula<'a> {
    tokens: std::iter::Peekable<regex::Matches<'static, 'a>>,
    scope: HashSet<String>,
    depth: usize,
}

impl<'a> Formula<'a> {
    fn peek(&mut self) -> Option<&'a str> {
        self.tokens.peek().map(|token| token.as_str())
    }

    fn next(&mut self) -> Option<&'a str> {
        self.tokens.next().map(|token| token.as_str())
    }

    fn expect(&mut self, token: &str) -> Result<()> {
        let actual = self.peek();
        ensure!(actual == Some(token), "{}", message("formula_expected", &[
            token, actual.unwrap_or(&super::MESSAGES.text["formula_end"]),
        ]));
        self.next();
        Ok(())
    }

    fn plain_group(&mut self, pattern: &Regex) -> Result<String> {
        self.expect("{")?;
        let mut name = String::new();
        while let Some(token) = self.peek().filter(|token| *token != "}") {
            name.push_str(token);
            self.next();
        }
        self.expect("}")?;
        ensure!(pattern.is_match(&name), "{}", message("formula_bad_symbol", &[&name]));
        Ok(name)
    }

    fn group(&mut self, statement: bool) -> Result<String> {
        ensure!(self.depth < 128, "maximum recursion depth exceeded");
        self.expect("{")?;
        self.depth += 1;
        let value = self.expression(statement)?;
        self.depth -= 1;
        self.expect("}")?;
        ensure!(!value.trim().is_empty(), "{}", message("formula_empty_group", &[]));
        Ok(value)
    }

    fn bind(&mut self, command: &str) -> Result<String> {
        let name = self.plain_group(&NAME)?;
        ensure!(!self.scope.contains(&name), "{}", message("formula_duplicate_variable", &[&name]));
        let domain = self.group(false)?;
        self.scope.insert(name.clone());
        let predicate = matches!(command, "all" | "some" | "one" | "setof");
        let body = self.group(predicate)?;
        self.scope.remove(&name);
        let variable = display_name(&name);
        Ok(match command {
            "setof" => format!("\\left\\{{{variable}\\in {domain}\\mid {body}\\right\\}}"),
            "limto" => format!("\\lim_{{{variable}\\to {domain}}}\\left({body}\\right)"),
            "sumover" => format!("\\sum_{{{variable}\\in {domain}}}\\left({body}\\right)"),
            "fn" => format!("\\left({variable}\\in {domain}\\mapsto {body}\\right)"),
            quantifier => {
                let macro_name = match quantifier { "all" => r"\forall", "some" => r"\exists", _ => r"\exists!" };
                let condition = if domain.trim() == "*" { String::new() } else { format!("\\in {domain}") };
                format!("{macro_name} {variable}{condition},\\ \\left[{body}\\right]")
            }
        })
    }

    fn expression(&mut self, statement: bool) -> Result<String> {
        let mut parts = Vec::new();
        let mut has_relation = false;
        while let Some(token) = self.peek().filter(|token| *token != "}") {
            if token == "{" {
                parts.push(format!("{{{}}}", self.group(false)?));
                continue;
            }
            self.next();
            has_relation |= RELATION.is_match(token) || matches!(token, r"\pred" | r"\all" | r"\some" | r"\one");
            if let Some(name) = token.strip_prefix('@') {
                ensure!(self.scope.contains(name), "{}", message("formula_free_variable", &[name]));
                parts.push(format!("{{{}}}", display_name(name)));
            } else if let Some(command) = token.strip_prefix('\\') {
                match command {
                    "all" | "some" | "one" | "setof" | "sumover" | "limto" | "fn" => parts.push(self.bind(command)?),
                    "op" | "operatorname" | "pred" | "mathrm" | "mathbb" | "mathcal" => {
                        let name = self.plain_group(&OPERATOR)?;
                        if command == "pred" {
                            ensure!(self.peek() == Some("("), "{}", message("formula_predicate", &[&name]));
                        }
                        let operator = if matches!(command, "op" | "pred") { "operatorname" } else { command };
                        parts.push(format!("\\{operator}{{{name}}}"));
                    }
                    _ if TEX.contains(token) => parts.push(token.to_owned()),
                    _ => anyhow::bail!("{}", message("formula_bad_command", &[token])),
                }
            } else if token.is_ascii() && (
                token.bytes().all(|byte| byte.is_ascii_whitespace() || byte == 0x0b)
                || token.bytes().all(|byte| byte.is_ascii_digit())
                || "+-*/=<>^_()[]|.,:;!".contains(token)
            ) {
                parts.push(token.to_owned());
            } else {
                anyhow::bail!("{}", message("formula_unbound", &[token]));
            }
        }
        if statement {
            ensure!(has_relation, "{}", message("formula_relation", &[]));
            ensure!(!parts.last().is_some_and(|part| RELATION.is_match(part.trim_end())),
                "{}", message("formula_relation_term", &[]));
        }
        Ok(parts.concat())
    }
}

fn parse_expression(source: &str, scope: &HashSet<String>, statement: bool) -> Result<String> {
    let mut formula = Formula { tokens: TOKEN.find_iter(source.trim()).peekable(), scope: scope.clone(), depth: 0 };
    let result = formula.expression(statement)?;
    ensure!(!result.is_empty() && formula.peek().is_none(), "{}", message("formula_empty", &[]));
    Ok(result)
}

pub(super) fn closed_tex(source: Option<&str>) -> Result<String> {
    let source = source.map(str::trim).filter(|source| !source.is_empty())
        .with_context(|| message("formula_missing", &[]))?;
    let mut scope = HashSet::new();
    let mut domains = Vec::new();
    let body = if let Some((bindings, body)) = source.split_once(" :: ") {
        for declaration in bindings.split(';').map(str::trim) {
            let (name, domain) = declaration.split_once(':').filter(|(name, _)| NAME.is_match(name) && !scope.contains(*name))
                .with_context(|| message("formula_bad_binding", &[declaration]))?;
            let name_tex = display_name(name);
            let domain = if domain.trim() == "*" { String::new() } else { format!("\\in {}", parse_expression(domain, &scope, false)?) };
            domains.push(format!("&\\forall {name_tex}{domain},"));
            scope.insert(name.to_owned());
        }
        body
    } else {
        source
    };
    let conclusion = parse_expression(body, &scope, true)?;
    if domains.is_empty() {
        return Ok(conclusion);
    }
    domains.push(format!("&\\left[{conclusion}\\right]"));
    Ok(format!("\\begin{{aligned}}{}\\end{{aligned}}", domains.join(r"\\ ")))
}
