//! AMS display constructs that need more than a one-command substitution.
use super::{arg, command, group, option, Document, Result};

/// A bracket after a math line break can be an interval at the start
/// of the next row. Only remove a recognizable spacing argument.
pub(super) fn after_break(s: &str) -> &str {
    let Some((value, rest)) = option(s) else {
        return s;
    };
    let value = value.trim();
    let unit = value.trim_start_matches(|c: char| c.is_ascii_digit() || "+-.".contains(c));
    let amount = &value[..value.len() - unit.len()];
    let length = matches!(
        unit.trim(),
        "pt" | "bp" | "em" | "ex" | "mm" | "cm" | "in" | "sp" | "pc" | "dd" | "cc" | "mu"
    );
    let skip = matches!(
        unit.trim(),
        r"\baselineskip" | r"\jot" | r"\arrayrulewidth" | r"\lineskip" | r"\normalbaselineskip"
    );
    if (length || skip) && amount.parse::<f64>().is_ok_and(f64::is_finite)
        || skip && matches!(amount, "" | "+" | "-")
    {
        return rest;
    }
    s
}

#[test]
fn row_intervals_are_not_vertical_skips() {
    assert_eq!(after_break("[2pt]a"), "a");
    assert_eq!(after_break("[-.2em]a"), "a");
    assert_eq!(after_break(r"[0.25\baselineskip]a"), "a");
    for row in ["[-1,1]&x=0", "[a,b]", "[1]", "[0,1)"] {
        assert_eq!(after_break(row), row);
    }
}

pub(super) fn groups<const N: usize>(mut s: &str) -> Option<([&str; N], &str)> {
    let mut parts = [""; N];
    for v in &mut parts {
        (*v, s) = group(s)?;
    }
    Some((parts, s))
}

pub(super) fn kern(t: &str) -> Option<&str> {
    math_kern(t).map(|(_, tail)| tail)
}

pub(super) fn math_kern(t: &str) -> Option<(Option<&'static str>, &str)> {
    let t = t.trim_start();
    let n = t.trim_start_matches(|c: char| c.is_ascii_digit() || "+-.".contains(c));
    let width = t[..t.len() - n.len()].parse::<f64>().ok()?;
    let n = n.trim_start();
    if let Some(tail) = n.strip_prefix("mu") {
        // AMS spacing is measured in eighteenth parts of the current math quad.
        let space = match width {
            -3.0 => Some(r"\!"),
            0.0 => Some(""),
            3.0 => Some(r"\,"),
            4.0 => Some(r"\:"),
            5.0 => Some(r"\;"),
            _ => None,
        };
        return Some((space, tail));
    }
    ["pt", "em", "ex", "mm", "cm"]
        .iter()
        .find_map(|u| n.strip_prefix(u))
        .map(|tail| (None, tail))
}

pub(super) fn side_arguments(s: &str) -> Option<([&str; 3], &str)> {
    let ([l, r], t) = groups(s)?;
    let (op, tail) = arg(t)?;
    if !matches!(
        op,
        r"\sum" | r"\prod" | r"\bigcup" | r"\bigcap" | r"\coprod"
    ) {
        return None;
    }
    let start = t.trim_start();
    let mut rest = tail;
    for _ in 0..2 {
        if let Some(t) = rest.trim_start().strip_prefix(['_', '^']) {
            rest = arg(t)?.1;
        } else {
            break;
        }
    }
    Some(([l, r, &start[..start.len() - rest.len()]], rest))
}

fn zero_rule(rule: &str) -> bool {
    matches!(rule.trim(), "0pt" | "0" | "0.0pt" | "0em")
}

/// The TeX writer groups a square binomial before attaching a script.
/// Accept that exact group as well as the bare command. Leave nonzero
/// rules, other fences and larger groups to the general fraction path.
pub(super) fn square_binomial(s: &str) -> Option<([&str; 2], Option<&'static str>, &str)> {
    let inner = s.strip_prefix('{').map(str::trim_start);
    let args = inner.unwrap_or(s).strip_prefix(r"\genfrac")?;
    let (["[", "]", rule, style, num, den], tail) = groups(args)? else {
        return None;
    };
    if !zero_rule(rule) || num.trim().is_empty() || den.trim().is_empty() {
        return None;
    }
    let style = match style.trim() {
        "" => None,
        "0" => Some("display("),
        "1" => Some("inline("),
        "2" => Some("script("),
        "3" => Some("scriptscript("),
        _ => return None,
    };
    let rest = if inner.is_some() {
        // An explicit style adds a wrapper around the two arguments.
        // Keep the outer TeX group when it scopes a script or accent.
        if style.is_some() {
            return None;
        }
        tail.trim_start().strip_prefix('}')?
    } else {
        tail
    };
    Some(([num, den], style, rest))
}

