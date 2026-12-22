//! Literal Beamer headline and footline boxes. Leave the spacing between
//! section names to the text shaper, including after a label is edited.
use super::super::{group, layout::points, paper::Screen};
use super::{color, plain_tag, typography::template, Color};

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
}
pub(in super::super) struct Furniture {
    pub(super) head: Option<Head>,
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
    plain_tag(&text).then_some(text)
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
            let x = dim(s, "leftskip=", ex)? + 0.3 * CM;
            let width = screen.width - 0.6 * CM;
            if !(1.0..=35.).contains(&y) {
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
