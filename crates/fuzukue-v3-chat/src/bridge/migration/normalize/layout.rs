//! Keep page geometry and the Beamer text area in PDF points. Only finite
//! literal lengths and RGB values are read from the preamble.
use super::{finish::Change, group, jsclasses::Dimensions, option};
use serde_json::Value;

mod accents;
mod ams;
pub(super) use ams::optical;

// A loaded mathtools package changes both ordinary braces unless the
// document restores the pair. Include macros defined in the clean preamble.
pub(super) fn mathtools_braces(clean: &str, body: &str) -> bool {
    let braces = |source: &str| source.contains(r"\underbrace") || source.contains(r"\overbrace");
    super::brace_restorations(clean).is_none()
        && (braces(clean) || (braces(body) && braces(&super::strip_comments(body))))
}

#[derive(Clone, Copy)]
struct ArticleGrid {
    cols: usize,
    leading: usize,
    lines: usize,
    width_pt: f64,
}

#[derive(Default)]
pub(super) struct Layout {
    pub(super) theme: Option<super::theme::Theme>,
    grid: Option<ArticleGrid>,
    pub(super) ams: Option<String>,
    kernel_accents: [bool; 2],
    pub(super) ams_ptex: bool,
    pub(super) slides_ptex: bool,
    pub(super) document_equations: bool,
    pub(super) link_colors: Option<String>,
    pub(super) bookmarks: Option<String>,
    article: Option<Dimensions>,
    pub(super) js: Option<super::jsclasses::Japanese>,
    headers: Option<String>,
    pub roomy: bool,
    compact_indent: Option<usize>,
    sans: bool,
    pub(super) ink: Option<[u8; 3]>,
    pub sections: bool,
    pub custom_head: bool,
    pub note_size: Option<usize>,
    pub rule: Option<([u8; 3], usize)>,
    number_head: bool,
    pub cover: bool,
    pub slide_gap: Option<u8>,
    pub cover_baseline: Option<f64>,
    pub cover_space: Option<f64>,
    margins: Option<(usize, usize)>,
    pub(super) screen: super::paper::Screen,
    pub(super) frames: std::collections::BTreeMap<usize, super::paper::Frame>,
    pub(super) frame_sections: std::collections::BTreeMap<usize, (String, String)>,
    pub(super) flowing: bool,
}

pub(in super::super) fn points(v: &str) -> Option<f64> {
    for (suffix, k) in [
        ("mm", 72. / 25.4),
        ("cm", 72. / 2.54),
        ("in", 72.),
        ("pt", 72. / 72.27),
        ("bp", 1.),
        ("ex", 5.),
    ] {
        if let Some(v) = v.trim().strip_suffix(suffix) {
            let n = v.trim().parse::<f64>().ok()? * k;
            return n.is_finite().then_some(n);
        }
    }
    None
}

// The article note API accepts a single string. Leave references and
// richer math in the inline fallback so they still use the normal parser.
pub(super) fn note(body: &str) -> Option<String> {
    let mut s = body;
    let mut out = String::new();
    while !s.is_empty() {
        if let Some(math) = s.strip_prefix('$') {
            let (m, tail) = math.split_once('$')?;
            let (base, power) = m.split_once('^')?;
            if base == r"\ell" {
                out.push('ℓ');
            } else if base.len() == 1 && base.as_bytes()[0].is_ascii_alphabetic() {
                out.push_str(base);
            } else {
                return None;
            }
            let p = power
                .strip_prefix('{')
                .and_then(|x| x.strip_suffix('}'))
                .unwrap_or(power);
            if p.len() != 1 {
                return None;
            }
            out.push("⁰¹²³⁴⁵⁶⁷⁸⁹".chars().nth(p.parse().ok()?)?);
            s = tail;
        } else if let Some((cmd, tail)) = super::command(s) {
            if !matches!(cmd, "textit" | "emph" | "textbf" | "textsf" | "textrm") {
                return None;
            }
            let (text, tail) = group(tail)?;
            out.push_str(text);
            s = tail;
        } else {
            let ch = s.chars().next()?;
            s = &s[ch.len_utf8()..];
            out.push(ch);
        }
    }
    if out.contains(['$', '{', '}', '\\', '"', '#', '%', '&', '_', '^'])
        || out.chars().count() > 512
    {
        return None;
    }
    let text = out
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('~', " ");
    (!text.is_empty()).then(|| format!(r#"\note("{text}")"#))
}

// A manually numbered first section can repeat its visible heading in
// a bookmark. Collapse the pair only if both spell the same title.
pub(super) fn bookmarked_heading(s: &str) -> Option<(&str, &str)> {
    let (bookmark, t) = group(super::skip_option(
        s.trim_start().strip_prefix(r"\pdfbookmark")?,
    ))?;
    let (_, t) = group(t)?;
    let (body, tail) = group(t)?;
    let (n, title) = bookmark.split_once(' ')?;
    if n.parse::<usize>().is_err() || !tail.trim_start().starts_with(r"\breakline") {
        return None;
    }
    let (start, text) = body.trim_end_matches(r"\par").split_once(r"\quad")?;
    if !(start.ends_with(n) || start.ends_with(r"\thesection")) {
        return None;
    }
    let mut visible = String::new();
    for (i, part) in text.trim().split('$').enumerate() {
        if i % 2 == 1 && part.parse::<usize>().is_err() {
            return None;
        }
        visible.push_str(part);
    }
    (visible == title && text.matches('$').count() % 2 == 0).then_some((title, tail))
}

// A navigation macro can put its destination and PDF outline *before*
// the printed heading. Hand the title to the normal section reader so its
// level, star and inline formatting survive. A second label needs separate
// treatment, and a bookmark alone can still stand for a manual heading.
pub(super) struct MarkedHeading<'s> {
    pub command: &'s str,
    pub args: &'s str,
    pub key: Option<&'s str>,
    pub level: &'s str,
    pub title: &'s str,
}

pub(super) fn pdf_bookmark(s: &str) -> Option<(&str, &str, &str)> {
    let (level, t) = option(s).unwrap_or(("0", s));
    let (title, t) = group(t)?;
    let (_, t) = group(t)?;
    Some((level, title, t))
}

pub(super) fn leading_bookmark(
    s: &str,
    labelled: bool,
    short_title: bool,
) -> Option<MarkedHeading<'_>> {
    fn next(mut s: &str) -> &str {
        while let Some(comment) = s.trim_start().strip_prefix('%') {
            s = comment.split_once('\n').map_or("", |(_, tail)| tail);
        }
        s.trim_start()
    }
    let (key, rest) = if labelled {
        let (key, rest) = group(next(s).strip_prefix(r"\label")?)?;
        (Some(key), next(rest).strip_prefix(r"\pdfbookmark")?)
    } else {
        (None, s)
    };
    let (rank, mark, rest) = pdf_bookmark(rest)?;
    let (level @ ("section" | "subsection" | "subsubsection"), args) = super::command(next(rest))?
    else {
        return None;
    };
    let (title, tail) = group(args.strip_prefix('*')?)?;
    if !short_title && title.trim() != mark.trim()
        || title.contains(r"\label")
        || super::heading_metadata(tail).label.is_some()
    {
        return None;
    }
    Some(MarkedHeading {
        command: level,
        args,
        key,
        level: rank,
        title: mark,
    })
}

