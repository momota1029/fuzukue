use super::super::registers::{register, Register, REGISTERS};
use super::jsclasses;

fn integer(reg: Register, tail: &str) -> Option<i32> {
    let after = layout_assignment(reg.name, tail)?;
    reg.value(
        tail[..tail.len() - after.len()]
            .trim()
            .trim_start_matches('=')
            .trim(),
    )
}

/// Keep only the last global assignment for each register, even if a
/// later expression prevents us from determining the final value.
pub(super) fn break_settings(s: &str, ams: bool, fields: &mut Vec<String>) {
    let mut values = [None; REGISTERS.len()];
    for (name, tail) in jsclasses::preamble_commands(s) {
        let key = match name {
            "sloppy" | "fussy" => "tolerance",
            _ => name,
        };
        if let Some(i) = REGISTERS.iter().position(|r| r.name == key) {
            values[i] = match name {
                "sloppy" => Some(9999),
                "fussy" => Some(200),
                _ => integer(REGISTERS[i], tail),
            };
        }
    }
    for (reg, value) in REGISTERS.iter().zip(values) {
        let key = reg.argument;
        match value {
            Some(0) if key == "broken_penalty" => fields.push("hyphen_pages=true".into()),
            Some(n) if n != reg.initial(ams) => fields.push(format!("{key}={n}")),
            _ => {}
        }
    }
}

impl super::Document {
    // TeX uses the stretch in force when it ends a paragraph. A brace
    // before \par restores the outer value. Only wrap complete paragraphs,
    // and leave an assignment in the middle of prose to the normal scanner.
    pub(super) fn local_stretch<'a>(
        &self,
        inside: &'a str,
        before: &str,
    ) -> Option<(String, &'a str)> {
        let s = inside.trim_start();
        let (cmd @ ("emergencystretch" | "setlength"), args) = super::command(s)? else {
            return None;
        };
        if self.layout.ams.is_none()
            || self.macros.contains_key(cmd)
            || !super::after_paragraph(inside)
            || (!before.trim().is_empty()
                && !super::after_paragraph(before)
                && !before.trim_end().ends_with(r"\]")
                && !self.before_text())
        {
            return None;
        }
        let (tail, _) = line_setting(cmd, args)?;
        let declaration = &s[..s.len() - tail.len()];
        let units = self.layout.dimensions()?.ams_text();
        let value = units.emergency_stretch(declaration)?;
        let text = tail.trim();
        let body = text.strip_suffix(r"\par").unwrap_or(text).trim_end();
        if body.is_empty() || body.ends_with('\\') {
            return None;
        }
        Some((jsclasses::decimal(value), body))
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
        "hbadness" | "vbadness" => t = number(t, false)?,
        _ if register(cmd).is_some() => t = number(t, false)?,
        name if matches!(name, "emergencystretch" | "parindent" | "normalparindent")
            || super::super::registers::float_length(name).is_some() =>
        {
            let unit = number(t, true)?.trim_start();
            t = ["em", "ex", "pt", "pc", "mm", "cm", "bp", "in", "zw"]
                .iter()
                .find_map(|u| unit.strip_prefix(u))?;
            if super::super::registers::float_length(name).is_some()
                && ["plus", "minus"]
                    .iter()
                    .any(|unit| t.trim_start().starts_with(unit))
            {
                return None;
            }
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
