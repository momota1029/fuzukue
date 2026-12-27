//! Literal amsthm declarations for the Japanese article and book layouts.
//! A style is shared across environments, independently of their counter.
use super::super::{group, BTreeMap};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Design {
    name: String,
    above: f64,
    below: f64,
    italic: bool,
    mark: String,
    gap: f64,
}

fn em(value: &str) -> Option<f64> {
    let s = value.trim();
    if matches!(s, "0" | "0pt" | "0mm") {
        return Some(0.);
    }
    let n = s.strip_suffix("em")?.trim();
    if !n.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return None;
    }
    let n = n.parse::<f64>().ok()?;
    ((0.0..=12.0).contains(&n) && ((n * 1000.) - (n * 1000.).round()).abs() < 1e-8).then_some(n)
}

pub(in super::super) fn fields(mut tail: &str) -> Option<([&str; 9], &str)> {
    let mut fields = [""; 9];
    for item in &mut fields {
        let (text, rest) = group(tail.trim_start())?;
        *item = text.trim();
        tail = rest;
    }
    Some((fields, tail))
}

impl Design {
    pub(super) fn read(
        [name, above, below, body, indent, head, mark, gap, spec]: [&str; 9],
    ) -> Option<Self> {
        if name.is_empty()
            || name.len() > 48
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || matches!(name, "definition" | "remark" | "plain")
            || !matches!(indent, "" | "0" | "0pt" | "0em")
            || head != r"\bfseries"
            || !matches!(mark, "" | "." | "．" | "。" | ":" | "：")
            || !spec.is_empty()
        {
            return None;
        }
        Some(Self {
            name: name.to_owned(),
            above: em(above)?,
            below: em(below)?,
            italic: match body {
                "" | r"\normalfont" | r"\upshape" => false,
                r"\itshape" => true,
                _ => return None,
            },
            mark: mark.to_owned(),
            gap: em(gap)?,
        })
    }

    pub(super) fn constructor(
        &self,
        previous: &mut BTreeMap<String, String>,
        old: &str,
        helper: &mut String,
    ) -> String {
        if let Some(local) = previous.get(&self.name) {
            return local.clone();
        }
        let stem = format!("{}_style", self.name.replace('-', "_"));
        let mut local = stem.clone();
        for i in 2.. {
            let decl = format!("my {local} ");
            if !helper.contains(&decl) && !old.contains(&decl) {
                break;
            }
            local = format!("{stem}_{i}");
        }
        let mut args = vec![
            format!("above={:?}", self.above),
            format!("below={:?}", self.below),
        ];
        if self.gap != 0.5 {
            args.push(format!("gap={:?}", self.gap));
        }
        if self.mark != "．" {
            args.push(format!("mark=\"{}\"", self.mark));
        }
        if self.italic {
            args.push("italic=true".into());
        }
        helper.push_str(&format!(
            "my {local} = theorem_style({}, \"{}\")\n",
            args.join(", "),
            self.name
        ));
        previous.insert(self.name.clone(), local.clone());
        local
    }
}

#[test]
fn a_style_cannot_run_a_macro_in_an_argument_or_supply_arbitrary_source() {
    let ok = r"{jp}{.6em}{0.8em}{\normalfont}{}{\bfseries}{．}{.5em}{}";
    let parse = |s: &str| Design::read(fields(s).unwrap().0);
    assert!(parse(ok).is_some());
    for (token, replacement) in [
        ("jp", "b\"ad"),
        ("jp", r"foo\bar"),
        (".6em", "13em"),
        ("0.8em", r"\bigskipamount"),
        (".5em", "nanem"),
        ("．", r"\macro"),
        (r"\bfseries", r"\emph"),
    ] {
        assert!(parse(&ok.replace(token, replacement)).is_none());
    }
}
