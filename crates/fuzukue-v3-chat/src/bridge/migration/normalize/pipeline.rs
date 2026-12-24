//! A sequence of equal-width minipages and connectors has editable
//! structure. Only use the shorthand when the actual arguments agree.
use super::*;

fn stages(body: &str, arguments: usize) -> bool {
    let width = match arguments {
        4 => "0.43",
        6 => "0.27",
        8 => "0.195",
        _ => return false,
    };
    let mut expected = r"\noindent".to_string();
    for i in 0..arguments / 2 {
        if i > 0 {
            expected.push_str(r"\hfill\flowarrow\hfill");
        }
        expected.push_str(&format!(
            r"\flowbox[{width}\linewidth]{{#{}}}{{#{}}}",
            2 * i + 1,
            2 * i + 2
        ));
    }
    expected.push_str(r"\par");
    body.split_whitespace().collect::<String>() == expected
}

impl Document {
    pub(super) fn render_source(&mut self, text: &str, depth: usize) -> Result<()> {
        let outer = std::mem::replace(&mut self.in_source, true);
        let result = self.render(text, depth);
        self.in_source = outer;
        result
    }

    // A missing style can hide an otherwise complete locator. Accept just
    // one self-contained section or figure caption in the source block.
    // Leave references, ids, optional arguments and arbitrary text alone.
    pub(super) fn source_locator<'a>(
        &self,
        cmd: &str,
        tail: &'a str,
    ) -> Option<(&'a str, &'a str)> {
        if !self.in_source {
            return None;
        }
        let lower = cmd.to_ascii_lowercase();
        if lower.len() < 2
            || !lower.bytes().all(|b| b.is_ascii_alphabetic())
            || ["ref", "cite", "label", "link", "url", "input", "include"]
                .iter()
                .any(|s| lower.contains(s))
        {
            return None;
        }
        let (label, rest) = group(tail)?;
        if label.len() > 256 || rest.trim_start().starts_with(['{', '[']) {
            return None;
        }
        let text = label.trim();
        if let Some(digits) = [r"$\S$", r"\S", "§"]
            .iter()
            .find_map(|p| text.strip_prefix(p))
        {
            if digits
                .trim_start()
                .split('.')
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                return Some((label, rest));
            }
        }
        if lower.contains("fig")
            && !text.contains(['\\', '$', '{', '}', '#', '%', '\n'])
            && ["Fig.", "Figure ", "図"].iter().any(|p| {
                text.strip_prefix(p)
                    .and_then(|s| s.trim_start_matches(['~', ' ']).chars().next())
                    .is_some_and(|c| c.is_ascii_digit())
            })
        {
            return Some((label, rest));
        }
        None
    }

    fn flow_block(&mut self, name: &str, text: &str, depth: usize) -> Result<()> {
        if !text.trim().is_empty() {
            self.paragraph();
            self.emit(format!(r"\{name}{{"));
            self.paragraph();
            if name == "srctag" {
                self.render_source(text, depth + 1)?;
            } else {
                self.render(text, depth + 1)?;
            }
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        Ok(())
    }

    pub(super) fn flow_command(
        &mut self,
        cmd: &str,
        body: &str,
        args: &[&str],
        depth: usize,
    ) -> Result<bool> {
        if body.contains(r"\flowbox") && stages(body, args.len()) {
            self.paragraph();
            self.emit(r"\pipeline{");
            self.paragraph();
            for pair in args.chunks_exact(2) {
                self.emit(r"\stage[");
                self.render_title(pair[0], depth + 1)?;
                self.emit("]{");
                self.paragraph();
                self.render(pair[1], depth + 1)?;
                self.paragraph();
                self.emit("}");
                self.paragraph();
            }
            self.emit("}");
            self.paragraph();
            return Ok(true);
        }
        let (main, next) = match (cmd, args) {
            ("srctag", [source]) if body.contains(r"\flowsize{source}") => {
                self.flow_block("srctag", source, depth)?;
                return Ok(true);
            }
            ("closing", [next, main]) if body.contains(r"\flowsize{closing}") => (*main, *next),
            ("nextq", [main, next]) if body.trim() == r"\closing[#2]{#1}" => (*main, *next),
            _ => return Ok(false),
        };
        self.flow_block("closing", main, depth)?;
        if !next.trim().is_empty() {
            self.emit(r"\question[");
            self.render_title(next, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        Ok(true)
    }
}

#[test]
fn unrecognised_wrappers_are_not_general_macros() {
    let mut doc = Document::default();
    assert_eq!(doc.source_locator("where", r"{§2}"), None);
    doc.in_source = true;
    assert_eq!(
        doc.source_locator("where", r"{$\S$3.2}."),
        Some((r"$\S$3.2", "."))
    );
    assert_eq!(
        doc.source_locator("figtag", "{Fig.1(iii)}"),
        Some(("Fig.1(iii)", ""))
    );
    for (name, tail) in [
        ("where", "[url]{§2}"),
        ("where", "{§2}{more}"),
        ("where", "{§2.}"),
        ("where", "{§2 unrelated}"),
        ("where", "{Fig.3}"),
        ("figtag", r"{Fig.1 \unknown}"),
        ("cite", "{§2}"),
        ("ref", "{§2}"),
    ] {
        assert_eq!(doc.source_locator(name, tail), None, "{name}{tail}");
    }
}

#[test]
fn box_pair_requires_the_original_argument_order() {
    let spec = r"\noindent\flowbox[0.43\linewidth]{#1}{#2}\hfill\flowarrow\hfill\flowbox[0.43\linewidth]{#3}{#4}\par";
    assert!(stages(spec, 4));
    assert!(!stages(spec, 6));
    assert!(!stages(&spec.replace("#2", "#1"), 4));
}
