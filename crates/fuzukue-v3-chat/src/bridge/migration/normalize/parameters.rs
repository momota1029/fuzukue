use super::jsclasses;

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
        "hbadness" | "vbadness" => t = number(t, false)?,
        "emergencystretch" => {
            let unit = number(t, true)?.trim_start();
            t = ["em", "ex", "pt", "mm", "cm", "bp", "in", "zw"]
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
