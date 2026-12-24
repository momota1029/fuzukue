//! Recognize the block/column structure of talkstyle frames. Keep arbitrary
//! overlays, nested columns, and custom environments in normal Beamer flow.
use super::*;

// A single inline TikZ node, anchored to its text baseline. Match only
// the small numbered badges. A scene or a positioned node must retain
// its coordinates and be handled by the regular drawing converter.
pub(super) fn badge<'a>(s: &'a str, source: &str) -> Option<(String, &'a str)> {
    let (anchor, tail) = option(s)?;
    let id = anchor
        .trim()
        .strip_prefix("baseline=(")?
        .strip_suffix(".base)")?;
    if !id.bytes().all(|b| b.is_ascii_alphanumeric()) || id.is_empty() {
        return None;
    }
    let (settings, rest) = option(tail.trim_start().strip_prefix(r"\node")?)?;
    let rest = rest.trim_start().strip_prefix(&format!("({id})"))?;
    let (label, end) = group(rest)?;
    let tail = end.trim_start().strip_prefix(';')?;
    if !(1..=3).contains(&label.len()) || !label.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let mut color = None;
    let mut ink = None;
    let mut ring = false;
    let mut circle = false;
    let mut small = false;
    for entry in settings.split(',').map(str::trim) {
        match entry {
            "circle" => circle = true,
            r"font=\fontsize{6}{6}\selectfont\bfseries" => small = true,
            "inner sep=1pt" => (),
            _ => {
                let (key, value) = entry.split_once('=')?;
                let c = theme::color(source, value)?;
                match key {
                    "draw" | "fill" if color.is_none() => {
                        color = Some(c);
                        ring = key == "draw";
                    }
                    "text" => ink = Some(c),
                    _ => return None,
                }
            }
        }
    }
    if !circle || !small {
        return None;
    }
    let [r, g, b] = color?;
    let mut spec = format!("fill=({r},{g},{b})");
    let [r, g, b] = ink?;
    if [r, g, b] != [255; 3] {
        spec.push_str(&format!(", ink=({r},{g},{b})"));
    }
    if ring {
        spec.push_str(", outline=true");
    }
    Some((format!(r#"\badge({spec}, "{label}")"#), tail))
}

impl Document {
    pub(super) fn talk_box<'a>(&mut self, tail: &'a str, depth: usize) -> Result<Option<&'a str>> {
        if !self.layout.theme.as_ref().is_some_and(|t| t.talk || t.flow) {
            return Ok(None);
        }
        let Some((title, rest)) = group(skip_option(tail)) else {
            return Ok(None);
        };
        let Some((body, after)) = environments::parts(rest, "tbox") else {
            return Ok(None);
        };
        self.emit_panel(title, body, false, depth)?;
        Ok(Some(after))
    }

    fn emit_panel(&mut self, title: &str, body: &str, small: bool, depth: usize) -> Result<()> {
        let literal = |s: &str| {
            s.trim()
                .trim_end_matches("pt")
                .parse::<f64>()
                .ok()
                .filter(|n| (4.0..=48.0).contains(n))
        };
        let (opts, text) = body
            .trim()
            .strip_prefix(r"\fontsize")
            .and_then(|t| {
                let (size, t) = group(t)?;
                let (lead, t) = group(t)?;
                let body = t.trim_start().strip_prefix(r"\selectfont")?.trim_start();
                let size = theme::native::number(literal(size)?);
                let lead = theme::native::number(literal(lead)?);
                Some((format!("(size={size}, lead={lead})"), body))
            })
            .unwrap_or_else(|| {
                (
                    if small {
                        "(small = true)".into()
                    } else {
                        String::new()
                    },
                    body.trim(),
                )
            });
        self.scopes.push(BTreeMap::new());
        let prior = self.body_face;
        self.paragraph();
        self.emit(format!(r"\tbox{opts}["));
        self.render_title(title, depth + 1)?;
        self.emit("]{");
        self.paragraph();
        self.render(text, depth + 1)?;
        if self.body_face != prior {
            self.set_body_face(prior);
        }
        self.restore_bindings();
        self.paragraph();
        self.emit("}");
        self.paragraph();
        Ok(())
    }

    // Keep a TeX assignment outside the next title. Otherwise the
    // standalone paragraph before the frame becomes a slide of its own.
    pub(super) fn place_running_title(&mut self, depth: usize) -> Result<()> {
        if let Some(label) = self.running_title.take() {
            self.paragraph();
            self.emit(r"\running_title[");
            self.render_title(&label, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        Ok(())
    }
}

enum Panel<'a> {
    Box {
        heading: &'a str,
        body: &'a str,
        small: bool,
    },
    Defined(&'a str),
}

struct Frame<'a> {
    subtitle: &'a str,
    recall: &'a str,
    panels: Vec<Panel<'a>>,
    right: Vec<Panel<'a>>,
    picture: Option<&'a str>,
    widths: Option<(f64, f64)>,
    aside: &'a str,
    after: Vec<Panel<'a>>,
    fill: bool,
    tail: &'a str,
    source: &'a str,
    closing: &'a str,
    followup: &'a str,
}

fn take<'a>(s: &mut &'a str, cmd: &str) -> Option<&'a str> {
    let (body, tail) = group(s.trim_start().strip_prefix(cmd)?)?;
    *s = tail.trim_start();
    Some(body)
}

