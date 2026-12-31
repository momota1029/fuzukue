//! Beamer's stock is not determined by the aspect ratio alone.
//! Read literal class and geometry dimensions, in source order.
use super::{finish::Change, group, layout::points, option, strip_comments};

#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub width: f64,
    pub height: f64,
    pub size: usize,
    pub classic: bool,
    pub sans_math: bool,
    pub boadilla: bool,
    pub jot: f64,
    pub title: super::theme::StockTitle,
    pub numbered: bool,
    pub appendix: Option<usize>,
    pub restart: bool,
    pub author_year: Option<&'static str>,
    pub japanese: Option<&'static str>,
    pub(super) align: char,
    left: f64,
    right: f64,
    pub(super) text_only: bool,
}

const CM: f64 = 72.0 / 2.54;

impl Default for Screen {
    fn default() -> Self {
        Self {
            width: 16.0 * CM,
            height: 9.0 * CM,
            size: 11,
            classic: false,
            sans_math: false,
            boadilla: false,
            jot: 3.0,
            title: Default::default(),
            numbered: false,
            appendix: None,
            restart: false,
            author_year: None,
            japanese: None,
            align: 'c',
            left: CM,
            right: CM,
            text_only: false,
        }
    }
}

fn paper(ratio: &str) -> Option<(f64, f64)> {
    Some(match ratio {
        "2013" => (14.0, 9.1),
        "1610" => (16.0, 10.0),
        "169" => (16.0, 9.0),
        "149" => (14.0, 9.0),
        "54" => (12.5, 10.0),
        "43" => (12.8, 9.6),
        "32" => (13.5, 9.0),
        "141" => (14.85, 10.5),
        _ => {
            let id = ratio.parse::<u32>().ok()?;
            let step = if id < 1000 { 10 } else { 100 };
            let (a, b) = (id / step, id % step);
            if a == 0 || b == 0 {
                return None;
            }
            (9.6 * a as f64 / b as f64, 9.6)
        }
    })
}

// A structured XeTeX export carries the Japanese family in the sans
// declaration. Older pTeX exports also have explicit inter-script glue.
// Neither a package name alone nor a command inside a definition suffices.
fn xe_face(preamble: &str) -> Option<&'static str> {
    let mut loaded = false;
    let mut face = None;
    let mut ptex = false;
    for (_, name, tail) in super::document_commands(preamble) {
        match name {
            "usepackage" | "RequirePackage" => {
                let packages = group(super::skip_option(tail))?.0;
                loaded |= packages.split(',').any(|s| s.trim() == "xeCJK");
            }
            "setCJKsansfont" if loaded => {
                let (args, tail) = option(tail)?;
                let (font, rest) = group(tail)?;
                if rest.trim_start().starts_with('[') {
                    return None;
                }
                let mut scale = false;
                for attr in args.split(',') {
                    let (key, value) = attr.split_once('=')?;
                    match (key.trim(), value.trim()) {
                        ("Scale", "0.962216") => scale = true,
                        ("BoldFont", "HaranoAjiGothic-Medium" | "HaranoAjiGothic-Medium.otf") => {}
                        _ => return None,
                    }
                }
                if !scale {
                    return None;
                }
                face = match font.trim() {
                    "HaranoAjiMincho-Regular" | "HaranoAjiMincho-Regular.otf" => Some("mincho"),
                    "HaranoAjiGothic-Medium" | "HaranoAjiGothic-Medium.otf" => Some("medium"),
                    _ => None,
                };
            }
            "xeCJKsetup" if loaded => {
                let settings = group(tail)?.0;
                ptex = settings.split_whitespace().collect::<String>()
                    == r"CJKspace=true,CJKecglue=\hskip.25em\relax";
            }
            _ => {}
        }
    }
    match face {
        Some("mincho") if ptex => Some("ptex"),
        _ => face,
    }
}

