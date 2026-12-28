//! Direct, document-wide amsart settings. Read literal register assignments
//! in source order, leaving dynamic TeX and local groups to the author.
use super::super::{
    group,
    jsclasses::{decimal, preamble_commands, Dimensions},
    parameters::layout_assignment,
};

fn assignment<'a>(name: &str, tail: &'a str) -> Option<&'a str> {
    let remainder = layout_assignment(name, tail)?;
    Some(
        tail[..tail.len() - remainder.len()]
            .trim()
            .trim_start_matches('=')
            .trim(),
    )
}

pub(super) fn settings(s: &str, size: f64, units: &Dimensions, fields: &mut Vec<String>) {
    let mut ragged = false;
    let mut permit = false;
    let mut spread = None;
    let mut normal = Some(12.);
    let mut indent = normal;
    let factor = |t: &str| group(t).and_then(|(value, _)| value.trim().parse::<f64>().ok());
    for (cmd, tail) in preamble_commands(s) {
        match cmd {
            "raggedbottom" => ragged = true,
            "flushbottom" => ragged = false,
            "brokenpenalty" => {
                permit = assignment(cmd, tail)
                    .and_then(|v| v.parse::<i32>().ok())
                    .is_some_and(|p| p < 10000);
            }
            "linespread" => spread = factor(tail),
            "renewcommand" => {
                if let Some((_, value)) =
                    group(tail).filter(|(name, _)| name.trim() == r"\baselinestretch")
                {
                    spread = factor(value);
                }
            }
            "normalparindent" | "parindent" | "setlength" | "addtolength" => {
                let (name, raw) = if matches!(cmd, "setlength" | "addtolength") {
                    let Some((key, rest)) = group(tail) else {
                        continue;
                    };
                    (
                        key.trim().trim_start_matches('\\'),
                        group(rest).map(|(v, _)| v.trim()),
                    )
                } else {
                    (cmd, assignment(cmd, tail))
                };
                let value = match raw {
                    Some(r"\normalparindent") => normal,
                    Some(r"\parindent") => indent,
                    Some(length) => units.tex_points(length),
                    None => None,
                };
                let slot = match name {
                    "normalparindent" => &mut normal,
                    "parindent" => &mut indent,
                    _ => continue,
                };
                *slot = if cmd == "addtolength" {
                    slot.zip(value).map(|(a, b)| a + b)
                } else {
                    value
                };
            }
            _ => {}
        }
    }
    let pitch = size + 2.;
    if let Some(leading) = spread
        .map(|f| f * pitch)
        .filter(|v| (pitch..=96.).contains(v) && decimal(*v) != decimal(pitch))
    {
        fields.push(format!("leading={}", decimal(leading)));
    }
    if let Some(n) = indent.filter(|v| (0.0..=120.).contains(v) && v.round() != 12.) {
        fields.push(format!("indent={}", n.round() as u32));
    }
    if permit {
        fields.push("hyphen_pages=true".to_owned());
    }
    if ragged {
        fields.push("ragged_bottom=true".to_owned());
    }
    if let Some(extra) = units.emergency_stretch(s).filter(|&v| v > 0.) {
        fields.push(format!("emergency_stretch={}", decimal(extra)));
    }
}

#[cfg(test)]
mod tests {
    fn writer(s: &str) -> String {
        super::super::ams_writer(&format!(r"\documentclass{{amsart}}{s}"))
            .unwrap()
            .0
    }

    #[test]
    fn keeps_top_level_overrides_and_omits_defaults() {
        let default = "amsart(manuscript::get())";
        assert_eq!(writer(""), default);
        assert_eq!(
            writer(
                r"
            \raggedbottom\flushbottom\linespread{1}
            \setlength{\parindent}{1pc} \brokenpenalty=10000
            \setlength{\emergencystretch}{0em}
            \newcommand{\local}{\raggedbottom\brokenpenalty=0}
            {\parindent=2pt\linespread{2}\emergencystretch=3em}
            \begingroup\raggedbottom\brokenpenalty=0\endgroup
            \bgroup\parindent=4pt\egroup
            \iftrue\linespread{1}\else\linespread{3}\fi
            \iffalse\iftrue\emergencystretch=2em\fi\fi
            \newcommand\raggedbottom{}
            \newif\ifdraft\ifdraft\raggedbottom\fi
            \verb|\raggedbottom|
            % \raggedbottom
        "
            ),
            default
        );
        assert_eq!(
            writer(r"\iffalse\flushbottom\else\iftrue\raggedbottom\fi\fi"),
            "amsart(ragged_bottom=true, manuscript::get())"
        );
        assert_eq!(writer(r"\linespread{1.25}\raggedbottom
            \normalparindent=0pt\setlength{\parindent}{\normalparindent}
            \brokenpenalty=0\emergencystretch=15pt"),
            "amsart(leading=15, indent=0, hyphen_pages=true, ragged_bottom=true, emergency_stretch=1.5, manuscript::get())");
        assert_eq!(writer(r"\parindent= 5 pt \addtolength{\parindent}{.5em}
            \renewcommand{\baselinestretch}{1.2} \brokenpenalty 250
            \setlength{\emergencystretch}{1em}\addtolength{\emergencystretch}{.5em}"),
            "amsart(leading=14.4, indent=10, hyphen_pages=true, emergency_stretch=1.5, manuscript::get())");
    }

    #[test]
    fn eleven_point_text_units_do_not_change_the_drawing_grid() {
        let (writer, grid) =
            super::super::ams_writer(r"\documentclass[11pt]{amsart}\emergencystretch=10.95pt")
                .unwrap();
        assert_eq!(
            writer,
            "amsart(size=11, emergency_stretch=1, manuscript::get())"
        );
        assert!((grid.em() - 11. * 72. / 72.27).abs() < 1e-9);
    }

    #[test]
    fn malformed_settings_do_not_escape_into_the_document_call() {
        for text in [
            r"\linespread{NaN}\parindent=-1pt",
            r"\brokenpenalty=0abc",
            r"\parindent=1stuff",
            r"\linespread{999}\emergencystretch=-.1em",
            r"\parindent=5pt\setlength{\parindent}{\foo}\setlength{\emergencystretch}{\foo}",
        ] {
            assert_eq!(writer(text), "amsart(manuscript::get())", "{text}");
        }
    }
}