fn group_body<'a>(s: &mut &'a str, begin: &str, end: &str) -> Option<&'a str> {
    let (body, tail) = s.trim_start().strip_prefix(begin)?.split_once(end)?;
    *s = tail.trim_start();
    Some(body.trim())
}

fn flowing(text: &str) -> bool {
    text.split(r"\begin{")
        .skip(1)
        .all(|t| t.starts_with("itemize}") || t.starts_with("enumerate}"))
}

fn blocks<'a>(
    text: &mut &'a str,
    definitions: &environments::Definitions,
) -> Option<Vec<Panel<'a>>> {
    let mut result = Vec::new();
    while let Some((env, rest)) = text.trim_start().strip_prefix(r"\begin").and_then(group) {
        if definitions.wraps_panel(env) {
            if result.len() >= 3 {
                return None;
            }
            let (_, after) = environments::parts(rest, env)?;
            result.push(Panel::Defined(&text[..text.len() - after.len()]));
            *text = after.trim_start();
            continue;
        }
        let Some(block) = group_body(text, r"\begin{tbox}", r"\end{tbox}") else {
            break;
        };
        let (heading, body) = group(skip_option(block))?;
        let small = matches!(command(body.trim()), Some(("small", _)));
        let body = match command(body.trim()) {
            Some(("small", s)) => s.trim_start(),
            _ => body.trim(),
        };
        if body.is_empty() || !flowing(body) || result.len() >= 3 {
            return None;
        }
        result.push(Panel::Box {
            heading,
            body,
            small,
        });
    }
    Some(result)
}

