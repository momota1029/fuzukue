//! Literal Beamer palettes. On dark slides the background panel precedes
//! the title so that the compositor paints the title above the rectangle.
mod bars;
pub(super) mod furniture;
mod typography;
use super::{finish::Change, group, paper::Screen};

pub(super) type Color = [u8; 3];

pub(super) fn color(preamble: &str, name: &str) -> Option<Color> {
    let (name, weight) = name.trim().split_once('!').unwrap_or((name.trim(), "100"));
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || name.is_empty() {
        return None;
    }
    let (weight, other) = weight.split_once('!').unwrap_or((weight, "white"));
    if other.contains('!') {
        return None;
    }
    let weight = weight.parse::<u16>().ok()?.min(100);
    let rgb = match name {
        _ if preamble.contains(&format!("\\definecolor{{{name}}}")) => defined(preamble, name)?,

        "black" => [0; 3],
        "white" => [255; 3],
        "blue" => [0, 0, 255],
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "yellow" => [255, 255, 0],
        "gray" => [128; 3],
        "lightgray" => [191; 3],
        "darkgray" => [64; 3],
        "cyan" => [0, 255, 255],
        "magenta" => [255, 0, 255],
        _ if preamble.contains("talkstyle}")
            && !preamble.contains(&format!("\\definecolor{{{name}}}")) =>
        {
            talk_color(name)?
        }
        _ => return None,
    };
    if other == "white" {
        return Some(rgb.map(|c| (255 - (255 - c as u16) * weight / 100) as u8));
    }
    let bg = color(preamble, other)?;
    Some(std::array::from_fn(|i| {
        ((u16::from(rgb[i]) * weight + u16::from(bg[i]) * (100 - weight) + 50) / 100) as u8
    }))
}

fn defined(preamble: &str, name: &str) -> Option<Color> {
    let (_, s) = preamble.split_once(&format!("\\definecolor{{{name}}}"))?;
    let (model, t) = group(s)?;
    let value = group(t)?.0.trim();
    Some(match model {
        "HTML" if value.len() == 6 && value.is_ascii() => [
            u8::from_str_radix(&value[..2], 16).ok()?,
            u8::from_str_radix(&value[2..4], 16).ok()?,
            u8::from_str_radix(&value[4..], 16).ok()?,
        ],
        "RGB" => value
            .split(',')
            .map(|s| s.trim().parse::<u8>())
            .collect::<Result<Vec<_>, _>>()
            .ok()?
            .try_into()
            .ok()?,
        _ => return None,
    })
}
// Default talkstyle palette. Explicit color definitions take priority.
fn talk_color(name: &str) -> Option<Color> {
    Some(match name {
        "tsbg" => [14, 27, 42],
        "tspanel" => [35, 56, 77],
        "tsteal" => [92, 203, 192],
        "tsamber" => [232, 163, 61],
        "tstext" => [236, 241, 244],
        "tsgrey" => [154, 168, 182],
        "tstrack" => [52, 70, 90],
        "tscodebg" => [20, 40, 59],
        "tsfwd" => [232, 112, 122],
        _ => return None,
    })
}
pub(super) fn rgb([r, g, b]: Color) -> String {
    format!("rgb {{red:{r},green:{g},blue:{b}}}")
}

pub(super) struct Theme {
    screen: Screen,
    pub fg: Color,
    style: Option<typography::Style>,
    bg: Color,
    accent: Color,
    labels: [Color; 2],
    footer: Option<String>,
    block_inks: [Color; 3],
    rounded: [Option<(Color, Color)>; 3],
    pub(super) talk: bool,
    pub(super) appendix: Option<usize>,
    restart: bool,
    override_total: Option<usize>,
    pub(super) plain: std::collections::BTreeSet<usize>,
    pub(super) rules: Option<super::frame_rules::Rules>,
    tabs: Vec<(String, String)>,
    tags: std::collections::BTreeMap<usize, String>,
}
pub(super) fn plain_tag(text: &str) -> bool {
    text.chars().count() <= 34
        && !text.contains(['\\', '"', '{', '}', '$'])
        && !text.chars().any(char::is_control)
}

