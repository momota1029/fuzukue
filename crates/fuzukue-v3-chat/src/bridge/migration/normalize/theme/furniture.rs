//! Literal Beamer headline and footline boxes. Leave the spacing between
//! section names to the text shaper, including after a label is edited.
use super::super::{group, layout::points, paper::Screen};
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
    pub(super) stripe: Option<(f64, Color)>,
    pub(super) divider: Option<Divider>,
    pub(super) foot: Option<Foot>,
    pub(super) ink: Color,
    pub(super) current: Color,
}
fn dim(s: &str, k: &str, ex: f64) -> Option<f64> {
    let raw = s.split_once(k)?.1.split([',', ']']).next()?.trim();
    let d = if let Some(v) = raw.strip_suffix("ex") {
        v.parse::<f64>().ok()? * ex
    } else {
        points(raw)?
    };
    (0.0..=100.).contains(&d).then_some(d)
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
    pub(super) fn read(source: &str, screen: Screen, ipa: bool, accent: Color) -> Self {
        let em = if screen.size == 11 { 6. } else { 5. };
        let ex = em * PT * if ipa { 0.52832 } else { 0.44444 };
        let fg = |k: &str| {
            let (args, _) = group(source.rsplit_once(&format!(r"\setbeamercolor{{{k}}}"))?.1)?;
            color(
                source,
                args.split(',').find_map(|s| s.trim().strip_prefix("fg="))?,
            )
        };
        let head = (|| {
            let s = template(source, "headline")?;
            if !s.contains(r"\insertsectionnavigationhorizontal{\textwidth}")
                || !s.contains(r"wd=\paperwidth")
            {
                return None;
            }
            let strip = points(s.split_once(r"(\paperwidth,")?.1.split_once(')')?.0)?;
            let skip = s
                .split_once(r"\vspace")
                .and_then(|p| group(p.1))
                .and_then(|p| p.0.strip_suffix("ex"))
                .and_then(|e| e.parse::<f64>().ok())
                .unwrap_or(0.)
                * ex;
            let y = strip + skip + dim(s, "ht=", ex)?;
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
                    let script_ex = if screen.size == 11 { 8. } else { 7. } * PT * 0.52832;
                    return Some(Foot::Count {
                        prefix,
                        baseline: screen.height - dim(s, "dp=", script_ex)?,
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
