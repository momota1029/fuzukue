//! Emit author-level Beamer declarations. The renderer owns the line
//! breaking, page furniture, frame numbers and placement of progress bars.
use super::super::{finish::Change, paper::Screen, verbatim::quoted};
use super::{
    furniture::Foot,
    typography::{Alphabet, Style},
    Color, Theme,
};

pub(in super::super) fn number(v: f64) -> String {
    let s = format!("{v:.7}");
    let s = s.trim_end_matches('0');
    if s.ends_with('.') {
        format!("{s}0")
    } else {
        s.to_string()
    }
}
fn mm(bp: f64) -> String {
    number(bp * 25.4 / 72.)
}
pub(in super::super) fn ink([r, g, b]: Color) -> String {
    format!("ink({r}, {g}, {b})")
}
fn string(value: &str) -> String {
    format!("\"{}\"", quoted(value, false))
}
fn align(key: char) -> &'static str {
    match key {
        't' => "top",
        'b' => "bottom",
        's' => "stretch",
        _ => "center",
    }
}
// Round trips between TeX points and the layout engine's 1/1000 bp.
// Prefer a short decimal as long as the same grid point is recovered.
pub(in super::super) fn tex_points(value: i32) -> String {
    let pt = f64::from(value) * 72.27 / 72000.;
    for digits in 1..=4 {
        let n = 10_f64.powi(digits);
        let short = (pt * n).round() / n;
        if (short * 72000. / 72.27).round() as i32 == value {
            return number(short);
        }
    }
    number(pt)
}
#[derive(Default)]
struct Options(Vec<String>);
impl Options {
    fn add(&mut self, key: &str, value: impl std::fmt::Display) {
        self.0.push(format!("{key} = {value}"));
    }
    fn diff(&mut self, key: &str, value: f64, default: f64) {
        if (value - default).abs() > 1e-7 {
            self.add(key, number(value));
        }
    }
    fn color(&mut self, key: &str, value: Color, default: Color) {
        if value != default {
            self.add(key, ink(value));
        }
    }
    // Each call indents its own arguments, including continuation lines
    // of nested calls. A parent never needs to know how deep they are.
    fn call(&self, f: &str, outer: bool) -> String {
        if self.0.is_empty() {
            format!("{f} {{}}")
        } else if !outer
            && !self.0.iter().any(|s| s.contains('\n'))
            && self.0.iter().map(String::len).sum::<usize>() < 65
        {
            format!("{f}({})", self.0.join(", "))
        } else {
            let mut result = format!("{f}(\n    ");
            let mut len = 0;
            let mut separate = outer;
            for (i, item) in self.0.iter().enumerate() {
                let nested = item.contains('\n');
                if i != 0 {
                    if separate || nested || len + item.len() > 80 {
                        result.push_str(",\n    ");
                        len = 0;
                    } else {
                        result.push_str(", ");
                        len += 2;
                    }
                }
                separate = outer || nested;
                result.push_str(&item.replace('\n', "\n    "));
                len += item.len();
            }
            result.push_str("\n)");
            result
        }
    }
    fn child(&mut self, name: &str, f: &str, args: Options) {
        if !args.0.is_empty() {
            self.add(name, args.call(f, false));
        }
    }
}

