//! Read literal Beamer header dimensions. TeX uses points, the panel
//! protocol uses integer PDF points and the text origin uses millipoints.
use super::super::{layout::points, paper::Screen};
use super::{color, group, plain_tag, rgb, Color};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

const PT: f64 = 72. / 72.27;
// In a beamercolorbox the local \fontsize groups end before \par.
// The lines inherit the outer frametitle font's baseline skip.
const BOX_BASELINE: f64 = 18. * PT;

struct Subtitle {
    size: f64,
    lead: f64,
    ink: Color,
    gap: f64,
    frames: BTreeSet<usize>,
}

pub(super) struct Style {
    screen: Screen,
    pub(super) parskip: i32,
    margin: f64,
    measure: f64,
    ipa: bool,
    liberation: bool,
    alphabet: Alphabet,
    pub(super) furniture: super::furniture::Furniture,
    size: f64,
    lead: f64,
    before: f64,
    below: f64,
    section: Option<(f64, f64, Color)>,
    subtitle: Option<Subtitle>,
    boxed: bool,
    title: Color,
    top: f64,
    rule: bool,
    pub(super) bars: Option<super::bars::Bars>,
    appendix: Option<usize>,
    sections: BTreeMap<usize, String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Alphabet {
    Math,
    NewTx,
    Sans,
    Serif,
}

// Beamer normally takes Latin variables from its sans face. In particular
// professionalfonts leaves the math font alone even with \setsansfont.
fn alphabet(mut source: &str) -> Alphabet {
    use super::super::{command, opaque, option};
    let mut serif = false;
    let mut main = false;
    let mut professional = false;
    let mut newtx = false;
    while let Some(i) = source.find(['\\', '%']) {
        let part = &source[i..];
        if let Some(rest) = opaque(part) {
            source = rest;
            continue;
        }
        let Some((cmd, tail)) = command(part) else {
            break;
        };
        source = tail;
        match cmd {
            "setmathfont" => return Alphabet::Math,
            "beamer@suppressreplacementstrue" => {
                professional = true;
                continue;
            }
            "setmainfont" => {
                main = true;
                continue;
            }
            "begin" if group(tail).is_some_and(|(s, _)| s == "document") => break,
            "documentclass" | "usefonttheme" | "usepackage" | "RequirePackage" => (),
            _ => continue,
        }
        let (opts, tail) = option(tail).unwrap_or(("", tail));
        let has = |key| opts.split(',').any(|s| s.trim() == key);
        let names = group(tail.trim_start()).map_or("", |p| p.0);
        for name in names.split(',').map(str::trim) {
            match (cmd, name) {
                ("documentclass", "beamer") if has("professionalfont") => professional = true,
                ("documentclass", "beamer") => serif = has("mathserif") || has("serif"),
                ("usefonttheme", "serif") => serif = !has("stillsansserifmath"),
                ("usefonttheme", "professionalfonts") => professional = true,
                ("usepackage" | "RequirePackage", "newtxmath") if opts.trim().is_empty() => {
                    newtx = true
                }
                (
                    "usepackage" | "RequirePackage",
                    "newtxmath" | "newpxmath" | "mathptmx" | "unicode-math" | "mathpazo",
                ) => return Alphabet::Math,
                _ => (),
            }
        }
    }
    if professional && newtx {
        return Alphabet::NewTx;
    }
    if professional || newtx {
        return Alphabet::Math;
    }
    match (serif, main) {
        (false, _) => Alphabet::Sans,
        (true, false) => Alphabet::Serif,
        (true, true) => Alphabet::Math,
    }
}

#[test]
fn slide_math_follows_beamers_font_replacement() {
    use Alphabet::*;
    assert_eq!(
        alphabet("\\setsansfont{Liberation Sans}%\\usefonttheme{professionalfonts}\n"),
        Sans
    );
    assert_eq!(alphabet(r"\usefonttheme[stillsansserifmath]{serif}"), Sans);
    assert_eq!(alphabet(r"\usefonttheme [onlymath] {serif}"), Serif);
    assert_eq!(alphabet(r"\usefonttheme{professionalfonts}"), Math);
    assert_eq!(alphabet(r"\documentclass[10pt,mathserif]{beamer}"), Serif);
    assert_eq!(alphabet(r"\usepackage{amsmath,newtxmath}"), Math);
    let pro = r"\usefonttheme{professionalfonts}";
    let tx = r"\usepackage{amsmath,newtxmath}";
    assert_eq!(alphabet(&format!("{pro}{tx}")), NewTx);
    assert_eq!(alphabet(&format!("{tx}{pro}")), NewTx);
    assert_eq!(
        alphabet(&format!(r"{pro}\usepackage[scaled=.9]{{newtxmath}}")),
        Math
    );
    assert_eq!(alphabet(r"\usefonttheme{serif}\setmainfont{Another}"), Math);
    assert_eq!(alphabet(r"\begin{document}\verb|\setmathfont|"), Sans);
}

pub(super) fn template<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    group(
        source
            .rsplit_once(&format!(r"\setbeamertemplate{{{name}}}"))?
            .1,
    )
    .map(|p| p.0)
}
fn space(part: &str) -> f64 {
    part.split(r"\vspace")
        .skip(1)
        .filter_map(|s| group(s.trim_start_matches('*')).and_then(|p| points(p.0)))
        .filter(|v| v.abs() <= 64.)
        .sum::<f64>()
        .clamp(-64., 64.)
}
fn dimensions(tail: &str) -> Option<(f64, f64)> {
    let value = |v: &str| {
        v.trim()
            .trim_end_matches("pt")
            .parse::<f64>()
            .ok()
            .filter(|n| (4.0..=60.).contains(n))
    };
    let (em, tail) = group(tail)?;
    Some((value(em)?, value(group(tail)?.0)?))
}
fn explicit(source: &str, text: &str) -> Option<(f64, f64)> {
    if let Some((_, tail)) = text.rsplit_once(r"\fontsize") {
        return dimensions(tail);
    }
    for frag in text.split('\\').skip(1) {
        let cmd = frag.split(|c: char| !c.is_ascii_alphabetic()).next()?;
        if cmd.is_empty() || !cmd.ends_with("font") {
            continue;
        }
        if let Some((_, tail)) = source.rsplit_once(&format!(r"\newcommand{{\{cmd}}}")) {
            let (def, _) = group(tail)?;
            if let Some((_, tail)) = def.split_once(r"\fontsize") {
                return dimensions(tail);
            }
        }
    }
    None
}
fn specified_color(source: &str, text: &str) -> Option<Color> {
    color(source, group(text.rsplit_once(r"\color")?.1)?.0)
}