// LuaTeX-ja chooses the main Japanese family independently of
// Beamer's Latin sans family. A single specified face stays medium
// when the surrounding Latin text changes to bold.
fn japanese_face(preamble: &str) -> Option<&'static str> {
    if preamble.contains("xeCJK") && preamble.contains(r"\setCJKsansfont") {
        if let Some(face) = xe_face(preamble) {
            return Some(face);
        }
    }
    // pLaTeX/upLaTeX do not switch the Japanese family when Beamer
    // selects sans-serif Latin. A bold run still selects Gothic.
    if preamble.contains("dvipdfmx")
        && ![
            "luatexja",
            "xeCJK",
            r"\kanjifamilydefault",
            r"\gtfamily",
            r"\gtdefault",
            "pxchfon",
        ]
        .iter()
        .any(|s| preamble.contains(s))
    {
        return Some("ptex");
    }
    if !preamble.contains("luatexja") || preamble.contains("luatexja-preset") {
        return None;
    }
    let gothic = preamble.contains(r"\gtdefault");
    let key = if gothic {
        r"\setsansjfont"
    } else {
        r"\setmainjfont"
    };
    if !preamble.contains(key) {
        return (!gothic
            && !preamble.contains(r"\kanjifamilydefault")
            && !preamble.contains(r"\gtfamily"))
        .then_some("mincho");
    }
    let mut face = None;
    for rest in preamble.split(key).skip(1) {
        let (attrs, tail) = option(rest.trim_start()).unwrap_or(("", rest));
        if attrs.contains("BoldFont") || attrs.contains("FakeBold") {
            return None;
        }
        let (name, _) = group(tail.trim_start())?;
        match name.trim().trim_end_matches(".otf") {
            "HaranoAjiGothic-Medium" => face = Some("medium"),
            "HaranoAjiMincho-Regular" => face = Some("mincho"),
            _ => {}
        }
    }
    face
}