impl Theme {
    fn fonts(&self, s: &Style, page: Screen) -> Options {
        let mut args = Options::default();
        if let Some(japanese) = page.japanese {
            args.add("japanese", string(japanese));
        } else if s.full_width {
            args.add("japanese", string("full"));
        }
        let family = s.face(false);
        if family != "ja" {
            args.add("family", string(family));
        }
        let math = match s.alphabet {
            Alphabet::NewTx => "newtx",
            Alphabet::Termes if s.heros => "termes",
            Alphabet::Sans if s.liberation => "sansmath",
            Alphabet::Serif if s.liberation || s.ipa || s.heros => "serifmath",
            Alphabet::Math if s.heros => "serifmath",
            _ => "",
        };
        if !math.is_empty() {
            args.add("math", string(math));
        }
        args.color("text", self.fg, [0; 3]);
        args.color("background", self.bg, [255; 3]);
        args.color("marker", self.labels[0], [0, 0, 127]);
        args.color("number", self.labels[1], [0, 0, 127]);
        if s.parskip != 0 {
            args.add("paragraph", tex_points(s.parskip));
        }
        args
    }
    fn headings(&self, s: &Style) -> Options {
        let mut args = Options::default();
        args.diff("size", s.size, 14.4);
        args.diff("lead", s.lead, 18.);
        args.diff("above", s.before, 0.);
        args.diff("below", s.below, 0.);
        args.color("color", s.title, [22, 54, 82]);
        args.diff("inset", s.inset, 0.);
        if let Some(line) = &s.underline {
            let mut rule = Options::default();
            rule.add("width", number(line.width));
            rule.diff("weight", line.weight, 72. / 72.27);
            rule.diff("before", line.before, 0.);
            rule.color("color", line.ink, [22, 54, 82]);
            args.child("underline", "title_rule", rule);
        }
        if let Some((size, gap, ink)) = s.section {
            args.diff("section", size, 0.);
            if s.section_bold {
                args.add("section_bold", true);
            }
            if s.section_link {
                args.add("section_link", true);
            }
            args.diff("gap", gap, 0.);
            args.color("muted", ink, [89, 100, 130]);
        }
        if s.boxed {
            args.add("boxed", true);
        }
        if let Some(sub) = &s.subtitle {
            args.diff("subtitle", sub.size, 0.);
            args.diff("subtitle_gap", sub.gap, 0.);
            args.diff("subtitle_lead", sub.lead, 12.);
            args.color("subtitle_ink", sub.ink, [0; 3]);
        }
        args
    }
    fn steps(&self, s: &Style) -> Options {
        const PT: f64 = 72.0 / 72.27;
        let mut args = Options::default();
        let Some(b) = &s.bars else {
            return args;
        };
        let above = b.baseline - b.top - b.size * 0.962216 * 0.88 * PT;
        let below = b.total - b.top - above - b.size * 0.962216 * PT - b.thickness;
        args.diff("size", b.size, 7.);
        args.diff("above", above, 0.);
        args.diff("below", below, 0.);
        args.diff("stripe", b.top, 0.);
        args.diff("bar", b.thickness, 1.);
        args.color("active", b.active, [0, 97, 90]);
        args.color("muted", b.other, [134, 151, 171]);
        args.color("track", b.track, [221; 3]);
        if let Some((indent, thickness, depth)) = b.foot {
            args.diff("indent", indent, 0.);
            args.diff("foot", thickness, 0.);
            args.diff("depth", depth, 0.);
        }
        args.0.extend(b.phases.iter().map(|label| string(label)));
        args
    }
    fn navigation(&self) -> Options {
        let mut args = Options::default();
        if let Some(s) = &self.style {
            args.diff("space", s.top, 0.);
            if self.rules.is_none() && s.bars.is_none() {
                if let Some((weight, ink)) = s.furniture.stripe {
                    args.diff("stripe", weight, 0.);
                    args.color("stroke", ink, [0; 3]);
                }
            }
        }
        if let Some(rules) = &self.rules {
            if let Some(p) = &rules.progress {
                if let Some(head) = self.style.as_ref().and_then(|s| s.furniture.head.as_ref()) {
                    args.diff("margin", head.x, 0.);
                    args.diff("width", head.width, 0.);
                    args.diff("baseline", head.y, 0.);
                    args.color("muted", head.muted, [130, 146, 162]);
                }
                args.color("active", p.ink, [0, 97, 90]);
                args.diff("progress", p.height as f64 / 1000., 0.);
                args.color("track", p.track, [221; 3]);
            }
            args.diff("rule", rules.thickness as f64 / 100., 0.);
            args.color("stroke", rules.rule, [0; 3]);
        }
        args
    }
    fn footer_options(&self) -> Options {
        let mut args = Options::default();
        let f = self.style.as_ref().map(|s| &s.furniture);
        let legend = self.rules.as_ref().and_then(|r| r.legend.as_ref());
        let prefix = self.footer.as_deref().unwrap_or("");
        let height = f
            .and_then(|s| s.foot_height)
            .filter(|_| self.rules.is_some());
        let (mode, baseline, right, color, title) = match (
            f.and_then(|s| s.foot.as_ref().map(|foot| (s, foot))),
            legend,
        ) {
            (Some((f, Foot::Section { baseline })), Some(info)) => {
                args.color("accent", f.current, [0, 97, 90]);
                ("section", *baseline, 0., f.ink, info.as_str())
            }
            (Some((f, Foot::End { right, baseline })), _) => {
                ("end", *baseline, *right, f.ink, prefix)
            }
            (Some((f, Foot::Text { prefix, baseline })), _) => {
                ("text", *baseline, 0., f.ink, prefix.as_str())
            }
            (Some((f, Foot::Count { prefix, baseline })), _) => {
                ("section", *baseline, 0., f.ink, prefix.as_str())
            }
            (None, Some(info)) => (
                "drawing",
                self.screen.height,
                0.,
                [82, 101, 116],
                info.as_str(),
            ),
            (None, None) if self.footer.is_some() => {
                ("corner", self.screen.height, 0., self.accent, prefix)
            }
            _ if height.is_some() => ("none", self.screen.height, 0., [82, 101, 116], ""),
            _ => return args,
        };
        args.add("mode", string(mode));
        args.diff("bottom", self.screen.height - baseline, 0.);
        args.diff("right", right, 0.);
        args.color("color", color, [82, 101, 116]);
        if let Some(line) = self
            .style
            .as_ref()
            .filter(|s| s.bars.is_none())
            .and_then(|s| s.furniture.divider.as_ref())
        {
            let mut args_line = Options::default();
            args_line.add("width", number(line.width));
            args_line.diff("weight", line.weight, 72. / 72.27);
            args_line.diff("gap", line.gap, 0.);
            args_line.color("color", line.color, [0; 3]);
            args.diff("height", line.height, 0.);
            args.child("divider", "foot_rule", args_line);
        } else if let Some(height) = height {
            args.diff("height", height, 0.);
        }
        args.0.push(string(title));
        args
    }
}
pub(in super::super) fn writer(
    page: Screen,
    theme: Option<&Theme>,
    cover: bool,
    old: &str,
    changes: &mut Vec<Change>,
) -> bool {
    const GET: &str = " manuscript::get()";
    let Some((prefix, _)) = old.split_once(GET) else {
        return false;
    };
    let line = prefix.rsplit('\n').next().unwrap_or("");
    if !line.starts_with("write_configured ") && line != "write_presentation" {
        return false;
    }
    if theme.is_some_and(|t| t.flow) {
        changes.push(Change {
            start: 0,
            end: 0,
            insert: "use std::mark::beamer::theme::*\nuse std::mark::beamer::flow::*\n".into(),
        });
        changes.push(Change {
            start: prefix.len() - line.len(),
            end: prefix.len() + GET.len(),
            insert: "flow(manuscript::get())".into(),
        });
        return true;
    }
    if let Some(t) = theme.filter(|t| t.talk) {
        let mut args = Options::default();
        if !t.tabs.is_empty() {
            let tabs = t
                .tabs
                .iter()
                .map(|(key, label)| format!("({}, {})", string(key), string(label)))
                .collect::<Vec<_>>();
            args.add("tabs", format!("[{}]", tabs.join(", ")));
        }
        if let Some(prefix) = t
            .footer
            .as_deref()
            .map(str::trim_end)
            .filter(|s| !s.is_empty())
        {
            args.add("footer", string(prefix));
        }
        if let Some(n) = t.override_total {
            args.add("total", n);
        }
        args.0.push("manuscript::get()".into());
        changes.push(Change {
            start: 0,
            end: 0,
            insert: "use std::mark::beamer::theme::*\nuse std::mark::beamer::talk::*\n".into(),
        });
        changes.push(Change {
            start: prefix.len() - line.len(),
            end: prefix.len() + GET.len(),
            insert: args.call("talk", true),
        });
        return true;
    }

    let foot = line
        .split_whitespace()
        .nth(4)
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(4);
    let mut args = Options::default();

    // A single automatic frame can coexist with the original plain
    // slides. Retain their existing measure and panel coordinates.
    let mut margins = page.precise_margins();
    if !page.classic && theme.is_none() && page.standard() {
        let mut options = line.split_whitespace().skip(2);
        if let (Some(a), Some(b)) = (options.next(), options.next()) {
            if let (Ok(left), Ok(right)) = (a.parse::<usize>(), b.parse::<usize>()) {
                margins = (left as f64, right as f64);
            }
        }
    }
    let (left, right) = margins;
    let boadilla = theme.is_none() && page.classic && page.boadilla;
    if boadilla {
        args.add("theme", string("Boadilla"));
    }
    for (name, bp, default) in [
        ("width", page.width, "160.0"),
        ("height", page.height, "90.0"),
        ("margin", left, "10.0"),
    ] {
        let dim = mm(bp);
        if if name == "margin" && boadilla {
            (left - page.em()).abs() > 1e-7
        } else {
            dim != default
        } {
            args.add(name, dim);
        }
    }
    if (left - right).abs() > 1e-7 {
        args.add("right", mm(right));
    }
    let size = if let Some(t) = theme.filter(|t| !t.precise() && page.standard()) {
        if t.rules.is_some() {
            10
        } else {
            line.split_whitespace()
                .nth(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(page.size)
        }
    } else {
        page.size
    };
    if size != 11 {
        args.add("size", size);
    }
    args.diff("jot", page.jot, 3.0);
    if foot != 4 && !(theme.is_none() && page.numbered && foot == 13) {
        args.add("foot", foot);
    }
    if page.align != 'c' {
        args.add("align", string(align(page.align)));
    }
    if let Some(t) = theme {
        if let Some(s) = &t.style {
            args.child("font", "slide_font", t.fonts(s, page));
            args.child("title", "title_style", t.headings(s));
            args.child("steps", "phases", t.steps(s));
        } else {
            args.add("basic", true);
            let mut fonts = Options::default();
            fonts.color("text", t.fg, [0; 3]);
            fonts.color("background", t.bg, [255; 3]);
            args.child("font", "slide_font", fonts);
            let mut title = Options::default();
            title.color("color", t.accent, [22, 54, 82]);
            args.child("title", "title_style", title);
        }
        args.child("header", "navigation", t.navigation());
        args.child("footer", "footline", t.footer_options());
    } else {
        if !boadilla {
            args.add("classic", true);
        }
        if page.title.seagull {
            args.add("colors", string("seagull"));
        }
        if page.title.bullet {
            args.add("bullets", string("dot"));
        }
        let mut title = Options::default();
        if page.title.bold {
            title.add("bold", true);
        }
        if let Some(continuation) = page.title.continuation {
            title.add("continuation", string(continuation));
        }
        if let Some(color) = page.title.color.or_else(|| {
            (!title.0.is_empty()).then_some(if page.title.seagull {
                [0; 3]
            } else {
                [51, 51, 179]
            })
        }) {
            title.add("color", ink(color));
        }
        args.child("title", "title_style", title);
        if page.numbered {
            args.add(
                "footer",
                if page.restart {
                    "frame_numbers(restart = true)"
                } else {
                    "frame_numbers {}"
                },
            );
        }
        let mut fonts = Options::default();
        if let Some(japanese) = page.japanese {
            fonts.add("japanese", string(japanese));
        }
        // Preserve the historical Yuami default for handwritten slides.
        // Only stock TeX input opts in to Beamer's math replacement.
        if page.sans_math {
            fonts.add("math", string("sansmath"));
        }
        args.child("font", "slide_font", fonts);
    }
    args.0.push("manuscript::get()".into());
    let insert = args.call("beamer", true);
    changes.push(Change {
        start: 0,
        end: 0,
        insert: if cover {
            "use std::mark::beamer::theme::{*, deck_title as title, presenter as author}\n"
        } else {
            "use std::mark::beamer::theme::*\n"
        }
        .into(),
    });
    changes.push(Change {
        start: prefix.len() - line.len(),
        end: prefix.len() + GET.len(),
        insert,
    });
    true
}
pub(in super::super) fn frame_command(
    page: Screen,
    theme: Option<&Theme>,
    n: usize,
    frame: super::super::paper::Frame,
    section: Option<&(String, String)>,
) -> String {
    let mut args = Options::default();
    if let Some((name, short)) = section {
        args.add("section", string(name));
        if !short.is_empty() && short != name {
            args.add("short", string(short));
        }
    }
    if let Some(t) = theme {
        if let Some(s) = &t.style {
            if let Some(name) = s.sections.get(&n).or_else(|| {
                t.rules
                    .as_ref()?
                    .tabs
                    .iter()
                    .rev()
                    .find(|p| p.0 == n)
                    .map(|p| &p.1)
            }) {
                args.add("section", string(name));
                if let Some((_, short)) = t
                    .rules
                    .as_ref()
                    .and_then(|r| r.tabs.iter().rev().find(|(at, _)| *at == n))
                    .filter(|(_, short)| short != name)
                {
                    args.add("short", string(short));
                }
            }
            if s.appendix.is_some_and(|k| k + 1 == n) {
                args.add("appendix", true);
            }
        }
        if t.style.is_none() {
            if let Some(rules) = &t.rules {
                if let Some((_, label)) = rules.tabs.iter().rev().find(|p| p.0 == n) {
                    args.add("section", string(label));
                }
                if rules.appendix.is_some_and(|k| k + 1 == n) {
                    args.add("appendix", true);
                }
            } else if let Some(tag) = t.tags.get(&n) {
                args.add("section", string(tag));
                if let Some(short) = tag.split_whitespace().next().filter(|label| *label != tag) {
                    args.add("short", string(short));
                }
            }
            if t.talk && t.restart && t.appendix.is_some_and(|k| k + 1 == n) {
                args.add("appendix", true);
            }
        }
    }
    if theme.is_none() && page.appendix.is_some_and(|k| k + 1 == n) {
        args.add("appendix", true);
    }
    if frame.plain || theme.is_some_and(|t| t.plain.contains(&n)) {
        args.add("plain", true);
    }
    if let Some(key) = frame.align.filter(|&key| key != page.align) {
        args.add("align", string(align(key)));
    }
    if let Some(fraction) = frame.fraction {
        args.add("breaks", true);
        args.diff("fraction", fraction, 0.95);
    }
    if args.0.is_empty() {
        r"\frame".into()
    } else {
        format!(r"\frame({})", args.0.join(", "))
    }
}

pub(in super::super) fn structural(cmd: &str) -> bool {
    matches!(
        cmd,
        "}" | r"\vfill()"
            | r"\sectionpage()"
            | r"\framebreak()"
            | r"\new_par()"
            | r"\centering()"
            | r"\raggedleft()"
            | r"\centered()"
            | r"\flush_left()"
            | r"\flush_right()"
            | r"\block_title()"
            | r"\block_body()"
            | r"\default_list_spacing()"
    ) || [
        r"\itemize",
        r"\enumerate",
        r"\thebibliography(",
        r"\list_spacing(",
        r"\slide_gap(",
        r"\vspace(",
        r"\vskip(",
        r"\parskip(",
        r"\columns",
        r"\column(",
        r"\fixed_column(",
        r"\rounded_title(",
        r"\rounded_body(",
    ]
    .iter()
    .any(|s| cmd.starts_with(s))
}

// The importer emits a separate size scope per paragraph, including
// paragraphs made only of temporary structural markers. Join adjacent
// prose runs on the original byte grid, before rebasing the map. Omit
// joins across any other edit, size change, container edge or drawing.
pub(in super::super) fn group_sizes(old: &str, edits: &mut Vec<Change>) {
    const FIT: &str = "\n\n\\fit(";
    edits.sort_by_key(|c| (c.start, c.end));
    let mut remove = vec![];
    let mut previous = None;
    for (at, _) in old.match_indices(FIT) {
        let value = at + FIT.len();
        let Some((n, content)) = old[value..].split_once("){\n\n") else {
            continue;
        };
        if n.len() > 2 || n.parse::<u8>().is_err() {
            continue;
        }
        let start = at + 2;
        let body = old.len() - content.len();
        let k = edits.partition_point(|c| c.start < start);
        let inside = k > 0 && edits[k - 1].end > start;
        if inside || edits.get(k).is_some_and(|c| c.start < body) {
            previous = None;
            continue;
        }
        if let Some((number, close)) = previous {
            if n == number && at == close + 2 && (k == 0 || edits[k - 1].end <= close) {
                remove.push(Change {
                    start: close,
                    end: body,
                    insert: "\n\n".into(),
                });
            }
        }
        previous = content.find("\n}").and_then(|end| {
            let text = &content[..end];
            (!text.contains(FIT) && !text.contains("\n{")).then_some((n, body + end))
        });
    }
    edits.extend(remove);
}
