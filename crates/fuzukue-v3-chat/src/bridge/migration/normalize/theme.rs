//! Literal Beamer palettes. On dark slides the background panel precedes
//! the title so that the compositor paints the title above the rectangle.
mod bars;
pub(super) mod furniture;
pub(super) mod native;
mod typography;
use super::{group, paper::Screen};

pub(super) fn stock_sans_math(preamble: &str) -> bool {
    typography::alphabet(preamble) == typography::Alphabet::Sans
}

// xeCJK also sees the first glyph through a change of weight or ink.
// Do not swallow a space before Latin text, a formula or a blank line.
pub(super) fn starts_japanese(mut s: &str) -> bool {
    for _ in 0..16 {
        if let Some(body) = s.strip_prefix('{') {
            s = body;
            continue;
        }
        let Some((name, tail)) = super::command(s) else {
            return s.starts_with(super::jsclasses::japanese);
        };
        let rest = tail.trim_start_matches([' ', '\t']);
        s = match name {
            "textbf" | "textit" | "textsf" | "textrm" | "textnormal" | "emph" | "textup"
            | "underline" | "mbox" | "bfseries" | "itshape" | "normalfont" => rest,
            "textcolor" | "color" => match group(rest) {
                Some((_, t)) => t.trim_start_matches([' ', '\t']),
                None => return false,
            },
            _ => return false,
        };
    }
    false
}

pub(super) type Color = [u8; 3];

/// Standard outer-theme settings also apply to a document with no
/// custom template. Respect the last assignment to each named element.
fn declarations<'a>(
    source: &'a str,
    command: &'a str,
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
    source.split(command).skip(1).filter_map(move |s| {
        let (key, tail) = group(s.trim_start().trim_start_matches('*'))?;
        (key.trim() == name).then_some(tail.trim_start())
    })
}
pub(super) fn choice<'a>(source: &'a str, name: &'a str) -> Option<&'a str> {
    declarations(source, r"\setbeamertemplate", name)
        .last()
        .and_then(super::option)
        .map(|(value, _)| value.trim())
}
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct StockTitle {
    pub bold: bool,
    pub seagull: bool,
    pub bullet: bool,
    pub color: Option<Color>,
    pub continuation: Option<&'static str>,
}
impl StockTitle {
    pub(super) fn read(source: &str) -> Self {
        let setting = |command, name, key| {
            declarations(source, command, name)
                .filter_map(group)
                .flat_map(|(args, _)| args.split(','))
                .filter_map(|arg| arg.split_once('='))
                .filter_map(|(k, v)| (k.trim() == key).then_some(v.trim()))
                .last()
        };
        let bold = setting(r"\setbeamerfont", "frametitle", "series") == Some(r"\bfseries");
        let ink = |name| setting(r"\setbeamercolor", name, "fg").and_then(|v| color(source, v));
        let seagull = source
            .split(r"\usecolortheme")
            .skip(1)
            .any(|t| group(super::skip_option(t)).is_some_and(|(s, _)| s.trim() == "seagull"));
        let color = ink("frametitle").or_else(|| ink("structure"));
        let bullet = declarations(source, r"\setbeamertemplate", "itemize item")
            .last()
            .and_then(group)
            .is_some_and(|(v, _)| matches!(v.trim(), r"$\bullet$" | r"\textbullet" | "•"));
        let continuation = declarations(source, r"\setbeamertemplate", "frametitle continuation")
            .last()
            .and_then(|s| match super::option(s) {
                Some(("from second", _)) => Some("from second"),
                None if group(s).is_some_and(|(v, _)| v.trim().is_empty()) => Some("none"),
                _ => None,
            });
        Self {
            bold,
            seagull,
            bullet,
            color,
            continuation,
        }
    }
}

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
        "brown" => [191, 128, 64],
        "lime" => [191, 255, 0],
        "olive" => [128, 128, 0],
        "orange" => [255, 128, 0],
        "pink" => [255, 191, 191],
        "purple" => [191, 0, 64],
        "teal" => [0, 128, 128],
        "violet" => [128, 0, 128],
        _ if preamble.contains("talkstyle}")
            && !preamble.contains(&format!("\\definecolor{{{name}}}")) =>
        {
            talk_color(name)?
        }
        _ => return None,
    };
    if other == "white" {
        return Some(rgb.map(|c| (255 - ((255 - c as u16) * weight + 50) / 100) as u8));
    }
    let bg = color(preamble, other)?;
    Some(std::array::from_fn(|i| {
        ((u16::from(rgb[i]) * weight + u16::from(bg[i]) * (100 - weight) + 50) / 100) as u8
    }))
}