#[test]
fn square_binomial_only_takes_unruled_square_pairs() {
    assert_eq!(
        square_binomial(r"{\genfrac{[}{]}{0pt}{}{n}{k}}_{q}"),
        Some((["n", "k"], None, "_{q}"))
    );
    for other in [
        r"\genfrac{(}{)}{0pt}{}{n}{k}",
        r"\genfrac{[}{]}{1pt}{}{n}{k}",
        r"\genfrac{[}{]}{}{}{n}{k}",
        r"\genfrac{[}{]}{0pt}{\mystyle}{n}{k}",
        r"{\genfrac{[}{]}{0pt}{}{n}{k}+1}_q",
    ] {
        assert_eq!(square_binomial(other), None, "{other}");
    }
}

impl Document {
    pub(super) fn fraction(
        &mut self,
        [l, r, rule, style, num, den]: [&str; 6],
        depth: usize,
    ) -> Result<()> {
        let stack = zero_rule(rule);
        if !style.is_empty() || !rule.is_empty() && !stack {
            self.notes
                .insert("genfrac の罫線の太さと数式サイズを確認".into());
        }
        if stack && l == "(" && r == ")" {
            self.text.push_str(r"\binom{");
            self.math_text(num, depth + 1)?;
            self.text.push_str("}{");
            self.math_text(den, depth + 1)?;
            self.text.push('}');
            return Ok(());
        }
        if !l.is_empty() {
            self.math_text(l, depth + 1)?;
        }
        if stack {
            self.atom(" stack(");
            self.math_text(num, depth + 1)?;
            self.atom("; ");
            self.math_text(den, depth + 1)?;
            self.atom(") ");
        } else {
            self.text.push_str(r"\frac{");
            self.math_text(num, depth + 1)?;
            self.text.push_str("}{");
            self.math_text(den, depth + 1)?;
            self.text.push('}');
        }
        if !r.is_empty() {
            self.math_text(r, depth + 1)?;
        }
        Ok(())
    }

