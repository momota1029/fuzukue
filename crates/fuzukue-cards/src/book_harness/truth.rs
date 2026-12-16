//! Check explicit two-valued TeX arrays without invoking TeX or evaluating code.
use super::*;
use regex::{Captures, Regex};
use std::sync::LazyLock;

static ARRAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)\\begin\{array\}\s*\{([clr|]+)\}(.*?)\\end\{array\}").unwrap()
});
static COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[A-Za-z]+").unwrap());
static STYLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:mathrm|mathbf|boldsymbol)\s*(?:\{([^{}]*)\}|\s+([A-Za-z]))").unwrap()
});
static MATHCAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\mathcal\s*(?:\{([A-Z])\}|([A-Z]))").unwrap());

fn normalized(cell: &str) -> String {
    let mut text = MATHCAL
        .replace_all(cell, |cap: &Captures| {
            cap.get(1)
                .or_else(|| cap.get(2))
                .unwrap()
                .as_str()
                .to_lowercase()
        })
        .into_owned();
    for _ in 0..16 {
        let flat = STYLE.replace_all(&text, "$1$2");
        if flat == text {
            break;
        }
        text = flat.into_owned();
    }
    let replaced = COMMAND.replace_all(&text, |cap: &Captures| match &cap[0] {
        r"\neg" | r"\lnot" => "¬",
        r"\land" | r"\wedge" => "∧",
        r"\lor" | r"\vee" => "∨",
        r"\to" | r"\rightarrow" => "→",
        r"\leftrightarrow" => "↔",
        r"\left" | r"\right" => "",
        _ => "?",
    });
    replaced
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            c => c,
        })
        .collect()
}

// A binary connective needs explicit parentheses except at the top level.
// Compile once per column, then reuse for all valuations.
enum Expr {
    Input(usize),
    Not(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
}

impl Expr {
    fn parse(text: &str, inputs: &[String]) -> Result<Self> {
        type Tokens<'a> = std::iter::Peekable<std::str::Chars<'a>>;
        fn term(it: &mut Tokens<'_>, inputs: &[String], depth: usize) -> Result<Expr> {
            ensure!(depth < 64, "truth formula too deep");
            match it.next().context("missing term")? {
                '¬' => Ok(Expr::Not(Box::new(term(it, inputs, depth + 1)?))),
                '(' => {
                    let inner = expr(it, inputs, depth + 1)?;
                    ensure!(it.next() == Some(')'), "missing parentheses");
                    Ok(inner)
                }
                c => {
                    let index = inputs
                        .iter()
                        .position(|x| x.starts_with(c))
                        .with_context(|| format!("unknown input {c}"))?;
                    Ok(Expr::Input(index))
                }
            }
        }
        fn expr(it: &mut Tokens<'_>, inputs: &[String], depth: usize) -> Result<Expr> {
            let left = term(it, inputs, depth)?;
            if let Some(op) = it.next_if(|c| "∧∨→↔".contains(*c)) {
                Ok(Expr::Binary(
                    op,
                    Box::new(left),
                    Box::new(term(it, inputs, depth)?),
                ))
            } else {
                Ok(left)
            }
        }
        let mut it = text.chars().peekable();
        let expression = expr(&mut it, inputs, 0)?;
        ensure!(
            it.next().is_none(),
            "missing parentheses or trailing expression"
        );
        Ok(expression)
    }

