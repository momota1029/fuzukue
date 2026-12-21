//! Expand small, literal TikZ lists. A loop variable is a control sequence,
//! never a substring of another command. No TeX evaluator is involved.
use super::super::{command, group};

fn substitute(mut body: &str, vars: &[&str], values: &[&str]) -> Option<String> {
    let mut out = String::new();
    while !body.is_empty() {
        if let Some((key, t)) = command(body) {
            if let Some(index) = vars.iter().position(|&name| name == key) {
                out.push_str(values[index]);
            } else {
                out.push_str(&body[..body.len() - t.len()]);
            }
            body = t;
        } else {
            let c = body.chars().next()?;
            out.push(c);
            body = &body[c.len_utf8()..];
        }
        if out.len() > 16384 {
            return None;
        }
    }
    while let Some((start, rest)) = out.split_once(r"\the\numexpr") {
        let (raw, tail) = rest.split_once(r"\relax")?;
        let (a, b) = raw.split_once('+')?;
        out = format!(
            "{start}{}{tail}",
            a.trim()
                .parse::<i16>()
                .ok()?
                .checked_add(b.trim().parse::<i16>().ok()?)?
        );
    }
    Some(out)
}

// Commas and slashes in a braced label do not separate fields.
pub(super) fn fields(mut s: &str, delim: char) -> Option<Vec<&str>> {
    let mut result = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        if let Some(t) = rest.strip_prefix(delim) {
            result.push(s[..s.len() - rest.len()].trim());
            s = t;
            rest = t;
        } else if rest.starts_with('{') {
            rest = group(rest)?.1;
        } else if let Some((_, t)) = command(rest) {
            rest = t;
        } else {
            rest = &rest[rest.chars().next()?.len_utf8()..];
        }
    }
    result.push(s.trim());
    Some(result)
}

fn values(list: &str) -> Option<Vec<String>> {
    let parts = fields(list, ',')?;
    if !parts.contains(&"...") {
        return (parts.len() <= 64).then(|| parts.iter().map(|v| v.to_string()).collect());
    }
    let (a, second, b) = match parts.as_slice() {
        [a, "...", b] => (*a, None, *b),
        [a, step, "...", b] => (*a, Some(*step), *b),
        _ => return None,
    };
    let mut i = a.parse::<i16>().ok()?;
    let end = b.parse::<i16>().ok()?;
    let step = if let Some(v) = second {
        v.parse::<i16>().ok()?.checked_sub(i)?
    } else if i > end {
        -1
    } else {
        1
    };
    if step == 0 || i < end && step < 0 || i > end && step > 0 {
        return None;
    }
    let mut result = vec![];
    while if step > 0 { i <= end } else { i >= end } {
        if result.len() == 64 {
            return None;
        }
        result.push(i.to_string());
        if i == end {
            break;
        }
        i = i.checked_add(step)?;
    }
    Some(result)
}

fn expand_into(mut s: &str, depth: u8, result: &mut String, budget: &mut usize) -> Option<()> {
    if depth > 3 {
        return None;
    }
    while let Some((prefix, rest)) = s.split_once(r"\foreach") {
        result.push_str(prefix);
        let (names, t) = rest.trim_start().split_once(" in")?;
        let vars = names
            .split('/')
            .map(|v| v.trim().strip_prefix('\\'))
            .collect::<Option<Vec<_>>>()?;
        if !(1..=12).contains(&vars.len())
            || vars
                .iter()
                .any(|v| v.is_empty() || !v.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return None;
        }
        let (list, t) = group(t)?;
        let t = t.trim_start();
        let (body, t) = if t.starts_with('{') {
            group(t)?
        } else if t.starts_with('\\') {
            t.split_at(t.find(';')? + 1)
        } else {
            return None;
        };
        for value in values(list)? {
            *budget = budget.checked_sub(1)?;
            let args = fields(&value, '/')?;
            if args.len() != vars.len() {
                return None;
            }
            let args = args
                .iter()
                .map(|x| group(x).filter(|(_, t)| t.is_empty()).map_or(*x, |p| p.0))
                .collect::<Vec<_>>();
            if args.iter().any(|x| {
                x.len() > 96 || x.contains([';', '%', '#', '"']) || x.contains(r"\foreach")
            }) {
                return None;
            }
            let mut inner = substitute(body, &vars, &args)?;
            if let Some(t) = inner.trim_start().strip_prefix(r"\pgfmathsetmacro") {
                let (key, t) = group(t)?;
                let (key, end) = command(key)?;
                let (expr, t) = group(t)?;
                if !end.is_empty() || !key.bytes().all(|v| v.is_ascii_alphabetic()) {
                    return None;
                }
                let value = super::calc::assignment(expr)?.to_string();
                inner = substitute(t, &[key], &[&value])?;
            }
            expand_into(&inner, depth + 1, result, budget)?;
        }
        s = t;
    }
    result.push_str(s);
    (result.len() <= 16384).then_some(())
}
pub(super) fn expand(s: &str) -> Option<String> {
    let mut result = String::new();
    let mut budget = 180;
    expand_into(s, 0, &mut result, &mut budget)?;
    Some(result)
}

#[test]
fn nested_and_bounded() {
    let lines = expand(
        r"\foreach \x/\lab in {1/{a/b},2/{c}}\foreach \i in {4,2,...,0}\node at (\x,\i){\lab};",
    )
    .unwrap();
    assert_eq!(lines.matches("node").count(), 6);
    assert!(lines.contains("(1,2){a/b}"));
    assert!(expand(r"\foreach \i in {1,1,...,3}\draw;").is_none());
    assert!(expand(r"\foreach \i in {0,...,40}{\foreach \j in {0,...,40}{\node;}}").is_none());
}