// A bookmark with a mark and an identical styled title is one heading.
// Stop at any other text or formatting we cannot account for.
pub(super) fn repeated_bookmark<'a>(title: &str, tail: &'a str) -> Option<(String, &'a str)> {
    let (mark, rest) = group(tail.trim_start().strip_prefix(r"\markboth")?)?;
    let (_, rest) = group(rest)?;
    let (mut text, after) = group(rest)?;
    let mut large = false;
    while let Some((cmd, rest)) = super::command(text.trim_start()) {
        text = match cmd {
            "Large" | "LARGE" => {
                large = true;
                rest
            }
            "gtfamily" | "bfseries" | "sffamily" => rest,
            "color" => group(rest)?.1,
            _ => return None,
        }
    }
    if !large || text.trim().strip_suffix(r"\par")?.trim() != title.trim() {
        return None;
    }
    let ("breakline", rest) = super::command(after.trim_start())? else {
        return None;
    };
    Some((super::jsclasses::literal(mark)?, rest))
}

fn compact(preamble: &str) -> bool {
    preamble
        .split_once(r"\documentclass")
        .and_then(|(_, t)| option(t))
        .is_some_and(|(options, t)| {
            options
                .split(',')
                .any(|o| matches!(o.trim(), "10pt" | "11pt"))
                && group(t).is_some_and(|(class, _)| class == "jsarticle")
        })
}

