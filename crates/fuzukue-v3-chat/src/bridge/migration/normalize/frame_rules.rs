//! Beamer title rules and the optional section bar are vector objects.
//! Frame numbers count source frames, including all their reveal steps.
use super::{
    group,
    layout::points,
    option,
    theme::{color, plain_tag, Color},
};

pub(super) struct Progress {
    pub(super) ink: Color,
    pub(super) track: Color,
    pub(super) height: usize,
}

pub(super) struct Rules {
    pub(super) rule: Color,
    pub(super) thickness: usize,
    pub(super) progress: Option<Progress>,
    pub(super) legend: Option<String>,
    pub(super) appendix: Option<usize>,
    pub(super) tabs: Vec<(usize, String)>,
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
            _ => {}
        }
    }
}