impl<'a> Frame<'a> {
    fn parse(mut text: &'a str, definitions: &environments::Definitions) -> Option<Self> {
        if text.contains(r"\pause")
            || text.contains(r"\item<")
            || text.contains(r"\only<")
            || text.contains(r"\uncover<")
            || text.contains(r"\end{frame}")
            || text.contains(r"\frametitle")
        {
            return None;
        }
        let subtitle = take(&mut text, r"\framesubtitle").unwrap_or("");
        let recall = take(&mut text, r"\recall").unwrap_or("");
        let mut widths = None;
        let mut aside = "";
        let mut picture = None;
        let mut right = vec![];
        let panels = if let Some(cols) = group_body(&mut text, r"\begin{columns}", r"\end{columns}")
        {
            let mut cols = skip_option(cols).trim();
            let left = group_body(&mut cols, r"\begin{column}", r"\end{column}")?;
            let other = group_body(&mut cols, r"\begin{column}", r"\end{column}")?;
            let (measure, mut body) = group(left)?;
            let (other, pic) = group(other)?;
            let ratio = |s: &str| s.trim().strip_suffix(r"\textwidth")?.parse::<f64>().ok();
            let l = ratio(measure)?;
            let r = ratio(other)?;
            if !(0.35..=0.72).contains(&l) || !(0.2..=1.01 - l).contains(&r) || !cols.is_empty() {
                return None;
            }
            let mut pic = pic.trim();
            if pic.starts_with(r"\begin{tikzpicture}")
                && pic.ends_with(r"\end{tikzpicture}")
                && pic.matches(r"\begin{tikzpicture}").count() == 1
            {
                picture = Some(pic);
            } else {
                right = blocks(&mut pic, definitions)?;
                if right.is_empty() && flowing(pic) && !pic.is_empty() {
                    aside = pic;
                } else if right.is_empty() || !pic.is_empty() {
                    return None;
                }
            }
            widths = Some((l, r));
            let left = blocks(&mut body, definitions)?;
            if left.is_empty() || !body.trim().is_empty() {
                return None;
            }
            left
        } else {
            blocks(&mut text, definitions)?
        };
        let end = [r"\srctag", r"\closing", r"\vfill"]
            .iter()
            .filter_map(|key| text.find(key))
            .min()
            .unwrap_or(text.len());
        let mut tail = text[..end].trim();
        let mut after = vec![];
        if let Some((intro, more)) = tail.split_once(r"\begin{tbox}") {
            let mut rest = tail[intro.len()..].trim();
            if more.is_empty() {
                return None;
            }
            after = blocks(&mut rest, definitions)?;
            if !rest.is_empty() {
                return None;
            }
            tail = intro.trim();
        }
        if !flowing(tail) || (!panels.is_empty() && tail.chars().count() > 370) {
            return None;
        }
        text = text[end..].trim();
        let source = take(&mut text, r"\srctag").unwrap_or("");
        let fill = text.starts_with(r"\vfill");
        text = text.strip_prefix(r"\vfill").unwrap_or(text).trim_start();
        let (closing, followup) = if let Some(t) = text.strip_prefix(r"\closing") {
            let (small, t) = option(t).unwrap_or(("", t));
            let (body, tail) = group(t)?;
            text = tail;
            (body, small)
        } else {
            ("", "")
        };
        if !text.trim().is_empty() || panels.is_empty() && tail.is_empty() {
            return None;
        }
        Some(Self {
            subtitle,
            recall,
            panels,
            right,
            picture,
            widths,
            aside,
            after,
            fill,
            tail,
            source,
            closing,
            followup,
        })
    }
}