fn defined(preamble: &str, name: &str) -> Option<Color> {
    let (_, s) = preamble.split_once(&format!("\\definecolor{{{name}}}"))?;
    let (model, t) = group(s)?;
    explicit(model, group(t)?.0)
}

pub(super) fn color_argument<'a>(
    preamble: &str,
    input: &'a str,
) -> Option<(Option<Color>, &'a str)> {
    if let Some((model, tail)) = super::option(input) {
        let (value, after) = group(tail)?;
        Some((explicit(model, value), after))
    } else {
        let (name, after) = group(input)?;
        Some((color(preamble, name), after))
    }
}

pub(super) fn explicit(model: &str, value: &str) -> Option<Color> {
    let value = value.trim();
    let channel = |raw: &str| {
        let v = raw.trim().parse::<f64>().ok()?;
        (0.0..=1.0).contains(&v).then(|| (v * 255.).round() as u8)
    };
    Some(match model.trim() {
        "gray" => [channel(value)?; 3],
        "rgb" => {
            let mut values = value.split(',');
            let color = [
                channel(values.next()?)?,
                channel(values.next()?)?,
                channel(values.next()?)?,
            ];
            if values.next().is_some() {
                return None;
            }
            color
        }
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
struct BlockColors {
    upper: Color,
    lower: Color,
    rounded: bool,
    normal: bool,
    bold: bool,
}
pub(super) struct Theme {
    screen: Screen,
    pub fg: Color,
    style: Option<typography::Style>,
    pub(super) join_cjk: bool,
    bg: Color,
    accent: Color,
    labels: [Color; 2],
    footer: Option<String>,
    block_inks: [Color; 3],
    block_colors: [Option<BlockColors>; 3],
    pub(super) talk: bool,
    pub(super) flow: bool,
    pub(super) appendix: Option<usize>,
    restart: bool,
    override_total: Option<usize>,
    pub(super) plain: std::collections::BTreeSet<usize>,
    pub(super) rules: Option<super::frame_rules::Rules>,
    tabs: Vec<(String, String)>,
    tags: std::collections::BTreeMap<usize, String>,
}
pub(super) fn plain_tag(text: &str) -> bool {
    plain_literal(text, 34)
}
fn plain_literal(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit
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
        let flow = !talk
            && source.contains("flowstyle}")
            && source.contains(r"\newcommand{\flowbox}")
            && source.contains(r"\newcommand{\flowarrow}");
        let palette = |k| if talk { color(source, k) } else { None };
        let canvas = setting("background canvas", "bg");
        // A custom canvas need not redeclare Beamer's black normal text.
        let fg = setting("normal text", "fg")
            .or_else(|| palette("tstext"))
            .or_else(|| {
                (canvas.is_some() && source.contains(r"\setbeamertemplate{frametitle}"))
                    .then_some([0; 3])
            })?;
        let bg = canvas
            .or_else(|| setting("normal text", "bg"))
            .or_else(|| palette("tsbg"))?;
        let rules = super::frame_rules::Rules::read(source).filter(|_| !talk);
        let custom = canvas.is_some()
            && !flow
            && !talk
            && source.contains(r"\setbeamertemplate{frametitle}");
        let accent = (custom || rules.is_some())
            .then(|| setting("frametitle", "fg"))
            .flatten()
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
        let style = if talk || flow {
            None
        } else {
            typography::Style::read(source, screen, fg, accent, rules.is_some())
        };
        if !flow
            && rules.is_none()
            && !(custom && style.is_some())
            && fg.iter().map(|&c| c as u16).sum::<u16>()
                <= bg.iter().map(|&c| c as u16).sum::<u16>()
        {
            return None;
        }
        Some(Self {
            screen,
            talk,
            flow,
            labels: [
                setting("itemize item", "fg").unwrap_or(item),
                setting("enumerate item", "fg").unwrap_or(item),
            ],
            style,
            join_cjk: source.contains("xeCJK") && !source.contains("CJKspace"),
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
            block_colors: ["", " alerted", " example"].map(|suffix| {
                let rounded = source.contains(r"\setbeamertemplate{blocks}[rounded]");
                let upper = setting(&format!("block title{suffix}"), "bg")
                    .or_else(|| setting("block title", "bg"))?;
                let lower = setting(&format!("block body{suffix}"), "bg")
                    .or_else(|| setting("block body", "bg"))
                    .or_else(|| rounded.then_some(bg))?;
                let title_font = |suffix: &str| {
                    let (_, t) =
                        source.rsplit_once(&format!(r"\setbeamerfont{{block title{suffix}}}"))?;
                    group(t).map(|(font, _)| font)
                };
                let font = title_font(suffix).or_else(|| title_font("")).unwrap_or("");
                let has = |key: &str, value: &str| {
                    font.split(',').any(|s| {
                        s.split_once('=')
                            .is_some_and(|(k, v)| k.trim() == key && v.trim() == value)
                    })
                };
                Some(BlockColors {
                    upper,
                    lower,
                    rounded,
                    normal: has("size", r"\normalsize"),
                    bold: has("series", r"\bfseries"),
                })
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
    pub(super) fn block_style(&self, kind: &str) -> String {
        let idx = Self::block_index(kind);
        let label = native::ink(self.block_inks[idx]);
        if let Some(colors) = &self.block_colors[idx] {
            let top = native::ink(colors.upper);
            let fill = native::ink(colors.lower);
            if colors.rounded {
                return format!("rounded_block({label}, {top}, {fill})");
            }
            let size = if colors.normal { "normal = true, " } else { "" };
            let weight = if colors.bold { "bold = true, " } else { "" };
            format!("color_block({size}{weight}{label}, {top}, {fill})")
        } else {
            format!("plain_block({label})")
        }
    }
    pub(super) fn ipa(&self) -> bool {
        self.style.as_ref().is_some_and(|style| style.ipa)
    }
    pub(super) fn precise(&self) -> bool {
        self.style.is_some()
    }
    pub(super) fn subtitle(&mut self, n: usize) -> Option<String> {
        if self.plain.contains(&n) {
            return None;
        }
        let subtitle = self.style.as_mut()?.subtitle.as_mut()?;
        subtitle.frames.insert(n).then(|| r"\framesubtitle[".into())
    }
    pub(super) fn parskip(&self) -> i32 {
        self.style.as_ref().map_or(0, |s| s.parskip)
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
}

#[test]
fn phases_are_declared_once_and_count_frames_after_edits() {
    let input = include_str!("../../../../tests/beamer-phases.tex");
    let page = Screen::read(input);
    let mut theme = Theme::read(input, page).unwrap();
    theme.observe(0, "section", "{春}");
    theme.observe(2, "section", "{夏}");
    let mut changes = Vec::new();
    assert!(native::writer(
        page,
        Some(&theme),
        false,
        "write_presentation manuscript::get()",
        &mut changes
    ));
    let declaration = &changes.last().unwrap().insert;
    assert!(declaration.contains("steps = phases("), "{declaration}");
    for name in ["春", "夏"] {
        assert_eq!(declaration.matches(name).count(), 1);
    }
    for (n, expected) in [
        (1, r#"\frame(section = "春")"#),
        (2, r"\frame"),
        (3, r#"\frame(section = "夏")"#),
    ] {
        assert_eq!(
            native::frame_command(page, Some(&theme), n, Default::default(), None),
            expected
        );
    }
}