impl Theme {
    pub fn read(source: &str, screen: Screen) -> Option<Self> {
        let setting = |name: &str, key: &str| {
            let (_, tail) = source.split_once(&format!("\\setbeamercolor{{{name}}}"))?;
            let (args, _) = group(tail)?;
            let (_, v) = args
                .split(',')
                .filter_map(|s| s.split_once('='))
                .find(|p| p.0.trim() == key)?;
            color(source, v)
        };
        let talk = source.contains("talkstyle}");
        let palette = |k| if talk { color(source, k) } else { None };
        let fg = setting("normal text", "fg").or_else(|| palette("tstext"))?;
        let bg = setting("normal text", "bg").or_else(|| palette("tsbg"))?;
        let rules = super::frame_rules::Rules::read(source).filter(|_| !talk);
        if rules.is_none()
            && fg.iter().map(|&c| c as u16).sum::<u16>()
                <= bg.iter().map(|&c| c as u16).sum::<u16>()
        {
            return None;
        }
        let accent = rules
            .as_ref()
            .and_then(|_| setting("frametitle", "fg"))
            .or_else(|| setting("structure", "fg"))
            .or_else(|| palette("tsteal"))
            .unwrap_or(fg);
        let footer = source
            .split_once(r"\setbeamertemplate{footline}")
            .and_then(|p| group(p.1))
            .and_then(|p| {
                p.0.split_once(r"\insertframenumber/\inserttotalframenumber")
            })
            .map(|p| {
                p.0.rsplit('}')
                    .next()
                    .unwrap_or("")
                    .replace(r"\quad ", "　")
                    .replace(r"\quad", "　")
            })
            .filter(|s| {
                s.chars().count() <= 75
                    && !s.contains(['\\', '"', '{', '}', '$'])
                    && !s.chars().any(char::is_control)
            });
        let footer = footer.or_else(|| {
            let (_, tail) = source.split_once(r"\renewcommand{\talkfooter}")?;
            let (text, _) = group(tail)?;
            (talk && plain_tag(text)).then(|| format!("{text}　"))
        });
        let mut tabs = Vec::new();
        if let Some((mut list, _)) = source
            .split_once(r"\renewcommand{\talktabs}")
            .and_then(|p| group(p.1))
            .filter(|_| talk)
        {
            while let Some((id, rest)) = list.trim_start().strip_prefix(r"\tab").and_then(group) {
                let Some((title, rest)) = group(rest) else {
                    break;
                };
                if tabs.len() >= 14 || !plain_tag(title) || !plain_tag(id) {
                    break;
                }
                tabs.push((id.to_owned(), title.to_owned()));
                list = rest;
            }
        }
        let item = setting("item", "fg")
            .or_else(|| setting("local structure", "fg"))
            .or_else(|| setting("structure", "fg"))
            .unwrap_or([51, 51, 179]);
        Some(Self {
            screen,
            talk,
            labels: [
                setting("itemize item", "fg").unwrap_or(item),
                setting("enumerate item", "fg").unwrap_or(item),
            ],
            style: if talk {
                None
            } else {
                typography::Style::read(source, screen, fg, accent, rules.is_some())
            },
            appendix: None,
            restart: source.contains("appendixnumberbeamer"),
            override_total: source
                .split_once(r"\renewcommand{\talktotal}")
                .and_then(|(_, t)| group(t))
                .and_then(|(v, _)| v.trim().parse().ok())
                .filter(|n| *n > 0),
            plain: Default::default(),
            rules,
            tabs,
            fg,
            bg,
            accent,
            footer,
            rounded: ["", " alerted", " example"].map(|suffix| {
                if !source.contains(r"\setbeamertemplate{blocks}[rounded]") {
                    return None;
                }
                let top = setting(&format!("block title{suffix}"), "bg")
                    .or_else(|| setting("block title", "bg"))?;
                let bottom = setting(&format!("block body{suffix}"), "bg")
                    .or_else(|| setting("block body", "bg"))
                    .unwrap_or(bg);
                Some((top, bottom))
            }),
            block_inks: [
                setting("block title", "fg").unwrap_or(accent),
                setting("block title alerted", "fg")
                    .or_else(|| setting("alerted text", "fg"))
                    .unwrap_or([255, 0, 0]),
                setting("block title example", "fg")
                    .or_else(|| setting("example text", "fg"))
                    .unwrap_or([0, 128, 0]),
            ],
            tags: Default::default(),
        })
    }
    fn block_index(kind: &str) -> usize {
        match kind {
            "alertblock" => 1,
            "exampleblock" => 2,
            _ => 0,
        }
    }
    pub(super) fn block_title(&self, kind: &str) -> Color {
        self.block_inks[Self::block_index(kind)]
    }
    pub(super) fn block_marker(&self, kind: &str, side: char) -> String {
        if let (Some(style), Some(([r, g, b], [x, y, z]))) =
            (&self.style, self.rounded[Self::block_index(kind)])
        {
            let (left, width) = style.block_measure();
            return format!(
                r#"\tex_align("{} {r} {g} {b} {x} {y} {z} {left} {width}")"#,
                side.to_ascii_uppercase()
            );
        }
        format!(r#"\tex_align("{side}")"#)
    }
    pub(super) fn precise(&self) -> bool {
        self.style.is_some()
    }
    pub(super) fn subtitle(&mut self, n: usize) -> Option<String> {
        if self.plain.contains(&n) {
            return None;
        }
        self.style.as_mut()?.subtitle(n)
    }
    pub(super) fn parskip(&self) -> i32 {
        self.style.as_ref().map_or(0, |s| s.parskip)
    }
    pub(super) fn body(&self, n: usize, titled: bool, align: char) -> Option<String> {
        Some(
            self.style
                .as_ref()?
                .body(n, titled, self.plain.contains(&n), align),
        )
    }
    pub(super) fn observe(&mut self, n: usize, cmd: &str, tail: &str) {
        if let Some(rules) = &mut self.rules {
            rules.observe(n, cmd, tail);
        }
        if let Some(style) = &mut self.style {
            style.observe(n, cmd, tail);
        }
    }
    pub fn tag(&mut self, number: usize, label: &str) -> bool {
        if !plain_tag(label) {
            return false;
        }
        self.tags.insert(number, label.to_owned());
        true
    }
    pub fn helpers(&self, helper: &mut String, total: usize) {
        if self.talk {
            use std::fmt::Write;
            let tabs = self
                .tabs
                .iter()
                .map(|(id, name)| format!(r#"("{id}","{name}")"#))
                .collect::<Vec<_>>()
                .join(",");
            writeln!(helper, "my tex_tabs: list (str,str) = [{tabs}]").unwrap();
            writeln!(
                helper,
                r#"my tex_footer = "{}""#,
                self.footer.as_deref().unwrap_or("").trim_end()
            )
            .unwrap();
            helper.push_str(include_str!("talk_header.yu"));
            helper.push('\n');
            return;
        }
        if let Some(style) = &self.style {
            style.helpers(helper, self.labels);
        } else {
            helper.push_str(&format!("my tex_banner(d: _ -> [typography] phrase) = color(with_size(d(paper {{site:\"\",}}),12), {})\n",rgb(self.accent)));
        }
        let regular = usize::from(self.style.is_none());
        let [r, g, b] = self.bg;
        let [a, c, d] = self.accent;
        // Ordinary panels use integral points. Only the page layer and
        // progress stripe extend to the fractional outer edges.
        let (w, h) = (self.screen.width as usize, self.screen.height as usize);
        let (wall_w, wall_h) = ((w - 1) * 100, (h - 1) * 100);
        let (foot_x, foot_y) = (w * 100 - 1600, h * 100 - 750);
        let stripe = if let Some(rules) = &self.rules {
            rules.stripe(total)
        } else if let Some(bars) = self.style.as_ref().and_then(|s| s.bars.as_ref()) {
            bars.stripe()
        } else {
            String::new()
        };
        let (argument, tag) = if let Some(rules) = &self.rules {
            helper.push_str(
                r#"my tex_push(gap:int,d: _ -> [typography] rows) = {
    my content = fragment d
    my $done = false
    my $out: list span = []
    for p in content.items:
        if not $done and (p.kind == "paragraph" or p.kind == "display" or p.kind == "drawing"):
            my font = change p.font {paragraph:para {align:"left",indent:0,before:gap},}
            &out = $out + [span {font:font,kind:p.kind,content:p.content,target:p.target}]
            &done = true
        else: &out = $out + [p]
    rows {items:$out,}
}
"#,
            );
            (
                ", tag:str,progress:int,serial:str,titled:bool,rx:int,rx2:int,ry:int",
                rules.code(
                    total,
                    self.screen,
                    self.style.as_ref().map(|s| &s.furniture),
                ),
            )
        } else if let Some(code) = self.style.as_ref().and_then(|s| s.bar_code()) {
            (",phase:int", code)
        } else if self.tags.is_empty() {
            ("", String::new())
        } else {
            (
                ", tag: str",
                format!(
                    r#"if tag == "": () else: text_at(align="start",size=520,ink=ink({a},{c},{d}),pt(1600,{foot_y}),tag)"#
                ),
            )
        };
        let footer=self.footer.as_ref().filter(|_|self.style.as_ref().is_none_or(|s|!s.furniture.inline_footer())).map_or(String::new(),|text|format!(r#"text_at(align="end",size=475,ink=ink({a},{c},{d}),pt({foot_x},{foot_y}),"{text}" + n.show + "/{total}")"#));
        let body = if self.precise() {
            "tex_clean(fragment d)"
        } else {
            "fragment d"
        };
        // The template indents the first statement. Keep subsequent drawing
        // commands at the same depth in indentation-sensitive Yulang.
        let tag = tag.trim();
        helper.push_str(&format!(r#"my slide_body(d: _ -> [typography] rows) = color(with_family({body}, faces(heavy=1,{regular})), {})
my tex_background(n: int{argument}) =
    my wall = drawing({wall_w},{wall_h},{{
        fill(ink({r},{g},{b}),rect(pt(0,{wall_h}-1),pt(1,{wall_h})))
        {tag}
        {footer}
    }})
    my elements = with_size(place(x=0,y=0,width={w},height={h},wrap=false,'{{\wall;}}),10)
    rows {{items:[span {{font:standard,kind:"statement-end",content:"",target:cite "layout" ("slide-fill {r} {g} {b}"{stripe})}}] + elements.items,}}
"#,rgb(self.fg)));
    }
    pub fn frame(
        &self,
        head: &str,
        start: usize,
        end: usize,
        (number, total): (usize, usize),
        (left, right): (usize, usize),
        changes: &mut Vec<Change>,
        trailers: &mut Vec<Change>,
    ) {
        let Some(title) = head.strip_prefix(r"\slide[") else {
            return;
        };
        if self.talk {
            let label = self
                .tags
                .range(..=number)
                .next_back()
                .map_or("", |(_, s)| s.as_str());
            let section = label.split_whitespace().next().unwrap_or("");
            let main = self.appendix.filter(|_| self.restart).unwrap_or(total);
            let appendix = number > main;
            let serial = if appendix { number - main } else { number };
            let count = self.override_total.unwrap_or(main).max(1);
            let progress = 2551.1811 + 44787.4016 * serial.min(count) as f64 / count as f64;
            let plain = self.plain.contains(&number);
            let mut opening=format!("]{{\n\n\\tex_background({serial},\"{label}\",\"{section}\",{progress:.3},{appendix},{plain})\n\n\\slide_body{{\n\n");
            let at = start - 3 - title.len();
            if title.is_empty() {
                changes.push(Change {
                    start: at,
                    end: start,
                    insert: opening,
                });
            } else {
                let baseline = if appendix { 42761 } else { 44255 };
                opening.push_str(&format!("\\place(x=25,y=27,width=448,height=37,wrap=false){{\n\n\\tex_face(\"bold 15000 18000 512 {baseline}\"){{\n\n\\tex_banner["));
                changes.push(Change {
                    start: at,
                    end: at,
                    insert: opening,
                });
                changes.push(Change {
                    start: start - 3,
                    end: start,
                    insert: "]\n\n}\n\n}\n\n".into(),
                });
            }
            changes.push(Change {
                start: end,
                end,
                insert: "\n}\n".into(),
            });
            return;
        }
        let tag = if let Some(rules) = &self.rules {
            let (x, x2, y) = self.style.as_ref().map_or_else(
                || {
                    let (l, r) = self.screen.precise_margins();
                    (
                        (l * 100.).round() as usize,
                        ((self.screen.width - r) * 100.).round() as usize,
                        4620,
                    )
                },
                |s| s.rule_position(number),
            );
            format!(
                "{},{x},{x2},{y}",
                rules.args(number, total, !title.is_empty())
            )
        } else if let Some(args) = self
            .style
            .as_ref()
            .and_then(|s| s.bar_args(number, total, self.plain.contains(&number)))
        {
            args
        } else if self.tags.is_empty() {
            String::new()
        } else {
            let label = self
                .tags
                .range(..=number)
                .next_back()
                .map_or("", |(_, text)| text);
            format!(",\"{label}\"")
        };
        let mut opening = format!("]{{\n\n\\tex_background({number}{tag})\n\n");
        let mut trailer = String::from("\n}\n\n");
        if let Some(style) = self
            .style
            .as_ref()
            .filter(|_| !self.plain.contains(&number))
        {
            style.furniture.place(
                &mut opening,
                &mut trailer,
                style.face(false),
                self.rules.as_ref(),
                self.footer.as_deref(),
                number,
                total,
            );
        }
        opening.push_str("\\slide_body{\n\n");
        let at = start - 3 - title.len();
        if title.is_empty() {
            changes.push(Change {
                start: at,
                end: start,
                insert: opening,
            });
        } else if let Some(style) = &self.style {
            let (heading, closing) = style.heading(number);
            opening.push_str(&heading);
            changes.push(Change {
                start: at,
                end: at,
                insert: opening,
            });
            changes.push(Change {
                start: start - 3,
                end: start,
                insert: closing.into(),
            });
        } else {
            let page = self.screen.width as usize;
            let (left, right) = if left + right < page {
                (left, right)
            } else {
                (28, 28)
            };
            let width = page - left - right;
            let y = if self.rules.is_some() { 19 } else { 5 };
            opening.push_str(&format!(
                "\\place(x={left},y={y},width={width},height=30,wrap=false){{\n\n\\tex_banner["
            ));
            changes.push(Change {
                start: at,
                end: at,
                insert: opening,
            });
            changes.push(Change {
                start: start - 3,
                end: start,
                insert: "]\n\n}\n\n".into(),
            });
        }
        trailers.push(Change {
            start: end,
            end,
            insert: trailer,
        });
    }
}

#[test]
fn phase_bar_commands_are_siblings_in_the_generated_drawing() {
    let input = include_str!("../../../../tests/beamer-phases.tex");
    let theme = Theme::read(input, Screen::read(input)).unwrap();
    let mut source = String::new();
    theme.helpers(&mut source, 3);
    let (_, wall) = source.split_once("my wall = drawing").unwrap();
    let (body, _) = wall.split_once("})").unwrap();
    let mut lines = body.lines().skip(1).filter(|s| !s.trim().is_empty());
    let base = lines.next().unwrap();
    let indent = base.len() - base.trim_start().len();
    for _ in 0..2 {
        let line = lines.next().unwrap();
        assert!(line.trim_start().starts_with("if phase > 0:"));
        assert_eq!(line.len() - line.trim_start().len(), indent);
    }
}
