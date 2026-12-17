use super::*;

fn roman(mut n: usize) -> String {
    if !(1..=3999).contains(&n) {
        return n.to_string();
    }
    let mut result = String::new();
    for (value, digit) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= value {
            n -= value;
            result.push_str(digit);
        }
    }
    result
}

fn marker(template: &str, n: usize) -> (String, String) {
    let template = template
        .strip_prefix(r"\textup{")
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(template);
    for command in [r"\arabic*", r"\roman*", r"\Roman*", r"\alph*", r"\Alph*"] {
        if template.contains(command) {
            let number = match command {
                r"\roman*" => roman(n),
                r"\Roman*" => roman(n).to_uppercase(),
                r"\alph*" | r"\Alph*" if (1..=26).contains(&n) => {
                    let a = if command == r"\alph*" { b'a' } else { b'A' };
                    char::from(a + n as u8 - 1).to_string()
                }
                _ => n.to_string(),
            };
            return (template.replace(command, &number), number);
        }
    }
    (template.into(), template.into())
}

impl Builder {
    pub(super) fn list(
        &mut self,
        doc: &Snapshot,
        span: SourceRange,
        body: SourceRange,
        name: &str,
        depth: usize,
    ) -> Option<()> {
        let source = doc.source();
        let mut args = Args::after(doc, body.start - 1);
        let options = args.group(true).and_then(|s| s.slice(source)).unwrap_or("");
        let base = args.end();
        let inner = Snapshot::parse(source.get(base..body.end)?.to_owned());
        let mut items = Vec::new();
        // Only top-level commands are markers. A nested list, verbatim text,
        // math and a macro definition each remain a single syntax node here.
        for node in inner.nodes() {
            if node.kind == NodeKind::Opaque(OpaqueReason::UnknownCommand) {
                let mut item = Args::after(&inner, node.span.start);
                if &inner.source()[node.span.start..item.end()] == r"\item" {
                    let custom = item.group(true).and_then(|s| s.slice(inner.source()));
                    items.push((base + node.span.start, base + item.end(), custom));
                }
            }
        }
        let first = items.first()?.0;
        if source[base..first]
            .lines()
            .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('%'))
        {
            return None;
        }
        let ordered = name == "enumerate";
        let mut template = if ordered {
            [r"\arabic*.", r"(\alph*)", r"\roman*.", r"\Alph*."][self.enumerations % 4]
        } else {
            ["•", "–", "∗", "·"][self.bullets % 4]
        };
        let mut n = 1usize;
        for option in options.split(',') {
            if let Some((key, value)) = option.split_once('=') {
                match key.trim() {
                    "label" => template = value.trim(),
                    "start" => n = value.trim().parse().ok()?,
                    _ => {}
                }
            }
        }
        self.generated(
            SourceRange::new(span.start, first),
            String::new(),
            TextStyle::Prose,
            Block::ListStart,
        );
        let counter = if ordered {
            &mut self.enumerations
        } else {
            &mut self.bullets
        };
        *counter += 1;
        let mut previous = first;
        for (i, &(_, start, custom)) in items.iter().enumerate() {
            let end = items.get(i + 1).map_or(body.end, |item| item.0);
            let content = trimmed(source, start, end);
            let (label, target) = if let Some(label) = custom {
                (label.to_owned(), None)
            } else {
                let (label, number) = marker(template, n);
                n = n.saturating_add(1);
                (
                    label,
                    ordered.then(|| Target {
                        name: "Item".into(),
                        number,
                    }),
                )
            };
            self.generated(
                SourceRange::new(previous, content.start),
                format!("{label}  "),
                TextStyle::Prose,
                Block::Item,
            );
            self.environment_body(source, content, target, depth);
            previous = content.end;
        }
        if ordered {
            self.enumerations -= 1;
        } else {
            self.bullets -= 1;
        }
        self.generated(
            SourceRange::new(previous, span.end),
            String::new(),
            TextStyle::Prose,
            Block::ListEnd,
        );
        Some(())
    }
}