    pub(super) fn sides(&mut self, [l, r, op]: [&str; 3], depth: usize) -> Result<()> {
        // Attach side scripts to independent zero-width bases so the
        // operator's own lower and upper limits remain available.
        if !l.is_empty() {
            self.atom(r#" "" "#);
            self.math_text(l, depth + 1)?;
        }
        self.math_text(op, depth + 1)?;
        if !r.is_empty() {
            self.atom(r#" "" "#);
            self.math_text(r, depth + 1)?;
        }
        self.notes.insert("sideset の左右の添字位置を確認".into());
        Ok(())
    }

    pub(super) fn bold_atom(&self, s: &str, italic: bool) -> Option<String> {
        let mut arg = s.trim();
        // Follow the active definition, including a local choice of
        // epsilon/phi. Do not reduce macros with parameters or cycles.
        for _ in 0..16 {
            if let Some((cmd, "")) = command(arg) {
                if let Some((arity, value)) = self.macros.get(cmd) {
                    if *arity != 0 {
                        return None;
                    }
                    arg = value.trim();
                    continue;
                }
            }
            return bold_glyph(arg, italic);
        }
        None
    }
}

fn bold_glyph(s: &str, italic: bool) -> Option<String> {
    if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() {
        if italic && s.as_bytes()[0].is_ascii_alphabetic() {
            return Some(format!(" bold(italic({s})) "));
        }
        return Some(format!(" bold({s}) "));
    }
    let (name, rest) = command(s)?;
    if !rest.is_empty() {
        return None;
    }
    let name = match name {
        "epsilon" => "epsilon.alt",
        "varepsilon" => "epsilon",
        "phi" => "phi.alt",
        "varphi" => "phi",
        "vartheta" => "theta.alt",
        "varkappa" => "kappa.alt",
        "varrho" => "rho.alt",
        "varpi" => "pi.alt",
        "varsigma" => "sigma.alt",
        name => name,
    };
    fuzukue_v3::math::bold_greek(name)?;
    Some(format!(" bold({name}) "))
}

// AMS-CD uses two labels separated by the direction character. Rebuild
// the rectangular grid only if all cells and connectors can be consumed.
fn label(s: &str, dir: char) -> Option<(&str, &str)> {
    let mut t = s;
    while !t.is_empty() {
        if let Some(tail) = t.strip_prefix(dir) {
            return Some((&s[..s.len() - t.len()], tail));
        }
        if t.starts_with('{') {
            t = group(t)?.1
        } else if t.starts_with('\\') {
            t = command(t)?.1
        } else {
            t = &t[t.chars().next()?.len_utf8()..]
        }
    }
    None
}

pub(super) fn cd(text: &str) -> Option<String> {
    let mut width = None;
    if text.contains(['&', '%']) || text.len() > 8192 {
        return None;
    }
    let mut rows = Vec::new();
    for (i, row) in text.trim().trim_end_matches(r"\\").split(r"\\").enumerate() {
        let vertical = i % 2 != 0;
        let mut cells = Vec::new();
        let mut rest = row;
        while let Some((object, t)) = rest.split_once('@') {
            if !vertical {
                cells.push(object.trim().to_owned());
            } else if !object.trim().is_empty() {
                return None;
            } else if !cells.is_empty() {
                cells.push(r"\text{ }".into())
            }
            let dir = t.chars().next()?;
            let arrow = match (vertical, dir) {
                (false, '>') => r"\longrightarrow",
                (false, '<') => r"\longleftarrow",
                (true, 'V') => r"\downarrow",
                (true, 'A') => r"\uparrow",
                (false, '=') | (true, '|') | (_, '.') => {
                    cells.push(
                        match dir {
                            '=' => "=",
                            '|' => r"\Vert",
                            _ => r"\text{ }",
                        }
                        .into(),
                    );
                    rest = &t[1..];
                    continue;
                }
                _ => return None,
            };
            let (a, t) = label(&t[1..], dir)?;
            let (b, t) = label(t, dir)?;
            let mut cell = arrow.to_string();
            if vertical {
                cell = format!("{a} {cell} {b}");
            } else {
                if !a.is_empty() {
                    cell = format!("\\overset{{{a}}}{{{cell}}}")
                }
                if !b.is_empty() {
                    cell = format!("\\underset{{{b}}}{{{cell}}}")
                }
            }
            cells.push(cell);
            rest = t;
        }
        if !vertical {
            cells.push(rest.trim().to_owned())
        } else if !rest.trim().is_empty() {
            return None;
        }
        if cells.is_empty() || cells.len() > 31 || *width.get_or_insert(cells.len()) != cells.len()
        {
            return None;
        }
        rows.push(cells.join("&"));
    }
    if rows.len() < 3 || rows.len() % 2 == 0 || rows.len() > 31 {
        return None;
    }
    Some(format!(
        "\\begin{{matrix}}{}\\end{{matrix}}",
        rows.join(r"\\")
    ))
}

#[test]
fn diagram_columns() {
    let m = cd(r"A @>f>> B \\ @VVV @VV{g}V \\ C @= D").unwrap();
    assert!(m.contains(r"\overset{f}{\longrightarrow}"));
    assert!(m.contains(r"\downarrow {g}"));
    assert_eq!(cd(r"A @>f>> B \\ @VVV \\ C @= D"), None);
}

/// A matrix inside a pair of brackets owns its own alignment separators.
/// Only the outer row/cell boundaries can split the two brackets.
pub(super) fn spans_alignment(mut s: &str) -> bool {
    let mut stack = Vec::new();
    while let Some(i) = s.find(['&', '\\', '{']) {
        s = &s[i..];
        if let Some(rest) = s.strip_prefix('&') {
            if stack.is_empty() {
                return true;
            }
            s = rest;
        } else if s.starts_with('{') {
            let Some((_, rest)) = group(s) else {
                return true;
            };
            s = rest;
        } else if let Some((cmd, t)) = command(s) {
            match cmd {
                "begin" | "end" => {
                    let Some((env, rest)) = group(t) else {
                        return true;
                    };
                    if cmd == "begin" {
                        stack.push(env);
                    } else if stack.pop() != Some(env) {
                        return true;
                    }
                    s = rest;
                }
                "\\" | "cr" if stack.is_empty() => return true,
                _ => s = t,
            }
        } else {
            return true;
        }
    }
    !stack.is_empty()
}

/// TeX permits a literal bracket to span a group ending, for example
/// when the bracket opens in a numerator. Yumark requires a closed group.
pub(super) fn crosses_group(s: &str) -> bool {
    let mut depth = 0;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '{' => depth += 1,
            '}' if depth == 0 => return true,
            '}' => depth -= 1,
            _ => (),
        }
    }
    depth != 0
}

#[test]
fn bracketed_matrices_own_their_rows() {
    assert!(!spans_alignment(
        r"I+\begin{pmatrix}a&b\\c&d\end{pmatrix}\right"
    ));
    assert!(!spans_alignment(r"\text{A \& B}"));
    assert!(spans_alignment(r"\begin{matrix}a&b\end{matrix}&=x"));
    assert!(spans_alignment(r"a\\b"));
    assert!(spans_alignment(r"\begin{matrix}a&b\end{array}"));
}
