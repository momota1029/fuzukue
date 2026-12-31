//! Literal Beamer headline and footline boxes. Leave the spacing between
//! section names to the text shaper, including after a label is edited.
use super::super::{group, layout::points, option, paper::Screen, slide_spacing::size_steps};
use super::{color, plain_literal, typography::template, Color};

const PT: f64 = 72. / 72.27;
const CM: f64 = 72. / 2.54;
pub(super) struct Head {
    pub(super) x: f64,
    pub(super) width: f64,
    pub(super) y: f64,
    pub(super) muted: Color,
}
pub(super) enum Foot {
    Section { baseline: f64 },
    End { right: f64, baseline: f64 },
    Text { prefix: String, baseline: f64 },
    Count { prefix: String, baseline: f64 },
}
pub(super) struct Divider {
    pub(super) width: f64,
    pub(super) weight: f64,
    pub(super) gap: f64,
    pub(super) color: Color,
    pub(super) height: f64,
}
pub(in super::super) struct Furniture {
    pub(super) head: Option<Head>,
    pub(super) head_height: f64,
    pub(super) foot_height: Option<f64>,
    pub(super) stripe: Option<(f64, Color)>,
    pub(super) divider: Option<Divider>,
    pub(super) foot: Option<Foot>,
    pub(super) ink: Color,
    pub(super) current: Color,
}
fn length(raw: &str, ex: f64) -> Option<f64> {
    if let Some(v) = raw.trim().strip_suffix("ex") {
        let value = v.trim().parse::<f64>().ok()? * ex;
        value.is_finite().then_some(value)
    } else {
        points(raw)
    }
}
fn dim(s: &str, k: &str, ex: f64) -> Option<f64> {
    let raw = s.split_once(k)?.1.split([',', ']']).next()?.trim();
    let d = length(raw, ex)?;
    (0.0..=100.).contains(&d).then_some(d)
}

// Beamer measures the headline in the head/foot font before placing
// the title. Its last baseline and its full height differ by the depth
// of the color box. The vertical skip preceding that box can be negative.
fn headline(s: &str, ex: f64) -> Option<(f64, f64)> {
    // A progress bar can form the entire headline. Keep its measured
    // contribution even if later glue refers to an unknown macro.
    let (prefix, rest) = s.split_once(r"\begin{beamercolorbox}").unwrap_or((s, ""));
    let options = option(rest).map_or("", |p| p.0);
    let strip = prefix
        .split_once(r"(\paperwidth,")
        .and_then(|p| p.1.split_once(')'))
        .and_then(|p| length(p.0, ex))
        .unwrap_or(0.);
    let skip = prefix
        .split(r"\vspace")
        .skip(1)
        .filter_map(|tail| group(tail.trim_start_matches('*')))
        .filter_map(|p| length(p.0, ex))
        .sum::<f64>();
    let y = strip + skip + dim(options, "ht=", ex).unwrap_or(0.);
    let height = y + dim(options, "dp=", ex).unwrap_or(0.);
    (0.0..60.).contains(&height).then_some((y, height))
}
fn literal(s: &str) -> Option<String> {
    let text = s.trim().replace(r"\'{e}", "é").replace(r"\quad", "　");
    // A running title can be longer than a navigation tab. The type
    // and layout checks still apply to the entire literal.
    plain_literal(&text, 96).then_some(text)
}

fn stripe(source: &str) -> Option<(f64, Color)> {
    let head = template(source, "headline")?.trim();
    let head = if let Some(tail) = head.strip_prefix(r"\hbox") {
        let (inner, rest) = group(tail)?;
        if !rest.trim().is_empty() {
            return None;
        }
        inner.trim()
    } else {
        head
    };
    let (ink, tail) = group(head.strip_prefix(r"\color")?)?;
    let (width, tail) = group(tail.trim_start().strip_prefix(r"\rule")?)?;
    let (weight, rest) = group(tail)?;
    let weight = points(weight)?;
    if !rest.trim().is_empty() || width.trim() != r"\paperwidth" || !(0.05..=12.).contains(&weight)
    {
        return None;
    }
    Some((weight, color(source, ink)?))
}

