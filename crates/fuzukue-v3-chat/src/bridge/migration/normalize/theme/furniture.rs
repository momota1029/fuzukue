//! Literal Beamer headline and footline boxes. Leave the spacing between
//! section names to the text shaper, including after a label is edited.
use super::super::{frame_rules::Rules, group, layout::points, paper::Screen};
use super::{color, plain_tag, rgb, typography::template, Color};
use std::fmt::Write;

const PT: f64 = 72. / 72.27;
const CM: f64 = 72. / 2.54;
struct Head {
    x: f64,
    width: f64,
    y: f64,
    muted: Color,
}
enum Foot {
    Section { baseline: f64 },
    End { right: f64, baseline: f64 },
    Text { prefix: String, baseline: f64 },
}
pub(in super::super) struct Furniture {
    screen: Screen,
    head: Option<Head>,
    foot: Option<Foot>,
    ink: Color,
    current: Color,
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
            screen,
            head,
            foot,
            ink,
            current: accent,
        }
    }
    pub(in super::super) fn navigate(&self) -> bool {
        self.head.is_some()
    }
    pub(super) fn text_bottom(&self) -> Option<f64> {
        let Foot::End { baseline, .. } = self.foot.as_ref()? else {
            return None;
        };
        let tiny = if self.screen.size == 11 { 6. } else { 5. };
        // Tiny Japanese footer sits in a LuaTeX-ja box with 88% ascent.
        // Beamer reserves another four TeX points above the footline.
        Some(baseline - (4. + 0.88 * 0.962216 * tiny) * PT)
    }
    pub(in super::super) fn inline_footer(&self) -> bool {
        self.foot.is_some()
    }
    pub(super) fn place(
        &self,
        out: &mut String,
        trailer: &mut String,
        face: &str,
        rules: Option<&Rules>,
        footer: Option<&str>,
        n: usize,
        total: usize,
    ) {
        let (margin, right) = self.screen.precise_margins();
        let width = self.screen.width - margin - right;
        let limit = rules.and_then(|r| r.appendix).unwrap_or(total).max(1);
        let active = rules.and_then(|r| r.tabs.iter().rev().find(|(k, _)| *k <= n));
        let tiny = if self.screen.size == 11 { 6 } else { 5 };
        let script = if self.screen.size == 11 { 8 } else { 7 };
        let text = |s: &str, ink| format!(r#"\tex_caption_text("{s}",{})"#, rgb(ink));
        if let (Some(h), Some(r)) = (&self.head, rules) {
            if n <= limit && r.progress.is_some() {
                let links = r
                    .tabs
                    .iter()
                    .take_while(|(i, _)| *i <= limit)
                    .map(|v| {
                        text(
                            &v.1,
                            if Some(v) == active {
                                r.progress.as_ref().unwrap().ink
                            } else {
                                h.muted
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                if !links.is_empty() {
                    let _ = writeln!(
                        out,
                        r#"\tex_strip(0,{},40,"{face} {script}000 9500 {:.0} {:.0} left strip {:.0}")[{}]"#,
                        h.width.round() as usize,
                        h.x * 1000.,
                        h.y * 1000.,
                        1000. * (h.width - h.width.round()),
                        links.join(r"\hfill()")
                    );
                    out.push('\n');
                }
            }
        }
        let Some(foot) = &self.foot else { return };
        let (size, y, x, measure, align, body) = match foot {
            Foot::Section { baseline } => {
                let Some(info) = rules.and_then(|r| r.legend.as_ref()) else {
                    return;
                };
                let label = active.map_or(String::new(), |(_, s)| text(s, self.current));
                let serial = if n > limit {
                    format!("付録 {}", n - limit)
                } else {
                    format!("{n}/{limit}")
                };
                let body = format!(
                    r"{label}{}\hfill(){}",
                    text(info, self.ink),
                    text(&serial, self.ink)
                );
                (script, *baseline, margin, width, "left", body)
            }
            Foot::End { right, baseline } => {
                let Some(prefix) = footer else { return };
                let body = text(&format!("{prefix}{n}/{total}"), self.ink);
                (
                    tiny,
                    *baseline,
                    0.,
                    self.screen.width - right,
                    "right",
                    body,
                )
            }
            Foot::Text { prefix, baseline } => {
                let body = format!(
                    r"{}\hfill(){}",
                    text(prefix, self.ink),
                    text(&n.to_string(), self.ink)
                );
                (tiny, *baseline, margin, width, "left", body)
            }
        };
        // A strip ending on the right starts at x=0. Rounding its width
        // up can turn a fractional right edge into a negative left offset.
        let panel = if align == "right" {
            measure.floor()
        } else {
            measure.round()
        };
        let panel = (panel as usize).min(self.screen.width as usize - x as usize);
        let tail = measure - panel as f64;
        let (dx, dw) = if align == "right" {
            (x.fract() + tail, 0.)
        } else {
            (x.fract(), tail)
        };
        let _ = writeln!(
            trailer,
            r#"\tex_strip({},{},{},"{face} {size}000 9500 {:.0} {:.0} {align} strip {:.0}")[{body}]"#,
            x as usize,
            panel,
            self.screen.height as usize,
            dx * 1000.,
            y * 1000.,
            dw * 1000.
        );
        trailer.push('\n');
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