impl Document {
    fn panel_stack(&mut self, panels: &[Panel<'_>], depth: usize) -> Result<()> {
        for p in panels {
            match p {
                Panel::Box {
                    heading,
                    body,
                    small,
                } => self.emit_panel(heading, body, *small, depth)?,
                Panel::Defined(source) => self.render(source, depth + 1)?,
            }
        }
        Ok(())
    }
    fn talk_prose(&mut self, text: &str, zone: &str, depth: usize) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        // A frame can set just its running heading. An empty prose
        // panel after the heading is consumed has no measurable row.
        if let Some(("talktag", t)) = command(text.trim_start()) {
            if group(t).is_some_and(|(_, rest)| rest.trim().is_empty()) {
                return self.render(text, depth + 1);
            }
        }
        let text = group(text)
            .filter(|(s, tail)| {
                tail.trim().is_empty()
                    && command(s.trim_start()).is_some_and(|(cmd, _)| {
                        matches!(cmd, "small" | "fontsize" | "scriptsize" | "footnotesize")
                    })
            })
            .map_or(text, |p| p.0.trim());
        let literal = |v: &str| {
            v.trim()
                .trim_end_matches("pt")
                .parse::<f64>()
                .ok()
                .filter(|v| (4.0..=36.).contains(v))
                .map(|v| (v * 1000.).round() as u32)
        };
        let (size, tail) = match command(text) {
            Some(("fontsize", s)) => {
                let dims = group(s).and_then(|(em, t)| {
                    let (pitch, t) = group(t)?;
                    let t = t.trim_start().strip_prefix(r"\selectfont")?;
                    Some(((literal(em)?, literal(pitch)?), t.trim_start()))
                });
                dims.unwrap_or(((10950, 13600), text))
            }
            Some(("footnotesize", s)) => ((9000, 11000), s),
            Some(("scriptsize", s)) => ((8000, 9500), s),
            Some(("small", s)) => ((10000, 12000), s),
            _ => ((10950, 13600), text),
        };
        use theme::native::number;
        let args = if size == (10950, 13600) {
            String::new()
        } else {
            format!(
                "(size = {}, lead = {})",
                number(f64::from(size.0) / 1000.),
                number(f64::from(size.1) / 1000.)
            )
        };
        self.paragraph();
        self.emit(format!(r"\{zone}{args}{{"));
        self.paragraph();
        self.render(tail, depth + 1)?;
        self.paragraph();
        self.emit("}");
        self.paragraph();
        Ok(())
    }
    pub(super) fn talk_panels(&mut self, text: &str, depth: usize) -> Result<bool> {
        use theme::native::number;
        let text = strip_comments(text);
        let Some(f) = Frame::parse(&text, &self.extensions) else {
            return Ok(false);
        };
        let picture = if let (Some(pic), Some((_, right))) = (f.picture, f.widths) {
            let source = &self.text[..self.preamble_end];
            let Some(drawing) = scene::drawing(
                pic,
                source,
                self.layout.theme.as_ref().unwrap().fg,
                &format!(r"\begin{{frame}}\begin{{columns}}\column{{{right:.4}\textwidth}}"),
                true,
                Some(13500.),
                None,
            ) else {
                return Ok(false);
            };
            Some(drawing)
        } else {
            None
        };
        self.paragraph();
        if !f.subtitle.is_empty() {
            self.emit(r"\framesubtitle[");
            self.render_title(f.subtitle, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        if !f.recall.is_empty() {
            self.emit(if self.text[..self.preamble_end].contains("[en]") {
                r#"\recall(label = "Recall")["#
            } else {
                r"\recall["
            });
            self.render_title(f.recall, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        if let Some((a, b)) = f.widths {
            self.emit(format!(r"\split_columns({}, {}){{", number(a), number(b)));
            self.paragraph();
            self.panel_stack(&f.panels, depth)?;
            self.emit("}{");
            self.paragraph();
            self.panel_stack(&f.right, depth)?;
            self.talk_prose(f.aside, "aside", depth)?;
            if let Some(pic) = picture {
                self.emit(r"\illustration{");
                self.paragraph();
                self.emit(pic);
                self.paragraph();
                self.emit("}");
                self.paragraph();
            }
            self.emit("}");
            self.paragraph();
        } else {
            self.panel_stack(&f.panels, depth)?;
        }
        self.talk_prose(f.tail, "prose", depth)?;
        self.panel_stack(&f.after, depth)?;
        if !f.source.is_empty() {
            self.emit(r"\srctag{");
            self.paragraph();
            self.render_source(f.source, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        if !f.closing.is_empty() || !f.followup.is_empty() {
            self.emit(if f.fill {
                r"\closing(fill = true){"
            } else {
                r"\closing{"
            });
            self.paragraph();
            self.render(f.closing, depth + 1)?;
            self.paragraph();
            if !f.followup.is_empty() {
                self.emit(r"\textcolor(154,168,182)[\fontsize(leading=12.0, 9.5)[");
                self.render_title(f.followup, depth + 1)?;
                self.emit("]]");
                self.paragraph();
            }
            self.emit("}");
            self.paragraph();
        }
        Ok(true)
    }
}
