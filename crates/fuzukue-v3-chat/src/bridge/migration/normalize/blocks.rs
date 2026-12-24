//! Column sets and simple algorithmic lists keep their own boundaries.
//! Recognise a whole environment before consuming any part of its body.
use super::*;

struct Procedure<'a> {
    title: String,
    label: Option<String>,
    numbered: bool,
    lines: Vec<(&'static str, &'a str)>,
}

fn steps(mut body: &str) -> Option<Vec<(&'static str, &str)>> {
    let mut lines = vec![];
    let mut pending = None;
    let mut start = body;
    while !body.is_empty() {
        if let Some(tail) = opaque(body) {
            body = tail;
        } else if body.starts_with('{') {
            body = group(body)?.1;
        } else if let Some((cmd, t)) = command(body) {
            let name = match cmd {
                "State" | "STATE" => "state",
                "Statex" => "unnumbered_state",
                "Require" | "REQUIRE" => "requirement",
                "Ensure" | "ENSURE" => "guarantee",
                "Return" | "RETURN" => "return_value",
                "If" | "IF" | "While" | "WHILE" | "For" | "FOR" | "ForAll" | "Function"
                | "Procedure" | "begin" | "end" | "Repeat" | "Loop" => return None,
                _ => {
                    body = t;
                    continue;
                }
            };
            let item = start[..start.len() - body.len()].trim();
            if let Some(kind) = pending {
                if !item.is_empty() {
                    lines.push((kind, item));
                }
            } else if !item.is_empty() {
                return None;
            }
            pending = Some(name);
            start = t;
            body = t;
        } else {
            body = &body[body.chars().next()?.len_utf8()..];
        }
    }
    let kind = pending?;
    if !start.trim().is_empty() {
        lines.push((kind, start.trim()));
    }
    (!lines.is_empty()).then_some(lines)
}

fn procedure(text: &str) -> Option<Procedure<'_>> {
    let text = text.trim_start();
    let (title, after) = group(skip_option(text.strip_prefix(r"\caption")?))?;
    let (title, label, after) = match floats::split(title, after) {
        Some((key, t, rest)) => (t, Some(key.trim().to_owned()), rest),
        None => (title.to_owned(), None, after),
    };
    let ("algorithmic", t) = group(after.trim_start().strip_prefix(r"\begin")?)? else {
        return None;
    };
    let (mark, t) = option(t).unwrap_or(("0", t));
    let numbered = match mark.trim() {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let (body, after) = environments::parts(t, "algorithmic")?;
    if !after.trim().is_empty() {
        return None;
    }
    Some(Procedure {
        title,
        label,
        numbered,
        lines: steps(body)?,
    })
}

impl Document {
    pub(super) fn structured_block<'s>(
        &mut self,
        kind: &str,
        tail: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        if self.slides {
            return Ok(None);
        }
        if kind == "multicols" {
            let Some((count, t)) = group(tail) else {
                return Ok(None);
            };
            let Ok(n @ 2..=10) = count.trim().parse::<u8>() else {
                return Ok(None);
            };
            let (heading, t) = option(t).unwrap_or(("", t));
            let Some((body, after)) = environments::parts(skip_option(t), kind) else {
                return Ok(None);
            };
            if body.contains(r"\begin{multicols}") || body.contains(r"\begin{tabular") {
                return Ok(None);
            }
            self.paragraph();
            if !heading.trim().is_empty() {
                self.render(heading, depth + 1)?;
                self.paragraph();
            }
            self.emit(format!(r"\multicols({n}){{"));
            self.paragraph();
            self.scopes.push(BTreeMap::new());
            let old = self.body_face;
            self.balance_depth += 1;
            self.render(body.trim(), depth + 1)?;
            self.balance_depth -= 1;
            if self.body_face != old {
                self.set_body_face(old);
            }
            self.restore_bindings();
            self.paragraph();
            self.emit("}");
            self.paragraph();
            return Ok(Some(after));
        }
        if kind != "algorithm" {
            return Ok(None);
        }
        let Some((body, after)) = environments::parts(skip_option(tail), kind) else {
            return Ok(None);
        };
        let text = strip_comments(body);
        let Some(p) = procedure(&text) else {
            return Ok(None);
        };
        let mut opts = vec![];
        if let Some(k) = p.label {
            let Some(key) = self.register_target(&k, true) else {
                return Ok(None);
            };
            opts.push(format!(r#"label = "{key}""#));
        }
        if p.numbered {
            opts.push("numbered=true".into());
        }
        let args = if opts.is_empty() {
            String::new()
        } else {
            format!("({})", opts.join(", "))
        };
        self.paragraph();
        self.emit(format!(r"\algorithm{args}["));
        self.render_title(&p.title, depth + 1)?;
        self.emit("]{");
        self.paragraph();
        for (name, body) in p.lines {
            self.emit(format!(r"\{name}["));
            self.render_title(body, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        self.emit("}");
        self.paragraph();
        Ok(Some(after))
    }
}

#[test]
fn steps_preserve_arguments_and_only_split_at_the_top_level() {
    let p = procedure(
        r"\caption{Run\label{a}}\begin{algorithmic}[1]
\Require Inputs \State $x \gets 0$ \State \Return \text{done} \end{algorithmic}",
    )
    .unwrap();
    assert_eq!(p.title, "Run");
    assert_eq!(p.label.as_deref(), Some("a"));
    assert!(p.numbered);
    assert_eq!(
        p.lines,
        [
            ("requirement", "Inputs"),
            ("state", r"$x \gets 0$"),
            ("return_value", r"\text{done}")
        ]
    );
    assert!(steps(r"\If{a}\State x \EndIf").is_none());
}