impl Style {
    pub(super) fn read(
        source: &str,
        screen: Screen,
        fg: Color,
        accent: Color,
        rule: bool,
    ) -> Option<Self> {
        if !matches!(screen.size, 10 | 11) {
            return None;
        }
        let (margin, right) = screen.precise_margins();
        let measure = screen.width - margin - right;
        if measure < 100. {
            return None;
        }
        let ipa = source.contains("xeCJK") && source.contains("IPAexGothic");
        if !ipa && !source.contains("luatexja") {
            return None;
        }
        let title = template(source, "frametitle")?;
        let (prefix, suffix) = title.split_once(r"\insertframetitle")?;
        let boxed = prefix.contains(r"\begin{beamercolorbox}");
        let section = prefix.split_once(r"\insertsection").map(|(s, _)| {
            let (em, lead) = explicit(source, s).unwrap_or(if screen.size == 10 {
                (7., 8.)
            } else {
                (8., 9.5)
            });
            (em, lead, specified_color(source, s).unwrap_or(accent))
        });
        let last = prefix
            .rsplit_once(r"\insertsection")
            .map_or(prefix, |(_, t)| t);
        let (size, lead) = explicit(source, last).or_else(|| {
            (last.contains(r"\Large")
                || source
                    .split_once(r"\setbeamerfont{frametitle}")
                    .and_then(|p| group(p.1))
                    .is_some_and(|v| v.0.contains(r"\Large")))
            .then_some((14.4, 18.))
        })?;
        let title = specified_color(source, last)
            .or_else(|| {
                let (_, tail) = source.rsplit_once(r"\setbeamercolor{frametitle}")?;
                let val = group(tail)?
                    .0
                    .split(',')
                    .find_map(|s| s.trim().strip_prefix("fg="))?;
                color(source, val)
            })
            .unwrap_or(if rule { accent } else { fg });
        let before = space(prefix.split_once(r"\insertsection").map_or(prefix, |p| p.0));
        let below = space(suffix);
        let subtitle = suffix
            .split_once(r"\insertframesubtitle")
            .filter(|_| boxed && !rule && !ipa)
            .and_then(|(row, _)| {
                let (size, lead) = explicit(source, row)?;
                Some(Subtitle {
                    size,
                    lead,
                    ink: specified_color(source, row).unwrap_or(title),
                    gap: space(row),
                    frames: BTreeSet::new(),
                })
            });
        let top = if rule {
            // A horizontal section navigator consists of a filled progress
            // strip and a head/foot box. ex belongs to the small head font.
            let head = template(source, "headline").unwrap_or("");
            let strip = head
                .split_once(r"(\paperwidth,")
                .and_then(|p| p.1.split_once(')'))
                .and_then(|p| points(p.0))
                .unwrap_or(0.);
            let ex = if ipa { 0.5127 } else { 0.4444 } * 6. * PT;
            strip
                + ["ht=", "dp="]
                    .iter()
                    .filter_map(|k| {
                        head.split_once(k)?
                            .1
                            .split([',', ']'])
                            .next()?
                            .strip_suffix("ex")?
                            .parse::<f64>()
                            .ok()
                    })
                    .sum::<f64>()
                    * ex
        } else {
            0.
        };
        if !top.is_finite() || !(0.0..60.).contains(&top) {
            return None;
        }
        let gap = if section.is_some() { space(last) } else { 0. };
        let liberation = source.contains(r"\setsansfont{Liberation Sans}");
        let furniture = super::furniture::Furniture::read(source, screen, ipa, accent);
        let parskip = super::super::slide_spacing::preamble(source, screen.size);
        let mut style = Self {
            screen,
            parskip,
            margin,
            measure,
            ipa,
            liberation,
            alphabet: alphabet(source),
            furniture,
            size,
            lead,
            before,
            below,
            section,
            subtitle,
            boxed,
            title,
            top,
            rule,
            bars: if !rule && boxed {
                super::bars::Bars::read(source)
            } else {
                None
            },
            appendix: None,
            sections: Default::default(),
        };
        if let Some((_, v, _)) = &mut style.section {
            *v = if style.subtitle.is_some() {
                BOX_BASELINE + gap
            } else {
                (*v + 8.) * PT + gap
            };
        }
        Some(style)
    }
    pub(super) fn observe(&mut self, n: usize, cmd: &str, tail: &str) {
        match cmd {
            "appendix" => {
                self.appendix.get_or_insert(n);
            }
            "section" => {
                if let Some((v, _)) =
                    group(super::super::skip_option(tail)).filter(|p| plain_tag(p.0))
                {
                    self.sections.insert(n + 1, v.trim().to_string());
                }
            }
            _ => (),
        }
    }
    fn phase(&self, n: usize) -> usize {
        self.sections.range(..=n).count()
    }
    pub(super) fn bar_code(&self) -> Option<String> {
        let mut code = String::new();
        self.bars.as_ref()?.paint(
            &mut code,
            self.screen.width,
            self.screen.height,
            self.margin,
            self.measure,
        );
        Some(code)
    }
    pub(super) fn bar_args(&self, n: usize, total: usize, plain: bool) -> Option<String> {
        self.bars.as_ref()?;
        let phase = self.phase(n);
        if plain {
            return Some(",-1".into());
        }
        if !(1..=2).contains(&phase) {
            return Some(",0".into());
        }
        let (&start, _) = self.sections.range(..=n).next_back()?;
        let last = self
            .sections
            .range(n + 1..)
            .next()
            .map_or(total, |(&next, _)| next - 1);
        let portion = (n - start + 1) as f64 / (last - start + 1) as f64;
        let end = self.margin + 0.5 * self.measure * (phase as f64 - 1. + portion);
        Some(format!(",{:.0}", 100. * end))
    }
    fn head(&self, n: usize) -> f64 {
        if let Some(bars) = &self.bars {
            return if (1..=2).contains(&self.phase(n)) {
                bars.total
            } else {
                bars.top
            };
        }
        if self.appendix.is_some_and(|a| n > a) {
            0.
        } else {
            self.top
        }
    }
    pub(super) fn face(&self, bold: bool) -> &'static str {
        if self.ipa {
            "ipa"
        } else if self.liberation {
            if bold {
                "ja-latin-bold"
            } else {
                "ja-latin"
            }
        } else if bold {
            "ja-bold"
        } else {
            "ja"
        }
    }
    fn heights(&self, n: usize) -> (f64, Option<f64>) {
        let mut y = self.head(n) + self.before;
        let mut section_y = None;
        if let Some((em, skip, _)) = self.section {
            if self.subtitle.is_some() {
                // Beamer packs the colour box after a 1pt lineskip. The
                // section group produces a line even with an empty label.
                let present = self.sections.range(..=n).next_back().is_some();
                y += PT;
                if present {
                    y += em * 0.962216 * 0.88 * PT;
                    section_y = Some(y);
                }
                return (y + skip, section_y);
            }
            if self.sections.range(..=n).next_back().is_some() {
                y += if self.boxed {
                    em * 0.962216 * PT
                } else {
                    self.lead * PT
                };
                section_y = Some(y);
                y += if self.boxed { skip } else { self.lead * PT };
                return (y, section_y);
            }
        }
        (
            // A single title in a beamercolorbox still takes the whole
            // baseline skip. Only the two-row template reserves half the
            // leading when its section row is omitted.
            y + if self.boxed && self.section.is_some() {
                self.size * PT + 0.5 * (self.lead - self.size) * PT
            } else {
                self.lead * PT
            },
            section_y,
        )
    }
    pub(super) fn subtitle(&mut self, n: usize) -> Option<String> {
        let baseline = self.heights(n).0;
        let subtitle = self.subtitle.as_mut()?;
        if !subtitle.frames.insert(n) {
            return None;
        }
        let (size, lead, gap) = (subtitle.size, subtitle.lead, subtitle.gap);
        let [r, g, b] = subtitle.ink;
        let x = self.margin as usize;
        let w = (self.measure.ceil() as usize).min(self.screen.width as usize - x);
        let tag = self.tag(size, lead, baseline + BOX_BASELINE + gap, false);
        Some(format!(
            r#"\tex_strip({x},{w},110,"{tag}")[\textcolor({r},{g},{b})["#
        ))
    }
    pub(super) fn heading(&self, n: usize) -> (String, &'static str) {
        let mut s = String::new();
        let (y, label) = self.heights(n);
        if let Some(bars) = self
            .bars
            .as_ref()
            .filter(|_| (1..=2).contains(&self.phase(n)))
        {
            for (i, text) in bars.phases.iter().enumerate() {
                let active = i + 1 == self.phase(n);
                let ink = if active { bars.active } else { bars.other };
                let x = self.margin + self.measure * 0.5 * i as f64;
                let tag = format!(
                    "{} {:.0} 9000 {:.0} {:.0}",
                    self.face(active),
                    1000. * bars.size,
                    x.fract() * 1000.,
                    1000. * bars.baseline
                );
                let _ = writeln!(
                    s,
                    r#"\tex_label({},"{tag}","{text}",{})"#,
                    x as usize,
                    rgb(ink)
                );
                s.push('\n');
            }
        }
        if let (Some(b), Some((em, _, ink)), Some((_, name))) =
            (label, self.section, self.sections.range(..=n).next_back())
        {
            let tag = self.tag(em, em * 1.25, b, false);
            let _ = writeln!(
                s,
                r#"\tex_label({},"{tag}","{name}",{})"#,
                self.margin as usize,
                rgb(ink)
            );
            s.push('\n');
        }
        let tag = self.tag(self.size, self.lead, y, true);
        let _=write!(s,"\\place(x={},y=0,width={},height=110,wrap=false){{\n\n\\tex_face(\"{tag}\"){{\n\n\\tex_banner[",self.margin as usize,(self.measure.ceil() as usize).min(self.screen.width as usize - self.margin as usize));
        (s, "]\n\n}\n\n}\n\n")
    }
    fn tag(&self, size: f64, lead: f64, y: f64, bold: bool) -> String {
        format!(
            "{} {:.0} {:.0} {:.0} {:.0}",
            self.face(bold),
            size * 1000.,
            lead * 1000.,
            self.margin.fract() * 1000.,
            y.clamp(1., 100.) * 1000.
        )
    }
    pub(super) fn block_measure(&self) -> (u32, u32) {
        (
            (self.margin * 1000.).round() as u32,
            (self.measure * 1000.).round() as u32,
        )
    }
    pub(super) fn body(&self, n: usize, titled: bool, plain: bool, align: char) -> String {
        let em = if self.screen.size == 10 { 10. } else { 10.95 };
        let top = if !titled {
            if plain {
                0.
            } else {
                self.head(n)
            }
        } else if self.rule {
            self.heights(n).0 + self.below + 13.6 * PT + 0.25 * em * PT
        } else if let Some(row) = self.subtitle.as_ref().filter(|s| s.frames.contains(&n)) {
            // The subtitle replaces the title as the last (deepest) line.
            // Both explicit vertical skips are already in self.below.
            self.heights(n).0
                + self.below
                + BOX_BASELINE
                + (0.25 * em + 0.12 * 0.962216 * row.size) * PT
        } else {
            self.heights(n).0 + self.below + (0.25 * em + 0.12 * 0.962216 * self.size) * PT
        };
        let h = self.screen.height;
        let bottom = if plain {
            h
        } else if self.rule {
            h - (4. + 4.6 * 6. * 0.5283) * PT
        } else if let Some((_, _, depth)) = self.bars.as_ref().and_then(|b| b.foot) {
            h - 4. * PT - depth
        } else {
            self.furniture.text_bottom().unwrap_or(h - 4. * PT)
        };
        format!(
            "\n\\tex_flow(\"{}{} {}000 12000 {:.0} 0 left flow width {:.0} {:.0} {:.0} {align}\"){{\n\n",
            self.face(false),
            match self.alphabet {
                Alphabet::NewTx => "-newtx",
                Alphabet::Sans if self.liberation => "-sansmath",
                Alphabet::Serif if self.liberation || self.ipa => "-serifmath",
                _ => "",
            },
            self.screen.size,
            self.margin.fract() * 1000.,
            self.measure * 1000.,
            top * 1000.,
            bottom * 1000.
        )
    }
    pub(super) fn helpers(&self, helper: &mut String, labels: [Color; 2]) {
        let _ = writeln!(
            helper,
            "my tex_item_ink = {}\nmy tex_number_ink = {}",
            rgb(labels[0]),
            rgb(labels[1])
        );
        let _ = writeln!(
            helper,
            r#"my tex_default_spacing = " s {} 0 0 0 0 0 0 0""#,
            self.parskip
        );
        helper.push_str(r#"my tex_spacing(info:str) = rows {items:[span {font:standard,kind:"tex-spacing",content:info,target:cite "" ""}],}
my tex_flex() = rows {items:[span {font:standard,kind:"tex-flex",content:"",target:cite "" ""}],}
my tex_new_par() = rows {items:[span {font:standard,kind:"tex-par",content:"",target:cite "" ""}],}
my tex_align(side:str) = rows {items:[span {font:standard,kind:"tex-align",content:side,target:cite "" ""}],}
my tex_gap(n:int) = rows {items:[span {font:standard,kind:"tex-gap",content:n.show,target:cite "" ""}],}
my tex_column(info:str) = rows {items:[span {font:standard,kind:"tex-column",content:info,target:cite "" ""}],}
my tex_clean(body:rows) = {
    my $out:list span = []
    for p in body.items:
        if p.kind == "tex-spacing" or p.kind == "tex-column" or p.kind == "tex-flex" or p.kind == "tex-gap" or p.kind == "tex-align" or p.kind == "tex-par": ()
        else: &out = $out + [p]
    rows {items:$out,}
}
my tex_flow(tag:str,d: _ -> [typography] rows) = {
    my $out:list span = []
    my $stretch = 0
    my $spacing = tex_default_spacing
    my $column = ""
    my $paragraph = ""
    my $gap = "0"
    my $side = "l"
    my $placed = 0
    my parts = (fragment d).items
    my $total = 0
    for p in parts:
        if p.kind == "tex-flex": &total = $total + 1
        else: ()
    for p in parts:
        if p.kind == "place-start":
            &placed = $placed + 1
            &out = $out + [p]
        else if p.kind == "place-end":
            &placed = $placed - 1
            &out = $out + [p]
        else if $placed > 0: &out = $out + [p]
        else if p.kind == "tex-column": &column = p.content
        else if p.kind == "tex-par": &paragraph = " new-par"
        else if p.kind == "tex-spacing": &spacing = p.content
        else if p.kind == "tex-gap": &gap = p.content
        else if p.kind == "tex-align": &side = p.content
        else if p.kind == "tex-flex":
            &stretch = $stretch + 1
        else if p.kind == "paragraph" or p.kind == "display":
            &out = $out + [span {font:p.font,kind:p.kind,content:p.content,target:cite "layout" ("slide-v1 " + tag + " " + $stretch.show + " " + $total.show + " " + $gap + " " + $side + $spacing + " " + p.font.size.show + $paragraph + $column)}]
            &gap = "0"
            &paragraph = ""
        else: &out = $out + [p]
    rows {items:$out,}
}
my tex_bullet(n:int) =
    my ink = if n == 0: tex_item_ink else: tex_number_ink
    my text = color((paper {site:"",}).render_inline (if n == 0: "▶" else: n.show + "."),ink)
    phrase {items:text.items + glue(500).items,}
"#);
        let _ = writeln!(helper, "my tex_page_width = {}", self.screen.width as usize);
        helper.push_str(r#"my tex_slide(tag: str, body: rows) =
    my parts = body.items.map: \p ->
        if p.kind == "paragraph" or p.kind == "display":
            span {font:p.font,kind:p.kind,content:p.content,target:cite "layout" ("slide-v1 " + tag)}
        else: p
    rows {items:parts,}
my tex_face(tag:str, d: _ -> [typography] rows) = tex_slide tag: fragment d
my tex_caption_text(s:str,c:rgb) = color((paper {site:"",}).render_inline s,c)
my tex_strip(x:int,w:int,h:int,tag:str,d: _ -> [typography] phrase) =
    my f = paper {site:"",}
    my body = tex_slide tag: f.render_block: d(f)
    place(x=x,y=0,width=w,height=h,wrap=false,'{\body;})
my tex_label(x:int,tag:str,s:str,c:rgb) =
    my line = color((paper {site:"",}).render_inline s,c)
    my body = tex_slide tag: (paper {site:"",}).render_block line
    place(x=x,y=0,width=tex_page_width-x,height=110,wrap=false,'{\body;})
"#);
        let _=writeln!(helper,"my tex_banner(d: _ -> [typography] phrase) = color(with_size(d(paper {{site:\"\",}}),{}), {})",self.size.round()as usize,rgb(self.title));
    }
    pub(super) fn rule_position(&self, n: usize) -> (usize, usize, usize) {
        let y =
            self.heights(n).0 + self.below + if self.screen.size == 10 { 12. } else { 13.6 } * PT;
        (
            (self.margin * 100.).round() as usize,
            ((self.margin + self.measure) * 100.).round() as usize,
            (y * 100.).round() as usize,
        )
    }
}