    fn evaluate(&self, row: &[bool]) -> bool {
        match self {
            Self::Input(i) => row[*i],
            Self::Not(term) => !term.evaluate(row),
            Self::Binary(op, left, right) => {
                let (a, b) = (left.evaluate(row), right.evaluate(row));
                match op {
                    '∧' => a && b,
                    '∨' => a || b,
                    '→' => !a || b,
                    '↔' => a == b,
                    _ => unreachable!(),
                }
            }
        }
    }
}

fn verify(
    columns: &str,
    body: &str,
    witness: Option<&str>,
    aliases: Option<&BTreeMap<String, String>>,
) -> Result<serde_json::Value> {
    let n = columns.find('|').context("missing | after inputs")?;
    let text = body.replace(r"\hline", "");
    let mut lines = text.split(r"\\").filter(|line| !line.trim().is_empty());
    let head: Vec<_> = lines
        .next()
        .context("missing header")?
        .split('&')
        .map(normalized)
        .collect();
    ensure!(
        (1..=10).contains(&n) && n < head.len() && head.len() == columns.replace('|', "").len(),
        "invalid header"
    );
    let (names, formulas) = head.split_at(n);
    ensure!(
        names
            .iter()
            .all(|x| x.len() == 1 && x.as_bytes()[0].is_ascii_alphabetic())
            && names.iter().collect::<BTreeSet<_>>().len() == n,
        "invalid input variable"
    );
    if let Some(map) = aliases {
        ensure!(
            map.keys()
                .all(|k| formulas.contains(k) && !names.contains(k)),
            "unused alias or shadowed variable"
        );
    }
    let parsed: Vec<_> = formulas
        .iter()
        .map(|s| {
            let expression = aliases
                .and_then(|m| m.get(s))
                .map(|s| normalized(s))
                .unwrap_or_else(|| s.clone());
            Expr::parse(&expression, names).with_context(|| format!("invalid formula {expression}"))
        })
        .collect::<Result<_>>()?;
    let mut seen = BTreeSet::new();
    for (i, line) in lines.enumerate() {
        let i = i + 1;
        let row = line
            .split('&')
            .map(|s| match normalized(s).as_str() {
                "T" => Ok(true),
                "F" => Ok(false),
                _ => bail!("expected T or F in row {i}"),
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(row.len() == head.len(), "invalid row {i}");
        ensure!(seen.insert(row[..n].to_vec()), "duplicate input row {i}");
        for (j, expr) in parsed.iter().enumerate() {
            let want = expr.evaluate(&row);
            ensure!(
                row[n + j] == want,
                "row {i}, column {}: expected {}",
                n + j + 1,
                if want { "T" } else { "F" }
            );
        }
        if let Some(value) = witness {
            ensure!(
                i == 1 && row.last() == Some(&(value == "T")),
                "expected one row with final value {value}"
            );
        }
    }
    let rows = seen.len();
    let expected = if witness.is_some() { 1 } else { 1 << n };
    ensure!(rows == expected, "{} missing input rows", expected - rows);
    Ok(json!({"header":head, "rows":rows,"outputs":rows * parsed.len(),"witness":witness}))
}

pub(super) fn check(workspace: &Path, card: &ExcerptCard, args: &[String]) -> Result<()> {
    let [flag, count, args @ ..] = args else {
        bail!("{USAGE}")
    };
    let count = count.parse::<usize>()?;
    ensure!(flag == "--count" && count > 0, "{USAGE}");
    let mut witnesses = BTreeMap::new();
    let mut aliases: Option<BTreeMap<usize, BTreeMap<String, String>>> = None;
    for pair in args.chunks(2) {
        let [flag, spec] = pair else { bail!("{USAGE}") };
        if flag == "--aliases" && aliases.is_none() {
            let path = workspace_paths::resolve(workspace, workspace, Path::new(spec))?;
            aliases = Some(serde_json::from_slice(&fs::read(path)?)?);
            continue;
        }
        let (index, value) = spec.split_once('=').context("expected --witness N=T|F")?;
        let index = index.parse::<usize>()?;
        ensure!(
            flag == "--witness"
                && (1..=count).contains(&index)
                && matches!(value, "T" | "F")
                && witnesses.insert(index, value).is_none(),
            "invalid or repeated witness"
        );
    }
    let aliases = aliases.unwrap_or_default();
    ensure!(
        aliases.keys().all(|index| (1..=count).contains(index)),
        "unknown alias table"
    );
    let mut tables = vec![];
    let mut inputs = vec![];
    for part in &card.parts {
        let before = tables.len();
        for cap in ARRAY.captures_iter(&part.text) {
            let n = tables.len() + 1;
            tables.push(
                verify(
                    &cap[1],
                    &cap[2],
                    witnesses.get(&n).copied(),
                    aliases.get(&n),
                )
                .with_context(|| format!("{} table {n}", part.part))?,
            );
        }
        let found = tables.len() - before;
        ensure!(
            found == part.text.matches(r"\begin{array}").count()
                && found == part.text.matches(r"\end{array}").count(),
            "unsupported array in {}",
            part.part
        );
        inputs.push(&part.sha256);
    }
    ensure!(
        tables.len() == count,
        "expected {count} tables, got {}",
        tables.len()
    );
    write_json(&json!({"card":card.id, "inputs":inputs, "tables":tables}))
}
