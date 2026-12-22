//! Beamer's stock is not determined by the aspect ratio alone.
//! Read literal class and geometry dimensions, in source order.
use super::{finish::Change, group, layout::points, option, strip_comments};

#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub width: f64,
    pub height: f64,
    pub size: usize,
    pub classic: bool,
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

impl Screen {
    pub(super) fn read(source: &str) -> Self {
        let clean = strip_comments(source);
        let mut page = Self::default();
        if let Some((_, args)) = clean.split_once(r"\documentclass") {
            let (options, tail) = option(args).unwrap_or(("", args));
            if group(tail).is_some_and(|p| p.0 == "beamer") {
                let mut ratio = "43";
                page.classic = ![
                    r"\usetheme",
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
    pub(super) fn frame(&self, opts: &Frame, original: &str, content: &str) -> String {
        let align = opts.align.unwrap_or(self.align);
        let mut columns = String::from("-");
        if let Some((_, tail)) = original.split_once(r"\begin{columns}") {
            let text_only = opts.text_only || self.text_only;
            let width = self.width - self.left - self.right;
            let widths = tail
                .split(r"\end{columns}")
                .next()
                .unwrap_or("")
                .split(r"\begin{column}")
                .skip(1)
                .map(|s| {
                    let dim = group(s)?.0.trim();
                    if let Some(f) = dim
                        .strip_suffix(r"\textwidth")
                        .or_else(|| dim.strip_suffix(r"\linewidth"))
                    {
                        let f = if f.trim().is_empty() {
                            1.
                        } else {
                            f.trim().parse::<f64>().ok()?
                        };
                        Some((f * 65536.).round() / 65536. * width)
                    } else {
                        points(dim)
                    }
                })
                .collect::<Option<Vec<_>>>();
            if let Some(widths) = widths.filter(|v| {
                v.len() >= 2
                    && v.len() <= 16
                    && v.len() == content.matches(r"\place(").count()
                    && v.iter().all(|w| (1.0..=self.width).contains(w))
            }) {
                // beamerbaseframecomponents.sty uses n+1 \hfill glues across
                // the full stock, and n-1 glues with onlytextwidth.
                let available = if text_only { width } else { self.width };
                let count = if text_only {
                    widths.len() - 1
                } else {
                    widths.len() + 1
                };
                let gap = (available - widths.iter().sum::<f64>()) / count as f64;
                if gap >= -0.01 {
                    let mut x = if text_only { self.left } else { gap.max(0.) };
                    columns = opts
                        .columns
                        .unwrap_or(if self.align == 't' { 't' } else { 'c' })
                        .to_string();
                    for w in widths {
                        columns.push_str(&format!(" {}", (x * 1000.).round() as usize));
                        x += w + gap;
                    }
                }
            }
        }
        let margin = (1000. * self.left).round() as usize;
        let separator = if content.chars().take_while(|c| *c == '\n').count() % 2 == 1 {
            "\n"
        } else {
            "\n\n"
        };
        format!(
            "\n\\tex_beamer(\"{} {align} {margin} {columns}\"){separator}",
            self.size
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
    pub(super) align: Option<char>,
    columns: Option<char>,
    text_only: bool,
}
impl Frame {
    // Capture these before the generic TeX parser strips bracket options.
    pub(super) fn read(tail: &str) -> Self {
        let take = |s: &str, names: &[&str]| {
            option(s)?
                .0
                .split(',')
                .map(str::trim)
                .filter(|n| names.contains(n))
                .last()?
                .chars()
                .next()
        };
        let mut f = Self {
            align: take(tail, &["c", "t", "b", "s"]),
            ..Self::default()
        };
        let body = tail.split(r"\end{frame}").next().unwrap_or("");
        if let Some((_, t)) = body.split_once(r"\begin{columns}") {
            f.columns = take(t, &["c", "T", "t", "b"]);
            f.text_only = option(t)
                .is_some_and(|(opts, _)| opts.split(',').any(|v| v.trim() == "onlytextwidth"));
        }
        f
    }
}

pub(super) const HELPERS: &str = r#"my tex_beamer(tag:str) =
    rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("beamer-v1 " + tag)}],}
my tex_bullet(n:int) =
    my text = (paper {site:"",}).render_inline (if n == 0: "▶" else: n.show + ".")
    my label = color(text,rgb {red:51,green:51,blue:179})
    phrase {items:label.items + glue(500).items,}
"#;

#[cfg(test)]
mod tests {
    use super::*;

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