fn divider(source: &str, s: &str, page: Screen, ex: f64) -> Option<Divider> {
    let (before, tail) = s.split_once(r"\rule")?;
    let ink = color(source, group(before.rsplit_once(r"\color")?.1)?.0)?;
    let (width, tail) = group(tail)?;
    let (weight, rest) = group(tail)?;
    let (left, right) = page.precise_margins();
    let width = match width.trim() {
        r"\textwidth" | r"\linewidth" => page.width - left - right,
        w => {
            page.width
                - points(
                    w.strip_prefix(r"\dimexpr\paperwidth-")?
                        .strip_suffix(r"\relax")?,
                )?
        }
    };
    let height = dim(s, "ht=", ex)? + dim(s, "dp=", ex)?;
    let weight = points(weight)?;
    let rest = rest.trim_start().strip_prefix(r"\par")?.trim_start();
    let gap = if let Some(tail) = rest.strip_prefix(r"\vspace") {
        points(group(tail)?.0)?
    } else {
        0.
    };
    if !(1.0..page.width - left - 1.).contains(&width)
        || !(0.05..=6.).contains(&weight)
        || !(1.0..=50.).contains(&height)
        || !(0.0..height).contains(&gap)
    {
        return None;
    }
    Some(Divider {
        width,
        weight,
        gap,
        color: ink,
        height,
    })
}
impl Furniture {
    pub(super) fn read(source: &str, screen: Screen, liberation: bool, accent: Color) -> Self {
        // beamerbasecolor.sty assigns ht and dp after closing the inner
        // group. A local \scriptsize changes the label, not these lengths.
        let em = f64::from(size_steps(screen.size as u8)[0]);
        let ex = em * PT * if liberation { 0.52832 } else { 0.44444 };
        let fg = |k: &str| {
            let (args, _) = group(source.rsplit_once(&format!(r"\setbeamercolor{{{k}}}"))?.1)?;
            color(
                source,
                args.split(',').find_map(|s| s.trim().strip_prefix("fg="))?,
            )
        };
        let header = template(source, "headline").unwrap_or("");
        let metrics = headline(header, ex);
        let head = (|| {
            let s = header;
            if !s.contains(r"\insertsectionnavigationhorizontal{\textwidth}")
                || !s.contains(r"wd=\paperwidth")
            {
                return None;
            }
            let (y, _) = metrics?;
            // The navigation strip sits inside a color box. Its two
            // 3 mm insets are in addition to the skips of that box.
            // Adding the left skip only to x would push the last tab
            // beyond the right edge on every slide.
            let inset = 0.3 * CM;
            let x = dim(s, "leftskip=", ex)? + inset;
            let right = dim(s, "rightskip=", ex).unwrap_or(0.) + inset;
            let width = screen.width - x - right;
            if !(1.0..=35.).contains(&y) || width <= 0. {
                return None;
            }
            let inactive = fg("section in head/foot").unwrap_or(accent);
            let paper = template_color(source, "normal text", "bg").unwrap_or([255; 3]);
            let muted = std::array::from_fn(|k| ((inactive[k] as u16 + paper[k] as u16) / 2) as u8);
            Some(Head { x, width, y, muted })
        })();
        let s = template(source, "footline").unwrap_or("");
        // A single fixed-height box reserves space even if it contains
        // commands which cannot be reduced to a literal running label.
        let foot_height = (|| {
            let inner = s.trim().strip_prefix(r"\begin{beamercolorbox}")?;
            let (options, body) = option(inner)?;
            let (_, end) = body.split_once(r"\end{beamercolorbox}")?;
            if !end.trim().is_empty() {
                return None;
            }
            let height = dim(options, "ht=", ex)? + dim(options, "dp=", ex)?;
            (0.0..screen.height / 2.)
                .contains(&height)
                .then_some(height)
        })();
        let ink = s
            .split_once(r"\textcolor")
            .or_else(|| s.rsplit_once(r"\color"))
            .and_then(|p| group(p.1))
            .and_then(|p| color(source, p.0))
            .unwrap_or(accent);
        let foot = (|| {
            if s.contains(r"\insertsectionhead") && s.contains(r"\scriptsize") {
                return Some(Foot::Section {
                    baseline: screen.height - dim(s, "dp=", ex)?,
                });
            }
            if s.contains(r"\tiny") && s.contains(r"\insertframenumber/\inserttotalframenumber") {
                let right = points(group(s.rsplit_once(r"\hspace")?.1)?.0)?;
                let gap = points(group(s.rsplit_once(r"\vspace")?.1)?.0)?;
                if (0.0..50.).contains(&right) && (0.0..32.).contains(&gap) {
                    return Some(Foot::End {
                        right,
                        baseline: screen.height - gap - 0.12 * em * PT * 0.962216,
                    });
                }
            }
            // A colored text label on the left and a separately colored
            // current/total counter on the right are both editable.
            if let Some((left, right)) = s.split_once(r"\hfill") {
                let right = right.split_whitespace().collect::<String>();
                if right.contains(r"\insertframenumber/\inserttotalframenumber") {
                    let (_, tail) = group(left.split_once(r"\textcolor")?.1)?;
                    let prefix = literal(group(tail)?.0.trim().strip_prefix(r"\scriptsize")?)?;
                    return Some(Foot::Count {
                        prefix,
                        baseline: screen.height - dim(s, "dp=", ex)?,
                    });
                }
            }
            let prefix = group(s.rsplit_once(r"\color")?.1)?
                .1
                .split_once(r"\hfill\insertframenumber")?
                .0;
            let prefix = literal(prefix)?;
            Some(Foot::Text {
                prefix,
                baseline: screen.height - dim(s, "dp=", ex)?,
            })
        })();
        Self {
            head,
            head_height: metrics.map_or(0., |(_, height)| height),
            foot_height,
            stripe: stripe(source),
            divider: matches!(&foot, Some(Foot::Text { .. }))
                .then(|| divider(source, s, screen, ex))
                .flatten(),
            foot,
            ink,
            current: accent,
        }
    }
}
fn template_color(source: &str, key: &str, name: &str) -> Option<Color> {
    let (args, _) = group(source.rsplit_once(&format!(r"\setbeamercolor{{{key}}}"))?.1)?;
    color(
        source,
        args.split(',')
            .find_map(|s| s.trim().strip_prefix(&format!("{name}=")))?,
    )
}

