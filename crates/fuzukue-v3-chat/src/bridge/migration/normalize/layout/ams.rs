//! Direct, document-wide amsart settings. Read literal register assignments
//! in source order, leaving dynamic TeX and local groups to the author.
use super::super::super::engine::program;
use super::super::super::registers::{float_length, FLOAT_LENGTHS};
use super::super::{
    group,
    jsclasses::{decimal, key_values, preamble_commands, Dimensions},
    option,
    parameters::layout_assignment,
};

// Only explicit, document-wide microtype settings are imported. Keep
// \PassOptionsToPackage pending until the package is actually loaded.
// TeX's default setup in PDF mode enables both features.
pub(in super::super) fn optical(
    s: &str,
    preamble: &str,
    options: &str,
    japanese: Option<&str>,
) -> Option<&'static str> {
    if !s.contains("microtype") {
        return None;
    }
    // microtype stops at load time on (u)pTeX. A DVI driver can be
    // selected even for an all-English article without Japanese metrics.
    let program = program(preamble);
    if japanese.is_some()
        || matches!(
            program.as_deref(),
            Some("latex" | "ptex" | "uptex" | "platex" | "uplatex")
        )
    {
        return None;
    }
    let dvi = |keys: &str| {
        keys.split(',')
            .any(|v| matches!(v.trim(), "dvipdfmx" | "dvipdfm" | "dvips"))
    };
    let mut dvi_driver = dvi(options);
    let mut loaded = false;
    let (mut margin, mut width) = (true, true);
    // The pTeX engines already returned above. A dual-engine preamble
    // often loads hyperref with dvipdfmx only in its pTeX branch.
    for (_, cmd, tail) in
        super::super::document_commands_excluding(s, &["ptex", "pTeX", "uptex", "upTeX"])
    {
        let keys = match cmd {
            "microtypesetup" if loaded => group(tail).map(|(keys, _)| keys),
            "PassOptionsToPackage" | "usepackage" | "RequirePackage" => {
                let pass = cmd == "PassOptionsToPackage";
                let (keys, rest) = if pass {
                    group(tail)?
                } else {
                    option(tail).unwrap_or(("", tail))
                };
                let names = group(rest)?.0;
                if !pass
                    && dvi(keys)
                    && names.split(',').any(|name| {
                        matches!(
                            name.trim(),
                            "hyperref" | "graphics" | "graphicx" | "geometry" | "xcolor" | "color"
                        )
                    })
                {
                    dvi_driver = true;
                }
                if loaded || !names.split(',').any(|n| n.trim() == "microtype") {
                    continue;
                }
                loaded = !pass;
                Some(keys)
            }
            _ => continue,
        }?;
        for item in key_values(keys) {
            let (key, value) = item.split_once('=').unwrap_or((item, "true"));
            let key = key.trim();
            if !matches!(key, "expansion" | "protrusion" | "activate" | "disable") {
                continue;
            }
            let raw = value.trim();
            let value = match group(raw)
                .filter(|(_, t)| t.is_empty())
                .map_or(raw, |v| v.0.trim())
            {
                "true" | "nocompatibility" => true,
                "false" => false,
                _ => return None,
            };
            match key {
                "protrusion" => margin = value,
                "expansion" => width = value,
                "activate" => (margin, width) = (value, value),
                "disable" if value => return None,
                _ => {}
            }
        }
    }
    if program.is_none() && dvi_driver && !s.contains("fontspec") && !s.contains("xeCJK") {
        return None;
    }
    // microtype-xetex.def enables protrusion but ignores expansion.
    // Apply this limit after package options and \microtypesetup: a
    // later activate=true still cannot enable expansion on XeTeX.
    if matches!(program.as_deref(), Some("xelatex" | "xetex")) {
        width = false;
    }
    match (loaded, margin, width) {
        (true, true, true) => Some("microtype=true"),
        (true, true, false) => Some("protrusion=true"),
        (true, false, true) => Some("expansion=true"),
        _ => None,
    }
}

fn assignment<'a>(name: &str, tail: &'a str) -> Option<&'a str> {
    let remainder = layout_assignment(name, tail)?;
    Some(
        tail[..tail.len() - remainder.len()]
            .trim()
            .trim_start_matches('=')
            .trim(),
    )
}