impl Screen {
    pub(super) fn read(source: &str) -> Self {
        let clean = strip_comments(source);
        let mut page = Self::default();
        let preamble = clean.split(r"\begin{document}").next().unwrap_or_default();
        page.japanese = japanese_face(preamble);
        if let Some(pt) = super::jsclasses::setting(preamble, r"\setlength", r"\jot")
            .and_then(points)
            .map(|bp| bp * 72.27 / 72.)
            .filter(|pt| (0.0..=72.0).contains(pt))
        {
            page.jot = pt;
        }
        page.title = super::theme::StockTitle::read(preamble);
        page.numbered = super::theme::choice(preamble, "footline") == Some("frame number");
        page.restart = preamble.contains("appendixnumberbeamer");
        page.author_year = super::manual::author_year(preamble);
        if let Some((_, args)) = clean.split_once(r"\documentclass") {
            let (options, tail) = option(args).unwrap_or(("", args));
            if group(tail).is_some_and(|p| p.0 == "beamer") {
                let mut ratio = "43";
                // A columns environment chooses its own width. Changing
                // its outer margins must not change the surrounding deck.
                let standard = clean.split(r"\usetheme").skip(1).all(|tail| {
                    match group(super::skip_option(tail)).map(|(name, _)| name.trim()) {
                        Some("default") => true,
                        Some("Boadilla") => page.numbered,
                        _ => false,
                    }
                });
                page.classic = standard
                    && ![
                        r"\useoutertheme",
                        r"\setbeamertemplate{frametitle}",
                        r"\setbeamercolor{normal text}",
                        "talkstyle}",
                    ]
                    .iter()
                    .any(|s| clean.contains(s));
                for arg in options.split(',').map(str::trim) {
                    if matches!(arg, "c" | "t" | "b" | "s") {
                        page.align = arg.chars().next().unwrap();
                    }
                    page.text_only |= arg == "onlytextwidth";
                    if let Some(("aspectratio", value)) =
                        arg.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
                    {
                        ratio = value;
                    }
                    if let Some(n) = arg
                        .strip_suffix("pt")
                        .and_then(|s| s.parse::<usize>().ok())
                        .filter(|n| (8..=20).contains(n))
                    {
                        page.size = n;
                    }
                }
                if let Some((w, h)) = paper(ratio) {
                    page.set_dimensions(w * CM, h * CM);
                }
            }
        }
        for (at, _) in clean.match_indices('\\') {
            let tail = &clean[at..];
            if let Some(args) = tail.strip_prefix(r"\usetheme") {
                if let Some(("Boadilla", _)) = group(super::skip_option(args)) {
                    page.boadilla = true;
                    page.left = page.em();
                    page.right = page.em();
                }
            }
            if let Some((opts, _)) = tail.strip_prefix(r"\setbeamersize").and_then(group) {
                for (name, d) in opts.split(',').filter_map(|s| s.split_once('=')) {
                    if let Some(length) = points(d).filter(|n| (0.0..=100.).contains(n)) {
                        match name.trim() {
                            "text margin left" => page.left = length,
                            "text margin right" => page.right = length,
                            _ => {}
                        }
                    }
                }
            }
            let args = if let Some(s) = tail.strip_prefix(r"\geometry").and_then(group) {
                s.0
            } else if let Some(s) = tail.strip_prefix(r"\usepackage") {
                let (opts, rest) = option(s).unwrap_or(("", s));
                match group(rest).map(|p| p.0) {
                    Some(name) if name == "talkstyle" || name.ends_with("/talkstyle") => {
                        page.set_dimensions(17.6 * CM, 9.9 * CM);
                        continue;
                    }
                    Some("geometry") => opts,
                    _ => continue,
                }
            } else {
                continue;
            };
            for (key, value) in args.split(',').filter_map(|s| s.split_once('=')) {
                let Some(d) = points(value.trim().trim_matches(['{', '}'])) else {
                    continue;
                };
                match key.trim() {
                    "paperwidth" => page.set_dimensions(d, page.height),
                    "paperheight" => page.set_dimensions(page.width, d),
                    _ => {}
                }
            }
        }
        page.classic &= matches!(page.size, 8..=12) && page.left + page.right < page.width - 45.;
        // Boadilla with the frame-number footline also uses the stock
        // Beamer math replacement unless the font theme overrides it.
        page.sans_math = page.classic && super::theme::stock_sans_math(preamble);
        page
    }
    fn set_dimensions(&mut self, w: f64, h: f64) {
        if (144.0..=2000.0).contains(&w) && (120.0..=2000.0).contains(&h) {
            self.width = w;
            self.height = h;
        }
    }
    pub(super) fn standard(&self) -> bool {
        (self.width - Self::default().width).abs() < 0.0005
            && (self.height - Self::default().height).abs() < 0.0005
            && matches!(self.size, 10 | 11)
    }
    pub(super) fn writer(
        &self,
        old: &str,
        margins: Option<(usize, usize)>,
        changes: &mut Vec<Change>,
    ) {
        let Some((p, _)) = old.split_once(" manuscript::get()") else {
            return;
        };
        let line = p.rsplit('\n').next().unwrap_or("");
        let (left, right, foot) = if line == "write_presentation" {
            (28, 28, 4)
        } else if let Some(s) = line.strip_prefix("write_configured ") {
            let v = s
                .split_ascii_whitespace()
                .filter_map(|s| s.parse::<usize>().ok())
                .collect::<Vec<_>>();
            let [_, l, r, f] = v[..] else { return };
            (l, r, f)
        } else {
            return;
        };
        let w = self.width.floor() as usize;
        let h = self.height.floor() as usize;
        let (l, r) = margins.filter(|(l, r)| l + r < w).unwrap_or((left, right));
        let insert = format!(
            "write_screen {:.6} {:.6} {w} {h} {} {l} {r} {foot}",
            self.width, self.height, self.size
        );
        changes.push(Change {
            start: p.len() - line.len(),
            end: p.len(),
            insert,
        });
    }

