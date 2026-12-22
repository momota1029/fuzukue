//! Beamer title rules and the optional section bar are vector objects.
//! Frame numbers count source frames, including all their reveal steps.
use super::{
    group,
    layout::points,
    option,
    theme::{color, plain_tag, Color},
};
use std::fmt::Write;

pub(super) struct Progress {
    pub(super) ink: Color,
    track: Color,
    height: usize,
}

pub(super) struct Rules {
    rule: Color,
    thickness: usize,
    pub(super) progress: Option<Progress>,
    pub(super) legend: Option<String>,
    pub(super) appendix: Option<usize>,
    pub(super) tabs: Vec<(usize, String)>,
    plain: Vec<usize>,
}

impl Rules {
    pub(super) fn read(source: &str) -> Option<Self> {
        let template = |name: &str| {
            group(
                source
                    .split_once(&format!("\\setbeamertemplate{{{name}}}"))?
                    .1,
            )
            .map(|v| v.0)
        };
        let title = template("frametitle")?;
        let (name, tail) = group(title.split_once(r"\textcolor")?.1)?;
        let rule = color(source, name)?;
        let line = group(tail)?.0.trim().strip_prefix(r"\rule{\linewidth}")?;
        let thickness = points(group(line)?.0)?;
        if !(0.05..=4.).contains(&thickness) {
            return None;
        }
        let progress = template("headline").and_then(|h| {
            let (before, _) = h.split_once(r"\insertframenumber/\mainframetotal*\paperwidth")?;
            let (base, fill) = before.rsplit_once(r"\fill[")?;
            let name = fill.split_once(']')?.0;
            let track = base.rsplit_once(r"\fill[")?.1.split_once(']')?.0;
            let height = points(before.split_once(r"(\paperwidth,")?.1.split_once(')')?.0)?;
            if !(0.1..=5.).contains(&height) {
                return None;
            }
            Some(Progress {
                ink: color(source, name)?,
                track: color(source, track).unwrap_or(rule),
                height: (height * 1000.).round() as usize,
            })
        });
        let legend = template("footline").and_then(|f| {
            let text = f
                .split_once(r"\insertsectionhead")?
                .1
                .split_once('}')?
                .0
                .replace(r"\quad ", "　")
                .replace(r"\quad", "　");
            plain_tag(&text).then_some(text)
        });
        Some(Self {
            rule,
            thickness: (thickness * 100.).round() as usize,
            progress,
            legend,
            appendix: None,
            tabs: vec![],
            plain: vec![],
        })
    }
    pub(super) fn observe(&mut self, n: usize, cmd: &str, t: &str) {
        match cmd {
            "section" => {
                if let Some((label, _)) = option(t).or_else(|| group(t)) {
                    if !label.is_empty() && plain_tag(label) && self.tabs.len() < 48 {
                        self.tabs.push((n + 1, label.to_owned()));
                    }
                }
            }
            "appendix" if self.appendix.is_none() => self.appendix = Some(n),
            "begin"
                if group(t).is_some_and(|(k, tail)| {
                    k == "frame"
                        && option(tail).is_some_and(|p| p.0.split(',').any(|s| s.trim() == "plain"))
                }) =>
            {
                self.plain.push(n + 1)
            }
            _ => {}
        }
    }
    // Keep the ratio as frame counts. A full-width bar reaches the
    // fractional edge of the PDF sheet, outside the integer text panel.
    pub(super) fn stripe(&self, total: usize) -> String {
        let Some(Progress {
            ink: [a, b, c],
            track: [r, g, d],
            height,
        }) = &self.progress
        else {
            return String::new();
        };
        let limit = self.appendix.unwrap_or(total).max(1);
        format!(
            r#" + (if progress > 0: " top {height} {r} {g} {d} progress " + progress.show + " {limit} {a} {b} {c}" else: "")"#
        )
    }
    pub(super) fn code(
        &self,
        total: usize,
        screen: super::paper::Screen,
        furniture: Option<&super::theme::furniture::Furniture>,
    ) -> String {
        let (margin, end) = screen.margins();
        let left = 100 * margin;
        let right = 100 * (screen.width as usize - end);
        let baseline = 100 * (screen.height as usize - 8);
        let [r, g, b] = self.rule;
        let mut code = format!(
            r#"if titled: fill(ink({r},{g},{b}),rect(pt(rx,ry-{}),pt(rx2,ry))) else: ()"#,
            self.thickness
        );
        let limit = self.appendix.unwrap_or(total).max(1);
        if let Some(Progress { ink: [a, c, d], .. }) = &self.progress {
            if furniture.is_none_or(|f| !f.navigate()) {
                let tabs = self
                    .tabs
                    .iter()
                    .take_while(|(i, _)| *i <= limit)
                    .collect::<Vec<_>>();
                let pitch = right.saturating_sub(left) / tabs.len().max(1);
                for (i, (_, title)) in tabs.into_iter().enumerate() {
                    if title.chars().count() * 720 > pitch {
                        continue;
                    }
                    let x = left + i * pitch + pitch / 2;
                    let _ = write!(
                        code,
                        r#"
        if progress > 0: text_at(align="center",size=710,ink=(if tag == "{title}": ink({a},{c},{d}) else: ink(134,151,171)),pt({x},730),"{title}") else: ()"#
                    );
                }
            }
        }
        if let Some(info) = self
            .legend
            .as_ref()
            .filter(|_| furniture.is_none_or(|f| !f.inline_footer()))
        {
            let _ = write!(
                code,
                r#"
        if serial == "": () else: text_at(align="start",size=700,ink=ink(82,101,116),pt({left},{baseline}),tag + "{info}")
        if serial == "": () else: text_at(align="end",size=700,ink=ink(82,101,116),pt({right},{baseline}),serial)"#
            );
        }
        code
    }
    pub(super) fn args(&self, n: usize, total: usize, titled: bool) -> String {
        let label = self
            .tabs
            .iter()
            .rev()
            .find(|p| p.0 <= n)
            .map_or("", |p| p.1.as_str());
        let limit = self.appendix.unwrap_or(total).max(1);
        let plain = self.plain.binary_search(&n).is_ok();
        let progress = if plain || n > limit { 0 } else { n };
        let serial = if plain {
            String::new()
        } else if n > limit {
            format!("付録 {}", n - limit)
        } else {
            format!("{n}/{limit}")
        };
        format!(r#","{label}",{progress},"{serial}",{titled}"#)
    }
}
