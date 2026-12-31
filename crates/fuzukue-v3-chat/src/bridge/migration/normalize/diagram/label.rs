//! Inverse of the literal text escapes in Yuami's LaTeX drawing labels.
//! A node is plain text. Reject anything requiring TeX expansion.
use super::super::ensured_text_symbol;

pub(super) fn decode(mut s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    while let Some(c) = s.chars().next() {
        s = &s[c.len_utf8()..];
        out.push(match c {
            '\\' => {
                let (value, rest) = escape(s)?;
                s = rest;
                value
            }
            '~' => '\u{a0}',
            // TeX's double quotes and dashes also have literal ASCII
            // spellings. Use the typographic forms that encode identically.
            '-' if s.starts_with("--") => {
                s = &s[2..];
                '—'
            }
            '-' if s.starts_with('-') => {
                s = &s[1..];
                '–'
            }
            '`' if s.starts_with('`') => {
                s = &s[1..];
                '“'
            }
            '\'' if s.starts_with('\'') => {
                s = &s[1..];
                '”'
            }
            '{' | '}' | '$' | '%' | '#' | '&' | '_' | '^' | '\u{2028}' | '\u{2029}' => return None,
            _ if c.is_control() => return None,
            _ => c,
        });
    }
    Some(out)
}

fn escape(s: &str) -> Option<(char, &str)> {
    match s.chars().next()? {
        c @ ('{' | '}' | '$' | '%' | '#' | '&' | '_') => return Some((c, &s[1..])),
        ',' => return Some(('\u{2009}', &s[1..])),
        _ => {}
    }
    if let Some(inner) = s.strip_prefix("ensuremath{") {
        let (atom, rest) = inner.split_once('}')?;
        if atom.trim() != atom {
            return None;
        }
        return Some((ensured_text_symbol(atom)?, rest));
    }
    if let Some(inner) = s.strip_prefix("textsubscript{") {
        let mut chars = inner.chars();
        let digit = chars.next()?.to_digit(10)?;
        return Some((
            char::from_u32(0x2080 + digit)?,
            chars.as_str().strip_prefix('}')?,
        ));
    }
    for (name, value) in [
        ("textbackslash{}", '\\'),
        ("textasciicircum{}", '^'),
        ("textasciitilde{}", '~'),
        ("textquoteleft{}", '‘'),
        ("textquoteright{}", '’'),
        ("textemdash{}", '―'),
        ("textsuperscript{2}", '²'),
        ("textsuperscript{3}", '³'),
        (r"makebox[1em]{\rule[-.2em]{.04em}{1em}}", '│'),
    ] {
        if let Some(rest) = s.strip_prefix(name) {
            return Some((value, rest));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn nodes_preserve_plain_text_and_individual_math_symbols() {
        assert_eq!(
            decode(r"\ensuremath{\alpha}\ensuremath{\Delta}\ensuremath{\pi}\ensuremath{\varepsilon}\ensuremath{\phi}").as_deref(),
            Some("αΔπεϕ")
        );
        assert_eq!(
            decode(r" X=\{a,b,c\}， \ensuremath{\mu}=1/3(\ensuremath{\delta}").as_deref(),
            Some(" X={a,b,c}， μ=1/3(δ")
        );
        assert_eq!(
            decode(r"\ensuremath{\surd} n |\ensuremath{\theta}-\ensuremath{\eta}|").as_deref(),
            Some("√ n |θ-η|")
        );
        assert_eq!(
            decode(r"\$\%\#\&\_\textbackslash{}\textasciicircum{}\textasciitilde{}").as_deref(),
            Some("$%#&_\\^~")
        );
        assert_eq!(
            decode(r"``A--B''---C~D\,x\textsubscript{0}\textsuperscript{2}").as_deref(),
            Some("“A–B”—C\u{a0}D\u{2009}x₀²")
        );
    }

    #[test]
    fn nodes_do_not_interpret_arbitrary_tex() {
        for source in [
            r"\input{bad}",
            r"\ensuremath{\mu+x}",
            r"\ensuremath{\mu",
            r"\ensuremath{ \mu }",
            r"\textbackslash{xyz}",
            r"\textsubscript{12}",
            r"\textsuperscript{4}",
            r"x_1",
            r"$x$",
            r"\{a}",
            "foo\nbar",
            "foo\0bar",
            "abc\\",
        ] {
            assert_eq!(decode(source), None, "{source:?}");
        }
    }
}
