//! Read literal Beamer header dimensions. TeX uses points, the panel
//! protocol uses integer PDF points and the text origin uses millipoints.
use super::super::{layout::points, paper::Screen};
use super::{color, group, plain_tag, Color};
use std::collections::{BTreeMap, BTreeSet};

const PT: f64 = 72. / 72.27;
// In a beamercolorbox the local \fontsize groups end before \par.
// The lines inherit the outer frametitle font's baseline skip.
const BOX_BASELINE: f64 = 18. * PT;

pub(super) struct Subtitle {
    pub(super) size: f64,
    pub(super) lead: f64,
    pub(super) ink: Color,
    pub(super) gap: f64,
    pub(super) frames: BTreeSet<usize>,
}

pub(super) struct TitleRule {
    pub(super) width: f64,
    pub(super) weight: f64,
    pub(super) before: f64,
    pub(super) ink: Color,
}

pub(super) struct Style {
    pub(super) parskip: i32,
    pub(super) ipa: bool,
    pub(super) full_width: bool,
    pub(super) liberation: bool,
    pub(super) heros: bool,
    pub(super) alphabet: Alphabet,
    pub(super) furniture: super::furniture::Furniture,
    pub(super) size: f64,
    pub(super) lead: f64,
    pub(super) before: f64,
    pub(super) below: f64,
    pub(super) inset: f64,
    pub(super) underline: Option<TitleRule>,
    pub(super) section: Option<(f64, f64, Color)>,
    pub(super) section_bold: bool,
    pub(super) section_link: bool,
    pub(super) subtitle: Option<Subtitle>,
    pub(super) boxed: bool,
    pub(super) title: Color,
    pub(super) top: f64,
    pub(super) bars: Option<super::bars::Bars>,
    pub(super) appendix: Option<usize>,
    pub(super) sections: BTreeMap<usize, String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Alphabet {
    Math,
    NewTx,
    Sans,
    Serif,
    Termes,
}

// Beamer normally takes Latin variables from its sans face. In particular
// professionalfonts leaves the math font alone even with \setsansfont.
pub(super) fn alphabet(mut source: &str) -> Alphabet {
    use super::super::{command, opaque, option};
    let mut serif = false;
    let mut main = false;
    let mut termes = false;
    let mut lmodern = false;
    let mut professional = false;
    let mut newtx = false;
    while let Some(i) = source.find(['\\', '%']) {
        let part = &source[i..];
        if let Some(rest) = opaque(part) {
            source = rest;
            continue;
        }
        let Some((cmd, tail)) = command(part) else {
            break;
        };
        source = tail;
        match cmd {
            "setmathfont" => return Alphabet::Math,
            "beamer@suppressreplacementstrue" => {
                professional = true;
                continue;
            }
            "setmainfont" => {
                main = true;
                termes = group(super::super::skip_option(tail)).is_some_and(|(name, _)| {
                    matches!(name.trim(), "TeX Gyre Termes" | "texgyretermes-regular.otf")
                });
                continue;
            }
            "begin" if group(tail).is_some_and(|(s, _)| s == "document") => break,
            "documentclass" | "usefonttheme" | "usepackage" | "RequirePackage" => (),
            _ => continue,
        }
        let (opts, tail) = option(tail).unwrap_or(("", tail));
        let has = |key| opts.split(',').any(|s| s.trim() == key);
        let names = group(tail.trim_start()).map_or("", |p| p.0);
        for name in names.split(',').map(str::trim) {
            match (cmd, name) {
                ("documentclass", "beamer") if has("professionalfont") => professional = true,
                ("documentclass", "beamer") => serif = has("mathserif") || has("serif"),
                ("usefonttheme", "serif") => serif = !has("stillsansserifmath"),
                ("usefonttheme", "professionalfonts") => professional = true,
                ("usepackage" | "RequirePackage", "lmodern") => lmodern = true,
                ("usepackage" | "RequirePackage", "newtxmath") if opts.trim().is_empty() => {
                    newtx = true
                }
                (
                    "usepackage" | "RequirePackage",
                    "newtxmath" | "newpxmath" | "mathptmx" | "unicode-math" | "mathpazo",
                ) => return Alphabet::Math,
                _ => (),
            }
        }
    }
    if professional && newtx {
        return Alphabet::NewTx;
    }
    if professional || newtx {
        return Alphabet::Math;
    }
    match (serif, main) {
        (false, _) => Alphabet::Sans,
        (true, false) => Alphabet::Serif,
        (true, true) if termes && !lmodern => Alphabet::Termes,
        (true, true) => Alphabet::Math,
    }
}

#[test]
fn slide_math_follows_beamers_font_replacement() {
    use Alphabet::*;
    assert_eq!(
        alphabet("\\setsansfont{Liberation Sans}%\\usefonttheme{professionalfonts}\n"),
        Sans
    );
    assert_eq!(alphabet(r"\usefonttheme[stillsansserifmath]{serif}"), Sans);
    assert_eq!(alphabet(r"\usefonttheme [onlymath] {serif}"), Serif);
    assert_eq!(alphabet(r"\usefonttheme{professionalfonts}"), Math);
    assert_eq!(alphabet(r"\documentclass[10pt,mathserif]{beamer}"), Serif);
    assert_eq!(alphabet(r"\usepackage{amsmath,newtxmath}"), Math);
    let pro = r"\usefonttheme{professionalfonts}";
    let tx = r"\usepackage{amsmath,newtxmath}";
    assert_eq!(alphabet(&format!("{pro}{tx}")), NewTx);
    assert_eq!(alphabet(&format!("{tx}{pro}")), NewTx);
    assert_eq!(
        alphabet(&format!(r"{pro}\usepackage[scaled=.9]{{newtxmath}}")),
        Math
    );
    assert_eq!(alphabet(r"\usefonttheme{serif}\setmainfont{Another}"), Math);
    let tt = r"\usefonttheme[onlymath]{serif}\setmainfont[Ligatures=TeX]{TeX Gyre Termes}";
    assert_eq!(alphabet(tt), Termes);
    assert_eq!(alphabet(&format!(r"{tt}\usepackage{{lmodern}}")), Math);
    assert_eq!(alphabet(&format!("{tt}{pro}")), Math);
    assert_eq!(alphabet(&format!(r"{tt}\setmainfont{{Another}}")), Math);
    assert_eq!(alphabet(r"\begin{document}\verb|\setmathfont|"), Sans);
}

pub(super) fn template<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    group(
        source
            .rsplit_once(&format!(r"\setbeamertemplate{{{name}}}"))?
            .1,
    )
    .map(|p| p.0)
}
fn space(part: &str) -> f64 {
    part.split(r"\vspace")
        .skip(1)
        .filter_map(|s| group(s.trim_start_matches('*')).and_then(|p| points(p.0)))
        .filter(|v| v.abs() <= 64.)
        .sum::<f64>()
        .clamp(-64., 64.)
}
fn inset(part: &str) -> Option<f64> {
    let rest = part.rsplit_once(r"\hspace")?.1;
    points(group(rest.trim_start_matches('*'))?.0)
}