    pub(super) fn precise_margins(&self) -> (f64, f64) {
        (self.left, self.right)
    }
    /// The infolines outer theme sets both margins to one class em.
    pub(super) fn em(self) -> f64 {
        let optical = matches!(self.japanese, None | Some("ptex"));
        (match self.size {
            8 if optical => 8.50012,
            9 if optical => 9.24994,
            11 => 10.95,
            12 if optical => 11.74988,
            other => other as f64,
        }) * 72.
            / 72.27
    }
    pub(super) fn margins(&self) -> (usize, usize) {
        (self.left as usize, self.right as usize)
    }
    /// A literal graphic is placed in the lower part of the current
    /// sheet. The PDF painter preserves its aspect ratio in this box.
    pub(super) fn image_box(&self, options: &str, ruled: bool) -> (usize, usize, usize, usize) {
        let page = self.width.floor() as usize;
        let (mut left, mut right) = self.margins();
        if left + right + 1 >= page {
            (left, right) = (page / 16, page / 16);
        }
        let available = page - left - right;
        let top = (self.height * if ruled { 121. } else { 108. } / 255.).round() as usize;
        let bottom = (self.height * 234. / 255.).round() as usize;
        let mut width = available;
        let mut height = bottom - top;
        let dimension = |value: &str| {
            let value = value.trim().trim_matches(['{', '}']);
            for (unit, base) in [
                (r"\linewidth", available as f64),
                (r"\textwidth", available as f64),
                (r"\columnwidth", available as f64),
                (r"\paperwidth", self.width),
                (r"\paperheight", self.height),
            ] {
                if let Some(f) = value.strip_suffix(unit).map(str::trim) {
                    return Some(if f.is_empty() {
                        base
                    } else {
                        f.parse::<f64>().ok()? * base
                    });
                }
            }
            points(value)
        };
        for (key, value) in options.split(',').filter_map(|s| s.split_once('=')) {
            let Some(size) = dimension(value).filter(|n| n.is_finite() && *n > 0.) else {
                continue;
            };
            match key.trim() {
                "width" => width = (size.round() as usize).clamp(1, available),
                "height" | "totalheight" => height = (size.round() as usize).clamp(1, bottom - top),
                _ => {}
            }
        }
        (
            left + (available - width) / 2,
            top + (bottom - top - height) / 2,
            width,
            height,
        )
    }
    /// The generic importer has already placed its columns on the stock
    /// 16:9 grid. Translate both edges with one mapping so adjacent columns
    /// still meet, without rescaling any glyph or vertical line pitch.
    pub(super) fn columns(
        &self,
        content: &str,
        start: usize,
        margins: (usize, usize),
        changes: &mut Vec<Change>,
    ) {
        let (l, r) = margins;
        let width = self.width as usize;
        let depth = self.height as usize;
        if l + r >= width {
            return;
        }
        let edge = |x: usize| {
            l + ((x.saturating_sub(l)) * (width - l - r) + (453 - l - r) / 2) / (453 - l - r)
        };
        for (at, prefix) in content.match_indices(r"\place(x=") {
            let raw = &content[at + prefix.len()..];
            let Some((opts, _)) = raw.split_once(",wrap=false)") else {
                continue;
            };
            let Some((x, rest)) = opts.split_once(",y=36,width=") else {
                continue;
            };
            let Some((w, h)) = rest.split_once(",height=") else {
                continue;
            };
            let (Ok(x), Ok(w), Ok(h)) =
                (x.parse::<usize>(), w.parse::<usize>(), h.parse::<usize>())
            else {
                continue;
            };
            if x > 453 || w > 453 - x || h > 219 {
                continue;
            }
            let a = edge(x).min(width - 1);
            let b = edge(x + w).clamp(a + 1, width);
            let at = start + at + prefix.len();
            let h = depth.saturating_sub(255 - h).max(1);
            changes.push(Change {
                start: at,
                end: at + opts.len(),
                insert: format!("{a},y=36,width={},height={h}", b - a),
            });
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Frame {
    pub(super) plain: bool,
    pub(super) align: Option<char>,
    pub(super) fraction: Option<f64>,
}
impl Frame {
    // Capture the last alignment before the importer strips frame options.
    pub(super) fn read(tail: &str) -> Self {
        let align = option(tail).and_then(|(args, _)| {
            args.split(',')
                .rev()
                .map(str::trim)
                .find(|key| matches!(*key, "c" | "b" | "t" | "s"))
                .and_then(|word| word.chars().next())
        });
        let plain = option(tail).is_some_and(|(v, _)| v.split(',').any(|s| s.trim() == "plain"));
        let fraction = option(tail).and_then(|(args, _)| {
            args.split(',').rev().find_map(|arg| {
                let (key, value) = arg.split_once('=').unwrap_or((arg, ""));
                if key.trim() != "allowframebreaks" {
                    return None;
                }
                let raw = group(value).map_or(value, |(v, _)| v).trim();
                Some(
                    raw.parse::<f64>()
                        .ok()
                        .filter(|v| (0.0001..=1.).contains(v))
                        .unwrap_or(0.95),
                )
            })
        });
        Self {
            align,
            plain,
            fraction,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stock_beamer_without_a_math_override_requests_sans() {
        let plain = r"\documentclass{beamer}";
        let read = |p: &str| Screen::read(&format!("{plain}\n{p}")).sans_math;
        assert!(read(""));
        assert!(read(r"\usetheme{default}%\usefonttheme{professionalfonts}"));
        assert!(read(r"\usefonttheme[stillsansserifmath]{serif}"));
        let numbered = r"\usetheme{Boadilla}\setbeamertemplate{footline}[frame number]";
        assert!(read(numbered));
        assert!(!read(&format!(
            r"{numbered}\usefonttheme[onlymath]{{serif}}"
        )));
        for prefix in [
            r"\usefonttheme[onlymath]{serif}",
            r"\usefonttheme{professionalfonts}",
            r"\usepackage{amsmath,newtxmath}",
            r"\setmathfont{Latin Modern Math}",
            r"\usetheme{Madrid}",
            r"\usetheme{Boadilla}",
        ] {
            assert!(!read(prefix), "{prefix}");
        }
        assert!(!Screen::read(r"\documentclass[mathserif]{beamer}").sans_math);
        assert!(!Screen::read(r"\documentclass{article}").sans_math);
        let ja = Screen::read(r"\documentclass[dvipdfmx]{beamer}");
        assert_eq!(ja.japanese, Some("ptex"));
        assert!(ja.sans_math);
    }

    #[test]
    fn numbered_decks_keep_their_font_and_margin_on_reimport() {
        let setup = r"\documentclass[8pt]{beamer}
\usetheme{Boadilla}
\setbeamertemplate{footline}[frame number]
\usepackage{xeCJK}
\setCJKsansfont[Scale=0.962216,BoldFont=HaranoAjiGothic-Medium.otf]{HaranoAjiMincho-Regular.otf}";
        let legacy = r"\xeCJKsetup{CJKspace=true,CJKecglue=\hskip .25em\relax}";
        let screen = |extra: &str| Screen::read(&format!("{setup}\n{extra}"));
        let mincho = screen("");
        assert_eq!(mincho.japanese, Some("mincho"));
        assert!((mincho.left - 8. * 72. / 72.27).abs() < 1e-5);
        let old = screen(legacy);
        assert_eq!(old.japanese, Some("ptex"));
        assert!((old.left - 8.50012 * 72. / 72.27).abs() < 1e-5);
        assert_eq!(screen(&format!("% {legacy}")).japanese, Some("mincho"));
        assert_eq!(
            screen(&format!(r"\newcommand{{\demo}}{{{legacy}}}")).japanese,
            Some("mincho")
        );
        assert_eq!(screen(r"\setCJKsansfont{AnotherFont}").japanese, None);
        assert_eq!(
            Screen::read(&setup.replace("HaranoAjiMincho-Regular", "HaranoAjiGothic-Medium"))
                .japanese,
            Some("medium")
        );
        assert_eq!(
            Screen::read(&setup.replace("0.962216", "1.0")).japanese,
            None
        );
        let explicit = screen(r"\setbeamersize{text margin left=15bp}");
        assert!((explicit.left - 15.).abs() < 1e-5);
    }

    #[test]
    fn japanese_face_is_independent_of_latin_heading_weight() {
        let ptex = r"\documentclass[11pt,dvipdfmx]{beamer}";
        assert_eq!(Screen::read(ptex).japanese, Some("ptex"));
        assert_eq!(
            Screen::read(&format!(
                r"{ptex}\renewcommand{{\kanjifamilydefault}}{{\gtdefault}}"
            ))
            .japanese,
            None
        );
        let base = r"\documentclass{beamer}
\usepackage{luatexja-fontspec}
\setsansjfont[BoldFont=HaranoAjiGothic-Bold]{HaranoAjiGothic-Regular}";
        let read = |s: &str| Screen::read(&format!("{base}\n{s}")).japanese;
        assert_eq!(read(""), Some("mincho"));
        assert_eq!(
            read(r"\setmainjfont{HaranoAjiGothic-Medium.otf}"),
            Some("medium")
        );
        assert_eq!(
            read(r"\setmainjfont[BoldFont=HaranoAjiGothic-Bold]{HaranoAjiGothic-Medium}"),
            None
        );
        assert_eq!(
            read(r"\renewcommand{\kanjifamilydefault}{\gtdefault}"),
            None
        );
        assert_eq!(
            read(r"\begin{document}\setmainjfont{HaranoAjiGothic-Medium}"),
            Some("mincho")
        );
        assert_eq!(
            read(r"%\setmainjfont{HaranoAjiGothic-Medium}"),
            Some("mincho")
        );
    }

    #[test]
    fn graphics_stay_inside_the_actual_media_box() {
        let classic = Screen::read(r"\documentclass{beamer}");
        let (x, y, w, h) = classic.image_box(r"width=.8\textwidth,height=1in", false);
        assert_eq!((x, w, h), (58, 245, 72));
        assert!(y + h < classic.height as usize);
        for ratio in ["43", "169", "2013", "1610", "54", "141"] {
            let screen = Screen::read(&format!(r"\documentclass[aspectratio={ratio}]{{beamer}}"));
            for opts in [
                "",
                r"width=2\paperwidth,height=80cm",
                r"width=.2\linewidth",
                "width=NaN",
            ] {
                let (x, y, w, h) = screen.image_box(opts, true);
                assert!(x + w <= screen.width as usize && w > 0);
                assert!(y + h <= screen.height as usize && h > 0);
            }
        }
    }
    #[test]
    fn literal_media_boxes() {
        for (opt, w, h) in [
            ("", 12.8, 9.6),
            ("[aspectratio=169]", 16., 9.),
            ("[aspectratio=2013]", 14., 9.1),
            ("[aspectratio=1610]", 16., 10.),
            ("[aspectratio=141]", 14.85, 10.5),
            ("[aspectratio=74]", 16.8, 9.6),
        ] {
            let s = Screen::read(&format!(r"\documentclass{opt}{{beamer}}"));
            assert!(
                (s.width - w * CM).abs() < 0.001 && (s.height - h * CM).abs() < 0.001,
                "{opt}: {s:?}"
            );
        }
        let s = Screen::read(
            r"\documentclass[12pt]{beamer}
\usepackage[ja]{a/talkstyle}
% \geometry{paperwidth=30cm}
\geometry{paperheight=4in,paperwidth=\dimexpr\paperwidth+1pt}",
        );
        assert_eq!(s.size, 12);
        assert!((s.width - 17.6 * CM).abs() < 0.001);
        assert_eq!(s.height, 288.);
    }
}
