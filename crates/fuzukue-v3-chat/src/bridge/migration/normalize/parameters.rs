use super::jsclasses;

/// A value between zero and the prohibition threshold still matters
/// when competing breaks have similar costs. Keep the last global value.
pub(super) fn broken_penalty(s: &str) -> Option<String> {
    let (_, tail) = jsclasses::preamble_commands(s)
        .filter(|(name, _)| *name == "brokenpenalty")
        .last()?;
    let after = layout_assignment("brokenpenalty", tail)?;
    let value = tail[..tail.len() - after.len()]
        .trim()
        .trim_start_matches('=')
        .trim()
        .parse::<i32>()
        .ok()?;
    match value {
        0 => Some("hyphen_pages=true".to_owned()),
        -9999..=9999 => Some(format!("broken_penalty={value}")),
        _ => None,
    }
}

// Table declarations may occur between \begin{center} and \begin{tabular}.
// Consume only validated assignments, with the same migration notes as in
// ordinary paragraphs. The caller commits the notes when its probe succeeds.
pub(super) fn line_setting<'a>(cmd: &str, t: &'a str) -> Option<(&'a str, &'static str)> {
    let (key, rest) = match cmd {
        "sloppy" | "fussy" => {
            return Some((
                jsclasses::after_control_word(t),
                "行分割の許容幅は Yumark で再計算",
            ))
        }
        "setlength" => {
            let (key, t) = super::arg(t)?;
            let key = key.trim().strip_prefix('\\')?;
            let (value, rest) = super::group(t)?;
            if !layout_assignment(key, value)?.is_empty() {
                return None;
            }
            (key, rest)
        }
        _ => (cmd, layout_assignment(cmd, t)?),
    };
    let note = match key {
        "emergencystretch" => "非常時の単語間隔は Yumark の改行時に再計算",
        "Urlmuskip" => "URL の改行許容幅は Yumark で再計算",
        "hbadness" | "vbadness" => "組版警告の閾値は PDF 出力に影響しないため省略",
        _ => return None,
    };
    Some((rest, note))
}

// Recognize only complete constant assignments. A font-dependent expression,
// control sequence or malformed glue stays in the source for review.
pub(super) fn layout_assignment<'a>(cmd: &str, tail: &'a str) -> Option<&'a str> {
    fn number(s: &str, decimal: bool) -> Option<&str> {
        let s = s.strip_prefix(['+', '-']).unwrap_or(s);
        let t = s.trim_start_matches(|c: char| c.is_ascii_digit());
        let (fraction, tail) = if let Some(digits) = t.strip_prefix(['.', ',']).filter(|_| decimal)
        {
            let rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
            (digits.len() - rest.len(), rest)
        } else {
            (0, t)
        };
        let digits = s.len() - t.len() + fraction;
        (1..=10).contains(&digits).then_some(tail)
    }
    let t = tail.trim_start();
    let mut t = t.strip_prefix('=').unwrap_or(t).trim_start();
    match cmd {
        "hbadness" | "vbadness" | "brokenpenalty" => t = number(t, false)?,
        "emergencystretch" | "parindent" | "normalparindent" => {
            let unit = number(t, true)?.trim_start();
            t = ["em", "ex", "pt", "pc", "mm", "cm", "bp", "in", "zw"]
                .iter()
                .find_map(|u| unit.strip_prefix(u))?;
        }
        "Urlmuskip" => {
            t = number(t, true)?.trim_start().strip_prefix("mu")?;
            for token in ["plus", "minus"] {
                if let Some(rest) = t.trim_start().strip_prefix(token) {
                    let unit = number(rest.trim_start(), true)?.trim_start();
                    t = ["mu", "filll", "fill", "fil"]
                        .into_iter()
                        .find_map(|u| unit.strip_prefix(u))?;
                }
            }
        }
        _ => return None,
    }
    // An incomplete identifier is not a unit. A following TeX
    // control word (e.g. \relax) still belongs to the outer scanner.
    if !t.is_empty() && !t.starts_with(char::is_whitespace) && !t.starts_with(['%', '\\', '}']) {
        return None;
    }
    Some(jsclasses::after_control_word(t))
}

#[test]
fn layout_assignments_require_complete_numbers_and_glue() {
    for (cmd, input, expected) in [
        ("Urlmuskip", "=0mu plus 1mu\nNext", "Next"),
        ("Urlmuskip", " -.5mu plus 2mu minus 1.5mu\\next", r"\next"),
        ("Urlmuskip", "= 1mu plus .5fil }", "}"),
        ("emergencystretch", "=1.5em\nNext", "Next"),
        ("hbadness", " = 10000\nNext", "Next"),
        ("vbadness", "-10% x", "% x"),
    ] {
        assert_eq!(layout_assignment(cmd, input), Some(expected));
    }
    for (cmd, input) in [
        ("Urlmuskip", "=mu"),
        ("Urlmuskip", "=1mu plus 2pt"),
        ("Urlmuskip", "=2mul"),
        ("Urlmuskip", r"=\dimexpr ..."),
        ("hbadness", r"=2.4"),
        ("hbadness", r"=9x"),
        ("hbadness", r"=  text"),
        ("emergencystretch", "=1.5emu"),
        ("badness", "3"),
    ] {
        assert_eq!(layout_assignment(cmd, input), None);
    }
}