// A literal rule on the next line of the frame title has its own
// baseline. Keep skips on the two sides of that line separate.
fn title_rule(
    source: &str,
    body: &str,
    indent: f64,
    measure: f64,
    foreground: Color,
) -> Option<(TitleRule, f64)> {
    let (line, args) = body.split_once(r"\rule")?;
    if !line.contains(r"\par") || (inset(line).unwrap_or(0.) - indent).abs() > 0.01 {
        return None;
    }
    let (w, args) = group(args)?;
    let (h, tail) = group(args)?;
    let width = match w.trim() {
        r"\linewidth" | r"\textwidth" if indent == 0. => measure,
        literal => points(literal)?,
    };
    let weight = points(h)?;
    if !(0.1..=measure - indent + 0.01).contains(&width) || !(0.01..=12.).contains(&weight) {
        return None;
    }
    let ink = line
        .rsplit_once(r"\textcolor")
        .and_then(|(_, v)| color(source, group(v)?.0))
        .or_else(|| specified_color(source, line))
        .unwrap_or(foreground);
    Some((
        TitleRule {
            width,
            weight,
            before: space(line),
            ink,
        },
        space(tail),
    ))
}
fn dimensions(tail: &str) -> Option<(f64, f64)> {
    let value = |v: &str| {
        v.trim()
            .trim_end_matches("pt")
            .parse::<f64>()
            .ok()
            .filter(|n| (4.0..=60.).contains(n))
    };
    let (em, tail) = group(tail)?;
    Some((value(em)?, value(group(tail)?.0)?))
}
fn explicit(source: &str, text: &str) -> Option<(f64, f64)> {
    if let Some((_, tail)) = text.rsplit_once(r"\fontsize") {
        return dimensions(tail);
    }
    for frag in text.split('\\').skip(1) {
        let cmd = frag.split(|c: char| !c.is_ascii_alphabetic()).next()?;
        if cmd.is_empty() || !cmd.ends_with("font") {
            continue;
        }
        if let Some((_, tail)) = source.rsplit_once(&format!(r"\newcommand{{\{cmd}}}")) {
            let (def, _) = group(tail)?;
            if let Some((_, tail)) = def.split_once(r"\fontsize") {
                return dimensions(tail);
            }
        }
    }
    None
}
fn specified_color(source: &str, text: &str) -> Option<Color> {
    color(source, group(text.rsplit_once(r"\color")?.1)?.0)
}

