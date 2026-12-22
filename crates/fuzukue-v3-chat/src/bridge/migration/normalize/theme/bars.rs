//! Literal two-phase progress bars used in Beamer headline templates.
//! A subheading occupies the horizontal box between the two strips.
use super::super::layout::points;
use super::{color, group, plain_tag, Color};
use std::fmt::Write;

const PT: f64 = 72. / 72.27;
pub(super) struct Bars {
    pub top: f64,
    pub total: f64,
    pub phases: [String; 2],
    pub active: Color,
    pub other: Color,
    pub track: Color,
    pub size: f64,
    pub baseline: f64,
    pub thickness: f64,
    pub foot: Option<(f64, f64, f64)>,
}

fn skip(s: &str) -> Option<f64> {
    points(
        s.trim_start()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
            .next()?,
    )
}
fn paint(source: &str, s: &str) -> Option<Color> {
    color(source, group(s.split_once(r"\color")?.1)?.0)
}
impl Bars {
    pub fn read(source: &str) -> Option<Self> {
        let definition = |name: &str| {
            group(super::super::skip_option(
                source.rsplit_once(&format!(r"\newcommand{{\{name}}}"))?.1,
            ))
            .map(|p| p.0)
        };
        let head = super::typography::template(source, "headline")?;
        let body = definition("progressbar").filter(|_| head.contains(r"\progressbar"))?;
        let name = definition("phaselabel")?;
        let active = paint(source, name)?;
        let other = paint(source, name.split_once(r"\else")?.1)?;
        let track = paint(source, body.split_once(r"\rule{\barfill}")?.1)?;
        let top = points(group(body.split_once(r"\rule{\paperwidth}")?.1)?.0)?;
        let size = group(body.split_once(r"\fontsize")?.1)?
            .0
            .parse::<f64>()
            .ok()?;
        let mut it = body.split(r"\vskip").skip(1);
        let first = skip(it.next()?)?;
        let second = skip(it.next()?)?;
        let thickness = points(group(body.split_once(r"\rule{\barfill}")?.1)?.0)?;
        let mut it = body.split(r"\phaselabel").skip(1);
        let mut label = || {
            let s = group(group(it.next()?)?.1)?.0;
            plain_tag(s).then(|| s.to_string())
        };
        let phases = [label()?, label()?];
        if it.next().is_some()
            || !(4.0..=12.).contains(&size)
            || [first, second, top, thickness]
                .iter()
                .any(|d| !(0.0..=6.).contains(d))
        {
            return None;
        }
        let baseline = top + first + size * 0.962216 * 0.88 * PT;
        let total = top + first + size * 0.962216 * PT + second + thickness;
        let foot = (|| {
            let raw = super::typography::template(source, "footline")?;
            let (w, v) = group(raw.split_once(r"\rule")?.1)?;
            let indent = points(w.split_once(r"\paperwidth-")?.1.split_once(r"\relax")?.0)?;
            let thickness = points(group(v)?.0)?;
            let dp = points(raw.split_once("dp=")?.1.split_once(',')?.0)?;
            let ht = points(raw.split_once("ht=")?.1.split_once(',')?.0)?;
            if !(0.0..64.).contains(&indent)
                || !(0.05..3.).contains(&thickness)
                || !(0.0..30.).contains(&(dp + ht))
            {
                return None;
            }
            Some((indent, thickness, ht + dp))
        })();
        Some(Self {
            top,
            total,
            phases,
            active,
            other,
            track,
            size,
            baseline,
            thickness,
            foot,
        })
    }
    pub(super) fn stripe(&self) -> String {
        if self.top == 0. {
            return String::new();
        }
        let [r, g, b] = self.active;
        let h = (self.top * 1000.).round().max(1.);
        format!(r#" + (if phase < 0: "" else: " top {h} {r} {g} {b}")"#)
    }
    pub fn paint(&self, helper: &mut String, screen: f64, height: f64, left: f64, width: f64) {
        let [r, g, b] = self.active;
        let [u, v, w] = self.track;
        let right = left + width;
        let _ = writeln!(
            helper,
            r#"        if phase > 0: fill(ink({u},{v},{w}),rect(pt({:.0},{:.0}),pt({:.0},{:.0}))) else: ()"#,
            100. * left,
            100. * (self.total - self.thickness),
            100. * right,
            100. * self.total
        );
        let _ = writeln!(
            helper,
            r#"        if phase > 0: fill(ink({r},{g},{b}),rect(pt({:.0},{:.0}),pt(phase,{:.0}))) else: ()"#,
            100. * left,
            100. * (self.total - self.thickness),
            100. * self.total
        );
        if let Some((indent, t, d)) = self.foot {
            let y = height - d + 0.333 * d / 2.;
            let _ = writeln!(
                helper,
                r#"        if phase < 0: () else: fill(ink({u},{v},{w}),rect(pt({:.0},{:.0}),pt({:.0},{:.0})))"#,
                100. * left,
                100. * (y - t),
                100. * (left + screen - indent),
                100. * y
            );
        }
    }
}
