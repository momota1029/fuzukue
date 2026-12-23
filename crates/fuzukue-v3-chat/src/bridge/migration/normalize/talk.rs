//! Recognize the block/column structure of talkstyle frames. Keep arbitrary
//! overlays, nested columns, and custom environments in normal Beamer flow.
use super::*;

struct Panel<'a> {
    heading: &'a str,
    body: &'a str,
    small: bool,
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

fn blocks<'a>(text: &mut &'a str) -> Option<Vec<Panel<'a>>> {
    let mut result = Vec::new();
    while let Some(block) = group_body(text, r"\begin{tbox}", r"\end{tbox}") {
        let (heading, body) = group(skip_option(block))?;
        let small = matches!(command(body.trim()), Some(("small", _)));
        let body = match command(body.trim()) {
            Some(("small", s)) => s.trim_start(),
            _ => body.trim(),
        };
        if body.is_empty() || !flowing(body) || result.len() >= 3 {
            return None;
        }
        result.push(Panel {
            heading,
            body,
            small,
        });
    }
    Some(result)
}

impl<'a> Frame<'a> {
    fn parse(mut text: &'a str) -> Option<Self> {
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
                right = blocks(&mut pic)?;
                if right.is_empty() && flowing(pic) && !pic.is_empty() {
                    aside = pic;
                } else if right.is_empty() || !pic.is_empty() {
                    return None;
                }
            }
            widths = Some((l, r));
            let left = blocks(&mut body)?;
            if left.is_empty() || !body.trim().is_empty() {
                return None;
            }
            left
        } else {
            blocks(&mut text)?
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
            after = blocks(&mut rest)?;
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
        let closing = take(&mut text, r"\closing").unwrap_or("");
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
        })
    }
}

impl Document {
    fn panel_stack(&mut self, panels: &[Panel<'_>], depth: usize) -> Result<()> {
        for p in panels {
            self.paragraph();
            self.emit(if p.small {
                r"\tbox(small = true)["
            } else {
                r"\tbox["
            });
            self.render_title(p.heading, depth + 1)?;
            self.emit("]{");
            self.paragraph();
            self.render(p.body, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        Ok(())
    }
    fn talk_prose(&mut self, text: &str, zone: &str, depth: usize) -> Result<()> {
        if text.is_empty() {
            return Ok(());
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
        let Some(f) = Frame::parse(&text) else {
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
            self.render(f.source, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        if !f.closing.is_empty() {
            self.emit(if f.fill {
                r"\closing(fill = true){"
            } else {
                r"\closing{"
            });
            self.paragraph();
            self.render(f.closing, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        Ok(true)
    }
}