// xeCJK defaults to a full em. Keep the bundled IPA face and explicit
// font scaling on their own paths. An arbitrary scale is not a full em.
fn unscaled_sans(source: &str) -> bool {
    let Some((_, rest)) = source.rsplit_once(r"\setCJKsansfont") else {
        return false;
    };
    let (opts, tail) = super::super::option(rest.trim_start()).unwrap_or(("", rest));
    let Some((name, tail)) = group(tail.trim_start()) else {
        return false;
    };
    let trailing = super::super::option(tail.trim_start()).map_or("", |v| v.0);
    !name.trim().is_empty() && !opts.contains("Scale") && !trailing.contains("Scale")
}
#[test]
fn full_width_face_requires_a_literal_unscaled_sans_font() {
    assert!(unscaled_sans(r"\setCJKsansfont{Example}"));
    assert!(!unscaled_sans(r"\setCJKsansfont[Scale=0.96]{Example}"));
    assert!(!unscaled_sans(
        r"\setCJKsansfont{Example}[Scale=MatchLowercase]"
    ));
    assert!(!unscaled_sans(r"\setsansfont{Example}"));
}

impl Style {
    pub(super) fn read(
        source: &str,
        screen: Screen,
        fg: Color,
        accent: Color,
        rule: bool,
    ) -> Option<Self> {
        if !matches!(screen.size, 10 | 11) {
            return None;
        }
        let (margin, right) = screen.precise_margins();
        let measure = screen.width - margin - right;
        if measure < 100. {
            return None;
        }
        let ipa = source.contains("xeCJK") && source.contains("IPAexGothic");
        // Theme::read has already resolved the canvas, including the
        // background inherited from Beamer's normal text colour.
        if !source.contains("luatexja") && !source.contains("xeCJK") {
            return None;
        }
        let title = template(source, "frametitle")?;
        let (prefix, suffix) = title.split_once(r"\insertframetitle")?;
        let boxed = prefix.contains(r"\begin{beamercolorbox}");
        let section = prefix.split_once(r"\insertsection").map(|(s, _)| {
            let (em, lead) = explicit(source, s).unwrap_or(if screen.size == 10 {
                (7., 8.)
            } else {
                (8., 9.5)
            });
            (em, lead, specified_color(source, s).unwrap_or(accent))
        });
        let last = prefix
            .rsplit_once(r"\insertsection")
            .map_or(prefix, |(_, t)| t);
        let (size, lead) = explicit(source, last).or_else(|| {
            (last.contains(r"\Large")
                || source
                    .split_once(r"\setbeamerfont{frametitle}")
                    .and_then(|p| group(p.1))
                    .is_some_and(|v| v.0.contains(r"\Large")))
            .then_some((14.4, 18.))
        })?;
        let title = specified_color(source, last)
            .or_else(|| {
                let (_, tail) = source.rsplit_once(r"\setbeamercolor{frametitle}")?;
                let val = group(tail)?
                    .0
                    .split(',')
                    .find_map(|s| s.trim().strip_prefix("fg="))?;
                color(source, val)
            })
            .unwrap_or(if rule { accent } else { fg });
        let before = space(prefix.split_once(r"\insertsection").map_or(prefix, |p| p.0));
        let inset = inset(last)
            .filter(|v| !boxed && !rule && section.is_none() && (0.0..measure - 10.).contains(v))
            .unwrap_or(0.);
        let (underline, below) = if !rule && !boxed && section.is_none() {
            title_rule(source, suffix, inset, measure, title)
                .map_or_else(|| (None, space(suffix)), |(line, gap)| (Some(line), gap))
        } else {
            (None, space(suffix))
        };
        // Without interline glue, the first CJK glyph's ascent sets
        // the baseline rather than the class's full baseline skip.
        let lead = if underline.is_some()
            && prefix.contains(r"\nointerlineskip")
            && source.contains("xeCJK")
        {
            size * 0.85
        } else {
            lead
        };
        let subtitle = suffix
            .split_once(r"\insertframesubtitle")
            .filter(|_| boxed && !rule && !ipa)
            .and_then(|(row, _)| {
                let (size, lead) = explicit(source, row)?;
                Some(Subtitle {
                    size,
                    lead,
                    ink: specified_color(source, row).unwrap_or(title),
                    gap: space(row),
                    frames: BTreeSet::new(),
                })
            });
        let top = if rule {
            // A horizontal section navigator consists of a filled progress
            // strip and a head/foot box. ex belongs to the small head font.
            let head = template(source, "headline").unwrap_or("");
            let strip = head
                .split_once(r"(\paperwidth,")
                .and_then(|p| p.1.split_once(')'))
                .and_then(|p| points(p.0))
                .unwrap_or(0.);
            let ex = if ipa { 0.5127 } else { 0.4444 } * 6. * PT;
            strip
                + ["ht=", "dp="]
                    .iter()
                    .filter_map(|k| {
                        head.split_once(k)?
                            .1
                            .split([',', ']'])
                            .next()?
                            .strip_suffix("ex")?
                            .parse::<f64>()
                            .ok()
                    })
                    .sum::<f64>()
                    * ex
        } else {
            0.
        };
        if !top.is_finite() || !(0.0..60.).contains(&top) {
            return None;
        }
        let gap = if section.is_some() { space(last) } else { 0. };
        let liberation = source.contains(r"\setsansfont{Liberation Sans}");
        let heros = source
            .rsplit_once(r"\setsansfont")
            .and_then(|(_, t)| group(super::super::skip_option(t)))
            .is_some_and(|(face, _)| {
                matches!(face.trim(), "TeX Gyre Heros" | "texgyreheros-regular.otf")
            });
        let furniture = super::furniture::Furniture::read(source, screen, ipa, accent);
        let parskip = super::super::slide_spacing::preamble(source, screen.size);
        let mut style = Self {
            parskip,
            ipa,
            full_width: !ipa && source.contains("xeCJK") && unscaled_sans(source),
            liberation,
            heros,
            alphabet: alphabet(source),
            furniture,
            size,
            lead,
            before,
            below,
            inset,
            underline,
            section,
            section_bold: prefix
                .split_once(r"\insertsection")
                .is_some_and(|(line, _)| line.contains(r"\bfseries")),
            section_link: prefix.contains(r"\insertsectionhead"),
            subtitle,
            boxed,
            title,
            top,
            bars: if !rule && boxed {
                super::bars::Bars::read(source)
            } else {
                None
            },
            appendix: None,
            sections: Default::default(),
        };
        if let Some((_, v, _)) = &mut style.section {
            *v = if style.subtitle.is_some() {
                BOX_BASELINE + gap
            } else {
                (*v + 8.) * PT + gap
            };
        }
        Some(style)
    }
    pub(super) fn observe(&mut self, n: usize, cmd: &str, tail: &str) {
        match cmd {
            "appendix" => {
                self.appendix.get_or_insert(n);
            }
            "section" => {
                if let Some((v, _)) =
                    group(super::super::skip_option(tail)).filter(|p| plain_tag(p.0))
                {
                    self.sections.insert(n + 1, v.trim().to_string());
                }
            }
            _ => (),
        }
    }
    pub(super) fn face(&self, bold: bool) -> &'static str {
        if self.ipa {
            "ipa"
        } else if self.heros {
            if bold {
                "bold"
            } else {
                "heros"
            }
        } else if self.liberation {
            if bold {
                "ja-latin-bold"
            } else {
                "ja-latin"
            }
        } else if bold {
            "ja-bold"
        } else {
            "ja"
        }
    }
}