#[test]
fn the_progress_strip_survives_without_a_box_or_with_unresolved_glue() {
    let strip = r"\fill (0,0) rectangle (\paperwidth,2pt);";
    let (_, height) = headline(strip, 3.).unwrap();
    assert!((height - 2. * PT).abs() < 1e-8);
    let boxed = format!(
        r"{strip}\vspace{{\mystery}}\vspace*{{-.5ex}}
        \begin{{beamercolorbox}}[ht=2ex,dp=1bp]{{normal text}}Tabs\end{{beamercolorbox}}"
    );
    let (y, total) = headline(&boxed, 3.).unwrap();
    assert!((y - (2. * PT + 4.5)).abs() < 1e-8);
    assert!((total - y - 1.).abs() < 1e-8);
}

#[test]
fn footline_box_dimensions_follow_the_class_not_the_label_size() {
    let template = r"\setbeamertemplate{footline}{
        \begin{beamercolorbox}[wd=\paperwidth,ht=3.5ex,dp=1.7ex]{normal text}
        \textcolor{black}{\scriptsize Notes}\hfill
        \textcolor{black}{\scriptsize \insertframenumber/\inserttotalframenumber}
        \end{beamercolorbox}}";
    for (base, tiny) in [(8, 5.), (9, 5.), (10, 5.), (11, 6.), (12, 6.)] {
        let screen = Screen::read(&format!(r"\documentclass[{base}pt]{{beamer}}"));
        for (liberation, ratio) in [(true, 0.52832), (false, 0.44444)] {
            let slots = Furniture::read(template, screen, liberation, [0; 3]);
            let ex = tiny * PT * ratio;
            assert!((slots.foot_height.unwrap() - 5.2 * ex).abs() < 1e-8);
            let Some(Foot::Count { baseline, .. }) = slots.foot else {
                panic!("missing frame number");
            };
            assert!((screen.height - baseline - 1.7 * ex).abs() < 1e-8);
        }
    }
}

#[test]
fn beamer_reserves_the_strip_skip_and_color_box_in_the_same_font() {
    let screen = Screen::read(r"\documentclass[aspectratio=169,11pt]{beamer}");
    let template = r"\setbeamertemplate{headline}{
        \fill (0,0) rectangle (\paperwidth,2pt);\par\vspace{0.5ex}
        \begin{beamercolorbox}[wd=\paperwidth,ht=2.6ex,dp=.8ex,leftskip=.9cm]{normal text}
        \insertsectionnavigationhorizontal{\textwidth}{}{}\end{beamercolorbox}}
        \setbeamertemplate{footline}{
        \begin{beamercolorbox}[wd=\paperwidth,ht=3.2ex,dp=1.4ex]{normal text}
        \scriptsize A\par B\end{beamercolorbox}}";
    let read = |s: &str| Furniture::read(s, screen, true, [0; 3]);
    // XeLaTeX, 11pt Beamer, Liberation Sans. \footheight includes 4pt.
    let slots = read(template);
    assert!((slots.head_height / PT - 14.36270).abs() < 0.001);
    assert!((slots.foot_height.unwrap() / PT + 4. - 18.58160).abs() < 0.001);
    let head = slots.head.unwrap();
    assert!((slots.head_height - head.y - 0.8 * 6. * 0.52832 * PT).abs() < 0.001);
    let other = read(&template.replace("0.5ex", "-0.1ex"));
    assert!((other.head_height / PT - 12.46074).abs() < 0.001);
    let absolute = read(&template.replace("0.5ex", "2pt"));
    assert!((absolute.head_height / PT - 14.77774).abs() < 0.001);
}

#[test]
fn navigation_reserves_both_color_box_skips() {
    let screen = Screen::default();
    let header = r"\setbeamertemplate{headline}{
        \fill (0,0) rectangle (\paperwidth,2pt);
        \begin{beamercolorbox}[wd=\paperwidth,ht=2.6ex,leftskip=.9cm,rightskip=6mm]{normal text}
        \insertsectionnavigationhorizontal{\textwidth}{}{}\end{beamercolorbox}}";
    let read = |s: &str| Furniture::read(s, screen, true, [0; 3]).head.unwrap();
    let h = read(header);
    assert!((h.x - 1.2 * CM).abs() < 1e-6);
    assert!((h.x + h.width + 0.9 * CM - screen.width).abs() < 1e-6);
    let h = read(&header.replace(",rightskip=6mm", ""));
    assert!((h.x + h.width + 0.3 * CM - screen.width).abs() < 1e-6);
}