pub(super) fn settings(
    s: &str,
    body: &str,
    size: f64,
    units: &Dimensions,
    fields: &mut Vec<String>,
) {
    let mut ragged = false;
    let mut spread = None;
    let mut normal = Some(12.);
    let mut indent = normal;
    let mut lengths =
        FLOAT_LENGTHS.map(|key| key.elastic.is_none().then_some(f64::from(key.points)));
    let mut lmodern = false;
    let mut mathtools = false;
    let mut xurl = false;
    let factor = |t: &str| group(t).and_then(|(value, _)| value.trim().parse::<f64>().ok());
    for (cmd, tail) in preamble_commands(s) {
        match cmd {
            "raggedbottom" => ragged = true,
            "flushbottom" => ragged = false,
            "usepackage" | "RequirePackage" => {
                let names = option(tail).map_or(tail, |(_, rest)| rest);
                if let Some((names, _)) = group(names) {
                    for name in names.split(',').map(str::trim) {
                        lmodern |= name == "lmodern";
                        mathtools |= name == "mathtools";
                        xurl |= name == "xurl";
                    }
                }
            }
            "linespread" => spread = factor(tail),
            "renewcommand" => {
                if let Some((_, value)) =
                    group(tail).filter(|(name, _)| name.trim() == r"\baselinestretch")
                {
                    spread = factor(value);
                }
            }
            _ if matches!(
                cmd,
                "normalparindent" | "parindent" | "setlength" | "addtolength"
            ) || float_length(cmd).is_some() =>
            {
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
                    _ => {
                        let Some(i) = FLOAT_LENGTHS.iter().position(|key| key.name == name) else {
                            continue;
                        };
                        &mut lengths[i]
                    }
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
    for (key, length) in FLOAT_LENGTHS.into_iter().zip(lengths) {
        if let Some(value) = length.filter(|v| (0.0..=120.0).contains(v)) {
            let pt = (value * 1000.).round() / 1000.;
            if (key.elastic.is_some() || pt != f64::from(key.points))
                && (key.name != "captionindent" || 2. * pt * 72. / 72.27 < units.measure)
            {
                fields.push(format!("{}={}", key.argument, decimal(pt)));
            }
        }
    }
    super::super::parameters::break_settings(s, true, fields);
    if ragged {
        fields.push("ragged_bottom=true".to_owned());
    }
    if let Some(extra) = units.emergency_stretch(s).filter(|&v| v > 0.) {
        fields.push(format!("emergency_stretch={}", decimal(extra)));
    }
    // The package also redefines ordinary LaTeX braces. Keep this
    // distinction when a document or one of its macros uses them.
    let braces = |source: &str| source.contains(r"\underbrace") || source.contains(r"\overbrace");
    if mathtools
        && super::super::super::syntax::brace_restorations(s).is_none()
        && (braces(s) || (braces(body) && braces(&super::super::strip_comments(body))))
    {
        fields.push("mathtools=true".to_owned());
    }
    if xurl {
        fields.push("xurl=true".to_owned());
    }
    if lmodern {
        fields.push("lmodern=true".to_owned());
    }
}

// Keep an explicit editor directive, including a choice of a different
// engine. dvipdfmx alone is also used in English documents. Restrict the
// implicit choice to Japanese text written for the pTeX family.
pub(super) fn japanese(
    preamble: &str,
    clean: &str,
    options: &str,
    body: &str,
) -> Option<&'static str> {
    if let Some(name) = program(preamble) {
        return match name.as_str() {
            "platex" => Some("platex"),
            "uplatex" => Some("uplatex"),
            _ => None,
        };
    }
    let class = |s| options.split(',').any(|v| v.trim() == s);
    if class("uplatex") {
        return Some("uplatex");
    }
    if class("platex") {
        return Some("platex");
    }
    if clean.contains("xeCJK") || clean.contains("luatexja") || clean.contains("fontspec") {
        return None;
    }
    if !(class("dvipdfmx") || clean.contains("{plautopatch}") || clean.contains("[dvipdfmx")) {
        return None;
    }
    if !clean.chars().any(super::super::jsclasses::japanese)
        && !super::super::strip_comments(body)
            .chars()
            .any(super::super::jsclasses::japanese)
    {
        return None;
    }
    if class("dvipdfmx") || clean.contains(r"\ifptex") || clean.contains(r"\ifuptex") {
        Some("uplatex")
    } else {
        Some("platex")
    }
}

#[cfg(test)]
mod tests {
    fn writer(s: &str) -> String {
        super::super::ams_writer(&format!(r"\documentclass{{amsart}}{s}"), "")
            .unwrap()
            .0
    }

    #[test]
    fn brace_spacing_needs_a_loaded_package_and_an_active_brace() {
        let style = r"\documentclass{amsart}\usepackage{amsmath,mathtools}";
        let parse = |s: &str, body: &str| super::super::ams_writer(s, body).unwrap().0;
        let explicit = "amsart(mathtools=true, manuscript::get())";
        let default = "amsart(manuscript::get())";
        assert_eq!(parse(style, r"$\underbrace{xy}_{n}$"), explicit);
        assert_eq!(parse(style, r"% \overbrace{xy}"), default);
        let ordinary =
            format!(r"{style}\let\underbrace\LaTeXunderbrace\let \overbrace = \LaTeXoverbrace");
        assert_eq!(parse(&ordinary, r"$f\coloneqq\underbrace{x}_n$"), default);
        let local =
            format!(r"{style}{{\let\underbrace\LaTeXunderbrace\let\overbrace\LaTeXoverbrace}}");
        assert_eq!(parse(&local, r"$\underbrace{x}_n$"), explicit);
        assert_eq!(
            parse(r"\documentclass{amsart}", r"$\overbrace{xy}$"),
            default
        );
        assert_eq!(
            writer(r"\RequirePackage{mathtools}\newcommand{\pair}{\overbrace{xy}}"),
            explicit
        );
    }

    #[test]
    fn japanese_ams_preserves_a_declared_engine_and_avoids_latin_and_other_engines() {
        let parse = |head: &str, body: &str| super::super::ams_writer(head, body).unwrap().0;
        let explicit = "% !TeX program = platex\n\\documentclass[dvipdfmx]{amsart}";
        assert_eq!(
            parse(explicit, "A"),
            r#"amsart(japanese="platex", manuscript::get())"#
        );
        let auto = r"\RequirePackage{plautopatch}\documentclass{amsart}";
        assert_eq!(
            parse(auto, "第一節"),
            r#"amsart(japanese="platex", manuscript::get())"#
        );
        for (head, body) in [
            (auto, "A % 和文"),
            (r"\documentclass{amsart}", "原稿"),
            (
                r"\documentclass[dvipdfmx]{amsart}\usepackage{luatexja}",
                "原稿",
            ),
            (
                "% !TeX program = xelatex\n\\documentclass[uplatex]{amsart}",
                "原稿",
            ),
        ] {
            assert_eq!(parse(head, body), "amsart(manuscript::get())", "{head}");
        }
    }

    #[test]
    fn a_dvi_writer_does_not_activate_inert_microtype_settings() {
        for s in [
            r"\usepackage{microtype}\usepackage[unicode,dvipdfmx]{hyperref}",
            r"\usepackage[dvipdfmx]{graphicx}\usepackage{microtype}",
        ] {
            assert_eq!(writer(s), "amsart(manuscript::get())");
        }
        let japanese =
            "% !TeX program = uplatex\n\\documentclass{amsart}\\usepackage{lmodern,microtype}";
        assert_eq!(
            super::super::ams_writer(japanese, "A").unwrap().0,
            r#"amsart(japanese="uplatex", lmodern=true, manuscript::get())"#
        );
        assert_eq!(
            writer(r"\usepackage{microtype}\newcommand{\unused}{\usepackage[dvipdfmx]{graphicx}}"),
            "amsart(microtype=true, manuscript::get())"
        );
    }

    #[test]
    fn dual_engine_packages_only_set_the_active_driver_and_expansion() {
        let common = r"\usepackage{microtype}\usepackage{iftex}
\ifptex\usepackage[dvipdfmx,hidelinks]{hyperref}
\else\usepackage[hidelinks]{hyperref}\fi";
        assert_eq!(writer(common), "amsart(microtype=true, manuscript::get())");
        assert_eq!(
            writer(
                r"\ifpTeX\ifupTeX\usepackage[dvipdfmx]{graphicx}\fi
                     \else\usepackage[protrusion=false]{microtype}\fi"
            ),
            "amsart(expansion=true, manuscript::get())"
        );
        for source in [
            r"\ifuptex\usepackage{microtype}\fi",
            r"\ifptex\else\usepackage[dvipdfmx]{hyperref}\fi\usepackage{microtype}",
            r"\newif\ifptex\ifptex\else\usepackage{microtype}\fi",
        ] {
            assert_eq!(writer(source), "amsart(manuscript::get())");
        }
    }

    #[test]
    fn apply_only_the_optical_features_of_the_declared_engine() {
        let import = |name: &str, packages: &str| {
            let preamble =
                format!("% !TeX TS-program = {name}\n\\documentclass{{amsart}}\n{packages}");
            super::super::ams_writer(&preamble, "").unwrap().0
        };
        for engine in ["XeLaTeX", "xetex"] {
            for declaration in [
                r"\usepackage{microtype}",
                r"\usepackage{lipsum,microtype}\microtypesetup{expansion=true}",
                r"\PassOptionsToPackage{activate=true}{microtype}\RequirePackage{microtype}",
            ] {
                assert_eq!(
                    import(engine, declaration),
                    "amsart(protrusion=true, manuscript::get())"
                );
            }
            assert_eq!(
                import(engine, r"\usepackage[protrusion=false]{microtype}"),
                "amsart(manuscript::get())"
            );
        }
        // Ordinary article has no Japanese class hint to pass to optical.
        for engine in ["latex", "ptex", "platex", "uptex", "uplatex"] {
            let preamble = format!("% !TeX program = {engine}\n");
            assert_eq!(
                super::optical(r"\usepackage{microtype}", &preamble, "", None),
                None
            );
        }
        for engine in ["pdflatex", "lualatex"] {
            assert_eq!(
                import(engine, r"\usepackage{microtype}"),
                "amsart(microtype=true, manuscript::get())"
            );
        }
    }

    #[test]
    fn keeps_static_microtype_settings_in_package_order() {
        for source in [
            r"\PassOptionsToPackage{expansion=false}{microtype}",
            r"\usepackage[activate=false]{microtype}",
            r"\usepackage[disable]{microtype}",
            r"\usepackage[protrusion=\flag]{microtype}",
            r"\newcommand{\fake}{\usepackage{microtype}}",
            r"\iffalse\usepackage{microtype}\fi",
            "% \\usepackage{microtype}\n\\usepackage{amssymb}",
            r"\usepackage{microtype}\microtypesetup{activate=false}",
            r"\usepackage{mymicrotype}\microtypesetup{activate=true}",
        ] {
            assert_eq!(writer(source), "amsart(manuscript::get())", "{source}");
        }
        assert_eq!(
            writer(r"\usepackage{lmodern, microtype}"),
            "amsart(lmodern=true, microtype=true, manuscript::get())"
        );
        assert_eq!(
            writer(r"\PassOptionsToPackage{expansion=false}{microtype}\RequirePackage{microtype}"),
            "amsart(protrusion=true, manuscript::get())"
        );
        assert_eq!(
            writer(r"\usepackage[activate=false]{microtype}\microtypesetup{expansion={true}}"),
            "amsart(expansion=true, manuscript::get())"
        );
        assert_eq!(
            writer(
                r"\usepackage[protrusion = false, final]{microtype}{\microtypesetup{activate=false}}"
            ),
            "amsart(expansion=true, manuscript::get())"
        );
    }

    #[test]
    fn latin_modern_changes_metrics_independently_of_optical_spacing() {
        assert_eq!(
            writer(r"\usepackage[T1]{fontenc}\usepackage{lmodern}"),
            "amsart(lmodern=true, manuscript::get())"
        );
        assert_eq!(
            writer(r"\RequirePackage[lighttt]{lmodern,microtype}\microtypesetup{activate=false}"),
            "amsart(lmodern=true, manuscript::get())"
        );
        assert_eq!(
            writer(r"\usepackage[T1]{fontenc}{\usepackage{lmodern}}"),
            "amsart(manuscript::get())"
        );
        assert_eq!(
            writer(r"\PassOptionsToPackage{lighttt}{lmodern}\usepackage{microtype}"),
            "amsart(microtype=true, manuscript::get())"
        );
    }

    #[test]
    fn the_last_global_line_setting_wins_without_promoting_local_switches() {
        assert_eq!(
            writer(r"\sloppy\begingroup\fussy\endgroup\newcommand{\custom}{\tolerance=10}"),
            "amsart(tolerance=9999, emergency_stretch=3, manuscript::get())"
        );
        assert_eq!(writer(r"\sloppy\fussy"), writer(""));
        assert_eq!(
            writer(r"\pretolerance=-1\tolerance=108\sloppy\tolerance=600\emergencystretch=2em\linepenalty=13\hyphenpenalty=10000\exhyphenpenalty=5\relpenalty=0\binoppenalty=4\adjdemerits=12000\doublehyphendemerits=0\finalhyphendemerits=-100"),
            "amsart(pretolerance=-1, tolerance=600, line_penalty=13, hyphen_penalty=10000, explicit_hyphen_penalty=5, relation_penalty=0, binary_penalty=4, adjacent_demerits=12000, double_hyphen_demerits=0, final_hyphen_demerits=-100, emergency_stretch=2, manuscript::get())"
        );
        for bad in [
            r"\pretolerance=-2",
            r"\tolerance=600\tolerance=\numexpr1+2\relax",
            r"\tolerance=0.3",
            r"\linepenalty=10001",
            r"\adjdemerits=100000001",
            r"\hyphenpenalty=2em",
        ] {
            assert_eq!(writer(bad), writer(""), "{bad}");
        }
    }

    #[test]
    fn paragraph_edges_have_distinct_ams_defaults() {
        let src = r"\clubpenalty=10000\widowpenalty=10000\displaywidowpenalty=50";
        assert_eq!(writer(src), "amsart(manuscript::get())");
        assert_eq!(
            writer(&format!(r"{src}\clubpenalty=0\widowpenalty 150\displaywidowpenalty=-10")),
            "amsart(club_penalty=0, widow_penalty=150, display_widow_penalty=-10, manuscript::get())"
        );
        for reset in [r"\numexpr 3+4\relax", "75.5", "1x", "10001", "-10000"] {
            let out = writer(&format!(r"\clubpenalty=10\clubpenalty={reset}"));
            assert!(!out.contains("club_penalty"), "{out}");
        }
    }

    #[test]
    fn float_gaps_distinguish_rigid_lengths_from_the_class_skips() {
        assert_eq!(
            writer(
                r"\intextsep=1pc
                \setlength{\textfloatsep}{1.5em}
                \floatsep=6pt \addtolength{\floatsep}{.5pt}
                {\intextsep=8pt}"
            ),
            "amsart(in_text_sep=12, text_float_sep=15, float_sep=6.5, manuscript::get())"
        );
        for header in [
            r"\intextsep=12pt plus 6pt minus 4pt",
            r"\setlength{\textfloatsep}{15pt plus 8pt minus 5pt}",
            r"\addtolength{\floatsep}{5pt}",
            r"\intextsep=9pt\intextsep=0.5\baselineskip",
            r"\floatsep=121pt \textfloatsep=-1pt",
        ] {
            assert_eq!(writer(header), writer(""), "{header}");
        }
    }

    #[test]
    fn captions_use_only_explicit_global_lengths_in_points() {
        assert_eq!(writer(r"\captionindent=1pc
            \addtolength{\captionindent}{6.5pt}
            \setlength{\abovecaptionskip}{.75em}
            \belowcaptionskip 0pt
            \newcommand{\fake}{\captionindent=40pt}
            {\abovecaptionskip=99pt}"),
            "amsart(caption_indent=18.5, above_caption_skip=7.5, below_caption_skip=0, manuscript::get())");
        for header in [
            r"\captionindent=3pc\abovecaptionskip=12pt\belowcaptionskip=1pc",
            r"\captionindent=9pt \setlength{\captionindent}{\linewidth}",
            r"\captionindent=121pt \abovecaptionskip=-3pt",
            r"\belowcaptionskip 9pt plus 2pt",
            r"\usepackage[a4paper,margin=80mm]{geometry}\captionindent=80pt",
        ] {
            let output = writer(header);
            assert!(!output.contains("caption"), "{header} -> {output}");
        }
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
            "amsart(leading=14.4, indent=10, broken_penalty=250, emergency_stretch=1.5, manuscript::get())");
    }

    #[test]
    fn eleven_point_text_units_do_not_change_the_drawing_grid() {
        let (writer, grid, _) =
            super::super::ams_writer(r"\documentclass[11pt]{amsart}\emergencystretch=10.95pt", "")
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