// A class choice belongs in the writer. Keep TeX's own defaults
// implicit, and pass through only the author's literal overrides.
fn ams_writer(preamble: &str, body: &str) -> Option<(String, Dimensions, bool)> {
    let clean = super::strip_comments(preamble);
    let (_, args) = clean.split_once(r"\documentclass")?;
    let (options, class) = option(args).unwrap_or(("", args));
    if group(class)?.0 != "amsart" {
        return None;
    }
    let mut size = "10";
    let mut paper = "letter";
    let mut margin = None;
    let geometry = clean
        .split(r"\usepackage")
        .skip(1)
        .filter_map(option)
        .find(|(_, t)| group(t).is_some_and(|(name, _)| name == "geometry"))
        .map_or("", |(options, _)| options);
    let config = clean
        .split_once(r"\geometry")
        .and_then(|(_, s)| group(s))
        .map_or("", |(value, _)| value);
    for arg in [options, geometry, config]
        .into_iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
    {
        match arg {
            "8pt" | "9pt" | "10pt" | "11pt" | "12pt" => size = arg.trim_end_matches("pt"),
            "a4paper" => paper = "a4",
            "letterpaper" => paper = "letter",
            _ => {
                if let Some((k, v)) = arg.split_once('=') {
                    if k.trim() == "margin" {
                        margin = points(v.trim())
                            .map(|p| p * 25.4 / 72.)
                            .filter(|v| (0.1..=80.).contains(v));
                    }
                }
            }
        }
    }
    let mut fields = vec![];
    if size != "10" {
        fields.push(format!("size={size}"))
    }
    if paper != "letter" {
        fields.push(format!("paper=\"{paper}\""))
    }
    let japanese = ams::japanese(preamble, &clean, options, body);
    if let Some(mode) = japanese {
        fields.push(format!("japanese=\"{mode}\""))
    }
    if super::numbering::by_section(&clean) {
        fields.push(r#"equations="section""#.to_owned())
    }
    if options.split(',').any(|v| v.trim() == "reqno")
        || clean
            .split(r"\usepackage")
            .skip(1)
            .filter_map(option)
            .any(|(opts, tail)| {
                opts.split(',').any(|v| v.trim() == "reqno")
                    && group(tail).is_some_and(|(packages, _)| {
                        packages.split(',').any(|p| p.trim() == "amsmath")
                    })
            })
    {
        fields.push(r#"tags="right""#.to_owned())
    }
    if let Some(mm) = margin {
        fields.push(format!("margin={}", (mm * 1000.).round() / 1000.))
    }
    let pt = 72. / 72.27;
    let mm = 72. / 25.4;
    let a4 = paper == "a4";
    let (width, height) = if let Some(m) = margin {
        let (w, h) = if a4 {
            (210. * mm, 297. * mm)
        } else {
            (612., 792.)
        };
        (w - 2. * m * mm, h - 2. * m * mm)
    } else {
        (360. * pt, if a4 { 632. * pt } else { 584. * pt })
    };
    let size = size.parse().ok()?;
    let grid = Dimensions::article(width, height, size);
    ams::settings(&clean, body, size, &grid.ams_text(), &mut fields);
    if let Some(setting) = ams::optical(&clean, preamble, options, japanese) {
        fields.push(setting.to_owned());
    }
    fields.push("manuscript::get()".to_owned());
    Some((
        format!("amsart({})", fields.join(", ")),
        grid,
        japanese.is_some(),
    ))
}

fn grid(preamble: &str) -> Option<ArticleGrid> {
    let args = preamble
        .split(r"\usepackage")
        .skip(1)
        .filter_map(option)
        .find(|p| group(p.1).is_some_and(|g| g.0 == "geometry"))
        .map(|p| p.0)
        .or_else(|| group(preamble.split_once(r"\geometry")?.1).map(|p| p.0))?;
    if ["a5paper", "letterpaper", "landscape"]
        .iter()
        .any(|p| preamble.contains(p))
    {
        return None;
    }
    let length = |key: &str| {
        args.split(',')
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|p| p.0.trim() == key)
            .and_then(|p| points(p.1))
    };
    let margin = |key| length(key).or_else(|| length("margin")).unwrap_or(60.);
    let width = 595.276 - margin("left") - margin("right");
    let height = 841.89 - margin("top") - margin("bottom");
    if !(220.0..=560.0).contains(&width) || !(400.0..=800.0).contains(&height) {
        return None;
    }
    let leading = if preamble.contains(r"\newcommand{\parthead}") {
        if compact(preamble) {
            14
        } else {
            18
        }
    } else if compact(preamble) {
        13
    } else {
        15
    };
    Some(ArticleGrid {
        cols: (width / 10.).round() as usize,
        leading,
        lines: 1 + ((height - 10.) / leading as f64).round() as usize,
        width_pt: width,
    })
}

// Yumark supplies one running head per page. Combine a pair of short
// literal heads and leave commands, marks and custom formatting alone.
fn running_head(mut s: &str) -> Option<String> {
    while let Some((cmd, tail)) = super::command(s.trim_start()) {
        s = match cmd {
            "small" | "sffamily" | "gtfamily" | "bfseries" | "footnotesize" => tail,
            "textcolor" => group(group(tail)?.1)?.0,
            _ => return None,
        };
    }
    let literal = s.trim().replace(r"\quad", "　");
    if literal.is_empty()
        || literal.chars().count() > 28
        || literal.contains(['{', '}', '\\', '"', '$', '#', '%'])
        || literal.chars().any(char::is_control)
    {
        return None;
    }
    Some(literal)
}

fn headers(preamble: &str) -> Option<String> {
    let pick = |side: &str| {
        running_head(group(preamble.split_once(&format!("\\fancyhead[{side}]"))?.1)?.0)
    };
    let l = pick("L")?;
    let r = pick("R");
    let head = match r {
        Some(r) => format!("{l}　　　{r}"),
        None => l,
    };
    if head.chars().count() > 43 {
        return None;
    }
    let position = if preamble.contains(r"\fancyfoot[R]") {
        "right"
    } else if preamble.contains(r"\fancyhf{}") && !preamble.contains(r"\fancyfoot") {
        "none"
    } else {
        "center"
    };
    Some(format!(
        "left=\"fixed {head}\", right=\"fixed {head}\", position=\"{position}\""
    ))
}

impl Layout {
    pub(super) fn ptex(&self) -> bool {
        self.ams_ptex || self.js.as_ref().is_some_and(|j| j.ptex)
    }

    pub(super) fn styled_frame(&self) -> bool {
        self.flowing || self.screen.classic || self.theme.as_ref().is_some_and(|t| t.precise())
    }

    /// The native Beamer layout measures the text and graphics of a frame
    /// together. Explicit picture panels keep their own coordinates.
    pub(super) fn measured_frame(&self) -> bool {
        self.styled_frame() || self.theme.as_ref().is_some_and(|t| t.flow)
    }

    pub(super) fn dimensions(&self) -> Option<&Dimensions> {
        self.js.as_deref().or(self.article.as_ref())
    }

    pub(super) fn has_line(&self) -> bool {
        self.rule.is_some() && self.grid.is_some()
    }

    /// Convert short horizontal LaTeX rules to native vectors. Zero-sized
    /// struts and vertical separators are spacing, not paragraph rules.
    pub(super) fn horizontal_rule(
        &self,
        width: &str,
        height: &str,
        [r, g, b]: [u8; 3],
    ) -> Option<String> {
        let measure = self
            .grid
            .map_or(420., |g| g.width_pt.min((g.cols * 10) as f64));
        let width = width.trim();
        let pt = if let Some(scale) = width
            .strip_suffix(r"\linewidth")
            .or_else(|| width.strip_suffix(r"\textwidth"))
        {
            if scale.is_empty() {
                measure
            } else {
                measure * scale.trim().parse::<f64>().ok()?
            }
        } else {
            points(width)?
        };
        let thickness = points(height)?;
        if !(6.0..=measure + 1.).contains(&pt) || !(0.05..=5.).contains(&thickness) {
            return None;
        }
        let w = (pt.min(measure) * 100.).round() as usize;
        let h = (thickness * 100.).round() as usize;
        Some(format!("\\fit(10){{\n\n\\drawing({w},{h},{{fill(ink({r},{g},{b}),rect(pt(0,0),pt({w},{h})))}})\n\n}}"))
    }

    pub fn parse(preamble: &str, body: &str, slides: bool) -> Self {
        let ink = super::theme::color(preamble, "ink");
        // The compositor works in whole points. Round margins down to
        // avoid narrowing a line by almost two points on a dense slide.
        let margins = preamble
            .split_once(r"\setbeamersize")
            .and_then(|p| group(p.1))
            .and_then(|(args, _)| {
                let margin = |key: &str| {
                    args.split(',')
                        .filter_map(|pair| pair.trim().split_once('='))
                        .find(|p| p.0.trim() == key)
                        .and_then(|p| points(p.1))
                        .filter(|n| (0.0..=100.).contains(n))
                        .map(|n| n as usize)
                };
                Some((margin("text margin left")?, margin("text margin right")?))
            });
        let screen = if slides {
            let mut page = super::paper::Screen::read(preamble);
            // A custom package may suppress all Beamer furniture. The
            // picture and note commands still need the native frame writer.
            if body.contains("{gdpage}") || body.contains(r"\note{") {
                page.classic = true;
            }
            page
        } else {
            Default::default()
        };
        let margins = if screen.classic {
            Some(screen.margins())
        } else {
            margins
        };
        let margins =
            margins.or_else(|| (slides && preamble.contains("talkstyle}")).then_some((25, 25)));
        let custom_head = !slides && preamble.contains(r"\newcommand{\parthead}");
        let note_size = custom_head.then_some(if compact(preamble) { 10 } else { 11 });
        let rule = preamble
            .split_once(r"\newcommand{\breakline}")
            .and_then(|(_, tail)| {
                let (body, _) = group(tail)?;
                let (before, after) = body.split_once(r"\hrule")?;
                let height = after.trim_start().strip_prefix("height")?.trim_start();
                let end = height.find("pt")?;
                let pt = points(&height[..end + 2])?;
                let color = before
                    .rsplit_once(r"\color")
                    .and_then(|(_, s)| super::theme::color_argument(preamble, s))
                    .and_then(|(rgb, _)| rgb)
                    .unwrap_or([0; 3]);
                (custom_head && (0.05..=5.).contains(&pt))
                    .then_some((color, (1000. * pt).round() as usize))
            });
        let js = if slides {
            None
        } else {
            super::jsclasses::Japanese::read(preamble, body)
        };
        let rule = rule.map(|(color, height)| {
            (
                color,
                (height as f64 * js.as_ref().map_or(1., |doc| doc.mag())).round() as usize,
            )
        });
        let mut grid = if slides { None } else { grid(preamble) };
        if let Some(doc) = &js {
            let leading = doc.leading.round() as usize;
            grid = Some(ArticleGrid {
                cols: (doc.measure / 10.).ceil() as usize,
                lines: 1 + ((doc.depth - doc.body) / leading as f64).round() as usize,
                width_pt: doc.measure,
                leading,
            });
        }
        // The input engine determines how a physical line ends. XeLaTeX
        // can emulate a pTeX font without adopting its input rules.
        let slides_ptex = slides && {
            let clean = super::strip_comments(preamble);
            let options = clean
                .split_once(r"\documentclass")
                .and_then(|(_, rest)| option(rest))
                .map_or("", |(keys, _)| keys);
            ams::japanese(preamble, &clean, options, body).is_some()
        };
        let (ams, article, ams_ptex) = if slides || js.is_some() {
            (None, None, false)
        } else if let Some((writer, dimensions, ptex)) = ams_writer(preamble, body) {
            (Some(writer), Some(dimensions), ptex)
        } else {
            let (width, height) = grid.map_or((420., 639.), |g| {
                (g.width_pt, g.lines as f64 * g.leading as f64)
            });
            (
                None,
                Some(Dimensions::article(
                    width,
                    height,
                    note_size.unwrap_or(10) as f64,
                )),
                false,
            )
        };
        // A plain article needs no imported page geometry. Its equation
        // counter still runs through the document, including after a tag.
        let document_equations = !slides
            && js.is_none()
            && !custom_head
            && super::strip_comments(preamble)
                .split_once(r"\documentclass")
                .and_then(|(_, rest)| group(super::skip_option(rest)))
                .is_some_and(|(name, _)| name == "article")
            && !super::numbering::by_section(preamble);
        let kernel_accents = if (ams.is_some() || js.is_some())
            && [preamble, body]
                .iter()
                .any(|s| s.contains(r"\widehat") || s.contains(r"\widetilde"))
        {
            accents::kernel(preamble, ams.is_some())
        } else {
            [false; 2]
        };
        Self {
            ams,
            kernel_accents,
            ams_ptex,
            slides_ptex,
            link_colors: super::hyperref::colors(preamble),
            bookmarks: if slides {
                None
            } else {
                super::hyperref::bookmarks(preamble)
            },
            document_equations,
            article,
            js,
            screen,
            frames: Default::default(),
            flowing: false,
            rule,
            note_size,
            number_head: preamble
                .split_once(r"\newcommand{\parthead}")
                .and_then(|(_, s)| group(super::skip_option(s)))
                .is_some_and(|(d, _)| d.contains(r"\thesection")),
            theme: if slides {
                super::theme::Theme::read(preamble, screen)
            } else {
                None
            },
            compact_indent: (!slides && compact(preamble)).then_some(
                if preamble.contains(r"\setlength{\parindent}{0pt}") {
                    0
                } else {
                    9
                },
            ),
            grid,
            headers: if slides { None } else { headers(preamble) },
            roomy: !slides && grid.is_some_and(|g| g.leading * g.lines > 730),
            ink,
            margins,
            sections: slides
                && preamble.contains(r"\AtBeginSection")
                && preamble.contains(r"\insertsection"),
            custom_head,
            sans: slides && (preamble.contains("IPAexGothic") || preamble.contains("talkstyle}")),
            ..Self::default()
        }
    }
    pub fn space(&mut self, s: &str) {
        self.slide_gap = points(s).map(|n| n.round().clamp(0., 32.) as u8);
    }
    // Declare the author-facing names once. Measurements are shared and
    // stay out of the individual section, heading and reference commands.
    fn lecture(&self, markers: &[String], changes: &mut Vec<Change>, helper: &mut String) {
        use super::theme::native::{ink, number};
        let used = |key: &str| markers.iter().any(|m| m.starts_with(key));
        let names = [
            (r"\parthead{", "parthead", "lesson"),
            (r"\subheading{", "subheading", "topic"),
            (r"\headline:", "headline", "lecture_title"),
            (r"\ref_text[", "ref_text", "lecture_link"),
            (r"\breakline()", "breakline()", "section_rule"),
        ];
        let active: Vec<_> = names.into_iter().filter(|(cmd, _, _)| used(cmd)).collect();
        if active.is_empty() && !used(r"\box_label[") {
            return;
        }
        changes.push(Change {
            start: 0,
            end: 0,
            insert: "use std::mark::lecture::*\n".into(),
        });
        if active.is_empty() {
            return;
        }
        let mut args = Vec::new();
        if let Some(c) = self.ink.filter(|&c| c != [22, 54, 82]) {
            args.push(format!("heading = {}", ink(c)));
        }
        if let Some(c) = self
            .js
            .as_ref()
            .map(|s| s.link)
            .filter(|&c| c != [34, 92, 143])
        {
            args.push(format!("link = {}", ink(c)));
        }
        let size = if self.custom_head {
            self.js
                .as_ref()
                .map_or(if self.note_size == Some(10) { 17 } else { 16 }, |js| {
                    js.title.round() as usize
                })
        } else {
            0
        };
        if size != 16 {
            args.push(format!("size = {size}"));
        }
        if self.js.is_none() {
            args.push("js = false".into());
        }
        if !self.number_head && self.custom_head {
            args.push("numbered = false".into());
        }
        if self.note_size == Some(10) {
            args.push("compact = true".into());
        }
        if let (Some((c, height)), Some(grid)) = (self.rule, self.grid) {
            let length = (grid.width_pt * 500.).floor() as usize;
            let w = if self.js.is_some() {
                length
            } else {
                grid.cols * 5000
            };
            let x = w.saturating_sub(length) / 2;
            let points = |v: usize| number(v as f64 / 500.);
            let pad = if x > 0 {
                format!("pad = {}, ", points(x))
            } else {
                String::new()
            };
            args.push(format!(
                "rule = separator({pad}color = {}, {}, {})",
                ink(c),
                points(w),
                points(height.div_ceil(2))
            ));
        }
        if args.is_empty() {
            helper.push_str("my course = lecture_notes {}\n");
        } else {
            helper.push_str(&format!(
                "my course = lecture_notes(\n    {}\n)\n",
                args.join(",\n    ")
            ));
        }
        for (_, name, command) in active {
            helper.push_str(&format!("my {name} = {command} course\n"));
        }
    }

    pub fn style(
        &self,
        old: &str,
        map: &Value,
        markers: &[String],
        changes: &mut Vec<Change>,
        helper: &mut String,
    ) {
        let kernel = accents::used(self.kernel_accents, old, map);
        if let Some(ams) = &self.ams {
            let writer = if kernel {
                ams.replace("manuscript::get()", "amsfonts=false, manuscript::get()")
            } else {
                ams.clone()
            };
            for (pattern, insert) in [
                (
                    "use std::mark::article::*",
                    "use std::mark::ams::article::*".to_owned(),
                ),
                ("article(manuscript::get())", writer),
            ] {
                if let Some(start) = old.find(pattern) {
                    changes.push(Change {
                        start,
                        end: start + pattern.len(),
                        insert,
                    });
                }
            }
        } else if let Some(js) = &self.js {
            let mathtools = js.mathtools && accents::used_braces(old, map);
            for (pattern, insert) in [
                (
                    "use std::mark::article::*",
                    "use std::mark::js::*".to_owned(),
                ),
                (
                    "article(manuscript::get())",
                    js.writer_for(map, kernel, mathtools),
                ),
            ] {
                if let Some(start) = old.find(pattern) {
                    changes.push(Change {
                        start,
                        end: start + pattern.len(),
                        insert,
                    });
                }
            }
        }
        let [r, g, b] = self.ink.unwrap_or([22, 54, 82]);
        self.lecture(markers, changes, helper);
        let continuous = self.document_equations
            && map["math"]["formulas"].as_array().is_some_and(|formulas| {
                formulas
                    .iter()
                    .any(|f| matches!(f["kind"].as_str(), Some("equation" | "subequations")))
            });
        if self.grid.is_some() || continuous {
            let (cols, leading, lines) = self
                .grid
                .map_or((42, 17, 38), |g| (g.cols, g.leading, g.lines));
            let writer = "article(manuscript::get())";
            if let Some(start) = old
                .find(writer)
                .filter(|_| self.js.is_none() && self.ams.is_none())
            {
                let mut options = vec![];
                if cols != 42 {
                    options.push(format!("chars={cols}"));
                }
                if leading != 17 {
                    options.push(format!("leading={leading}"));
                }
                if lines != 38 {
                    options.push(format!("lines={lines}"));
                }
                if let Some(indent) = self.note_size.map(|_| 0).or(self.compact_indent) {
                    let size = self.note_size.unwrap_or(9);
                    if indent != 10 {
                        options.push(format!("indent={indent}"));
                    }
                    if size != 10 {
                        options.push(format!("size={size}"));
                    }
                    options.push("english=true".to_owned());
                }
                if let Some(headers) = &self.headers {
                    options.push(headers.clone());
                }
                if continuous {
                    options.push(r#"equations="document""#.to_owned());
                }
                options.push("manuscript::get()".to_owned());
                changes.push(Change {
                    start,
                    end: start + writer.len(),
                    insert: format!("article({})", options.join(", ")),
                });
            }
        }
        if !old.contains(r"\slide[") {
            return;
        }
        let native = self.screen.classic || self.theme.is_some();
        let deck = (native || self.frames.values().any(|f| f.fraction.is_some()))
            && super::theme::native::writer(
                self.screen,
                self.theme.as_ref(),
                markers.iter().any(|m| m == r"\titlepage{"),
                old,
                changes,
            );
        let ruled = self.theme.as_ref().is_some_and(|t| t.rules.is_some());
        if !deck {
            if !self.screen.standard() || self.margins.is_some() {
                self.screen.writer(old, self.margins, changes);
            }
            if self.cover || self.sans {
                changes.push(Change {
                    start: 0,
                    end: 0,
                    insert: "use std::mark::beamer::theme::*\n".into(),
                });
            }
        }
        let frames = map["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["kind"] == "frame");
        for (index, frame) in frames.enumerate() {
            let (Some(i), Some(j)) = (frame["yu_start"].as_u64(), frame["yu_end"].as_u64()) else {
                continue;
            };
            let Some(text) = old.get(i as usize..j as usize) else {
                continue;
            };
            let Some((head, body)) = text.split_once("]{\n") else {
                continue;
            };
            let Some((content, _)) = body.rsplit_once('}') else {
                continue;
            };
            let start = i as usize + head.len() + 3;
            let end = start + content.len();
            if !self.screen.standard() && !ruled {
                self.screen
                    .columns(content, start, self.margins.unwrap_or((28, 28)), changes);
            }
            let spec = self.frames.get(&(index + 1)).copied().unwrap_or_default();
            if deck
                && (native || spec.fraction.is_some() || self.screen.appendix == Some(index))
                && head.starts_with(r"\slide[")
            {
                changes.push(Change {
                    start: i as usize,
                    end: i as usize + r"\slide".len(),
                    insert: super::theme::native::frame_command(
                        self.screen,
                        self.theme.as_ref(),
                        index + 1,
                        spec,
                        self.frame_sections.get(&(index + 1)),
                    ),
                });
                if spec.fraction.is_some() {
                    continue;
                }
            }
            let spans = content
                .split('\u{e000}')
                .skip(1)
                .filter_map(|s| s.split_once('\u{e001}'))
                .filter_map(|(id, _)| markers.get(id.parse::<usize>().ok()?));
            // A talkstyle region places its own contents. Wrapping the whole
            // frame for a drawing inside one column would nest PDF panels.
            if self.theme.as_ref().is_some_and(|t| t.talk)
                && spans.clone().any(|m| m.starts_with(r"\illustration{"))
            {
                continue;
            }
            let placed = spans.clone().any(|m| {
                m.starts_with(r"\place(") && !m.contains(r"\qrcode(") && !m.contains(r"\qr_row(")
            });
            // Native column widths and alignment already apply to each
            // drawing. Never infer fixed rectangles for the entire frame.
            if !placed
                && spans
                    .clone()
                    .any(|s| s.starts_with(r"\columns{") || s.starts_with(r"\columns("))
            {
                continue;
            }
            let structured = spans.clone().any(|s| {
                s.starts_with(r"\fit(10){")
                    || s.starts_with(r"\qrcode(")
                    || s.starts_with(r"\qr_row(")
                    || s.starts_with(r"\drawing(")
                    || s.starts_with(r"\framed_plot(")
                    || s.starts_with(r"\image(")
            });
            if !placed
                && !structured
                && !content.trim().is_empty()
                && !content.contains(r"\place(")
                && !content.contains(r"\image(")
                && !content.contains(r"\drawing(")
                && !content.contains(r"\framed_plot(")
            {
                if self
                    .theme
                    .as_ref()
                    .is_some_and(|t| t.precise() || t.talk || t.flow)
                    || self.screen.classic
                {
                    continue;
                }
            }
            if (!ruled && (placed || content.contains(r"\place("))) || content.trim().is_empty() {
                continue;
            }
            if (self.theme.is_some()
                || frame["original"]
                    .as_str()
                    .is_some_and(|s| s.contains(r"\begin{columns}")))
                && place_picture(frame, markers, content, start, ruled, changes).is_some()
            {
                continue;
            }
            if plot_columns(frame, markers, content, start, changes).is_some() {
                continue;
            }
            let mut open = String::new();
            let mut close = String::new();
            let titled = ruled && !head.ends_with('[');
            if titled && content.trim_start().starts_with(r"\place(") {
                // Move the importer's standard column rectangles below the rule.
                // Retain the existing lower edge, width and horizontal position.
                for (at, prefix) in content.match_indices(",y=36,width=") {
                    let size = ",height=215";
                    let Some((width, _)) = content[at + prefix.len()..].split_once(size) else {
                        continue;
                    };
                    if width.parse::<usize>().is_ok() {
                        changes.push(Change {
                            start: start + at,
                            end: start + at + prefix.len() + width.len() + size.len(),
                            insert: format!(",y=52,width={width},height=199"),
                        });
                    }
                }
                continue;
            }
            let first_marker = content
                .trim_start()
                .strip_prefix('\u{e000}')
                .and_then(|s| s.split_once('\u{e001}'))
                .and_then(|(id, _)| markers.get(id.parse::<usize>().ok()?));
            if titled && first_marker.is_some_and(|m| m.starts_with(r"\fit(10){")) && !placed {
                open.push_str("\n\\place(x=25,y=53,width=405,height=187,wrap=false){\n\n");
                close.push_str("\n}\n");
            } else if titled {
                let gap = if content.chars().count() < 150 && content.matches("\n\n").count() < 7 {
                    50
                } else {
                    28
                };
                open.push_str(&format!("\n\\below_title({gap}){{\n\n"));
                close.push_str("\n}\n");
            }
            if self.theme.as_ref().is_some_and(|t| t.talk) && !head.ends_with('[') {
                open.push_str("\n\\place(x=23,y=42,width=407,height=198,wrap=false){\n\n");
                close.push_str("\n}\n");
            }
            if self.sans && !deck {
                open.push_str(&format!("\n\\sans_body({r}, {g}, {b}){{\n\n"));
                close.push_str("\n}\n");
            }
            let dense = titled
                && (content.matches(r"\fit(").count() >= 7
                    || content.matches("\n\n").count() >= 13);
            if dense
                || content.chars().count() > 340
                    && !content.contains(r"\title_gap(")
                    && (!content.contains(r"\fit(")
                        || content.chars().count() > 750
                        || content.matches('\n').count() > 23
                            && !content.trim_start().starts_with(r"\fit("))
            {
                let n = if dense && content.matches("$$").count() >= 6 {
                    7
                } else if dense || content.chars().count() > 610 {
                    8
                } else {
                    9
                };
                for (offset, _) in content.match_indices(r"\fit(") {
                    let at = start + offset + r"\fit(".len();
                    if let Some((size, _)) = old[at..].split_once(')') {
                        if size.parse::<usize>().is_ok_and(|s| s > n) {
                            changes.push(Change {
                                start: at,
                                end: at + size.len(),
                                insert: n.to_string(),
                            });
                        }
                    }
                }
                open.push_str(&format!("\n\\fit({n}){{\n\n"));
                close.push_str("\n}\n");
            }
            if !open.is_empty() {
                changes.push(Change {
                    start,
                    end: start,
                    insert: open,
                });
                changes.push(Change {
                    start: end,
                    end,
                    insert: close,
                });
            }
        }
    }
}

// Restore columns when a picture is followed by a full-width paragraph.
// A single opaque token gives us a boundary without guessing at prose.
fn place_picture(
    frame: &Value,
    markers: &[String],
    content: &str,
    start: usize,
    ruled: bool,
    changes: &mut Vec<Change>,
) -> Option<()> {
    let original = frame["original"].as_str()?;
    let columns = original.split_once(r"\begin{columns}");
    let token = if let Some((_, body)) = columns {
        let (cols, _) = body.split_once(r"\end{columns}")?;
        if cols.matches(r"\column{").count() != 2 {
            return None;
        }
        group(cols.rsplit_once(r"\column")?.1)?.1.trim()
    } else {
        content.trim()
    };
    let id = token
        .strip_prefix('\u{e000}')?
        .strip_suffix('\u{e001}')?
        .parse::<usize>()
        .ok()?;
    let pic = markers
        .get(id)?
        .strip_prefix(r"\fit(10){")?
        .trim()
        .strip_prefix(r"\drawing(")?;
    let mut dimensions = pic.split(',');
    let w = dimensions.next()?.parse::<usize>().ok()?.div_ceil(100);
    let h = dimensions.next()?.parse::<usize>().ok()?.div_ceil(100);
    let end = start + content.len();
    let mut add = |at, end, insert| {
        changes.push(Change {
            start: at,
            end,
            insert,
        })
    };
    if columns.is_none() {
        if w > 420 || h > 190 {
            return None;
        }
        let x = (453 - w) / 2;
        let y = (274 - h) / 2;
        add(
            start,
            start,
            format!(
                "\n\\place(x={x},y={y},width={},height={},wrap=false){{\n\n",
                w + 5,
                h + 12
            ),
        );
    } else {
        if w > 185 || h > 148 {
            return None;
        }
        let (before, after) = content.split_once(token)?;
        let (left, wrapper) = before.rsplit_once(r"\fit(")?;
        if !wrapper.trim_end().ends_with("){")
            || wrapper.contains('}')
            || !after.trim_start().starts_with('}')
            || left.trim().is_empty()
        {
            return None;
        }
        let first = start + left.len();
        let last = end - after.trim_start().len() + 1;
        let x = 428 - w;
        if left.contains("$$") {
            for (at, _) in left.match_indices(r"\fit(8)") {
                let pos = start + at + r"\fit(".len();
                add(pos, pos + 1, "7".to_owned());
            }
        }
        let top = if ruled { 52 } else { 36 };
        let y = top + (150 - h) / 2;
        add(
            start,
            start,
            format!(
                "\n\\place(x=19,y={top},width={},height=162,wrap=false){{\n\n",
                x - 28
            ),
        );
        add(
            first,
            first,
            format!(
                "\n}}\n\n\\place(x={x},y={y},width={},height={},wrap=false){{\n\n",
                w + 6,
                h + 12
            ),
        );
        add(
            last,
            last,
            "\n}\n\n\\place(x=19,y=200,width=415,height=46,wrap=false){\n\n".into(),
        );
    }
    add(end, end, "\n}\n".into());
    Some(())
}

// If material follows the columns the engine flattens them. An isolated
// plot in the first column gives us an unambiguous boundary to restore.
fn plot_columns(
    frame: &Value,
    markers: &[String],
    content: &str,
    start: usize,
    changes: &mut Vec<Change>,
) -> Option<()> {
    let (_, cols) = frame["original"].as_str()?.split_once(r"\begin{columns}")?;
    let (w, rest) = group(cols.trim_start().strip_prefix(r"\column")?)?;
    let width = w.strip_suffix(r"\textwidth")?.parse::<f64>().ok()?;
    let (left, right) = rest.split_once(r"\column{")?;
    if !(0.33..=0.6).contains(&width) || right.contains(r"\column{") {
        return None;
    }
    let token = left.trim();
    let id = token
        .strip_prefix('\u{e000}')?
        .strip_suffix('\u{e001}')?
        .parse::<usize>()
        .ok()?;
    if !markers.get(id)?.starts_with(r"\drawing(") || !content.trim_start().starts_with(r"\fit(") {
        return None;
    }
    let (before, after) = content.split_once(token)?;
    if !before.trim().ends_with('{') || !after.trim_start().starts_with('}') {
        return None;
    }
    let pivot = start + content.len() - after.trim_start().len() + 1;
    let width = (401. * width).round() as usize;
    let x = 26 + width + 14;
    let first = format!("\n\\place(x=26,y=60,width={width},height=165,wrap=false){{\n\n");
    let second = format!(
        "\n}}\n\n\\place(x={x},y=60,width={},height=190,wrap=false){{\n\n",
        433 - x
    );
    changes.push(Change {
        start,
        end: start,
        insert: first,
    });
    changes.push(Change {
        start: pivot,
        end: pivot,
        insert: second,
    });
    let end = start + content.len();
    changes.push(Change {
        start: end,
        end,
        insert: "\n}\n".into(),
    });
    for (pos, _) in content.match_indices(r"\fit(") {
        let at = pos + r"\fit(".len();
        if let Some((size, _)) = content[at..].split_once(')') {
            if let Ok(n) = size.parse::<usize>() {
                let fit = if start + at < pivot { 13 } else { n.min(10) };
                changes.push(Change {
                    start: start + at,
                    end: start + at + size.len(),
                    insert: fit.to_string(),
                });
            }
        }
    }
    Some(())
}
